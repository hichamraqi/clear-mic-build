// Shared 64-band log grid from feat/spectral-floor (module B owns the grid; A
// maps its notches onto it). Pure modules, not wired into the audio path yet.
pub mod bands;
// Fixed-size radix-2 FFT shared by the pre-model modules.
pub mod dsp_fft;
// Pre-model VAD (module 1): pure detector, owns the noise floor, tested, not
// wired into the audio path yet.
pub mod vad;
// Pre-model harmonic tracker + dynamic notch comb (module 2, toggle A): pure
// state machine, tested, not wired into the audio path yet.
pub mod hum_tracker;
pub mod hum_report;
pub mod bounded_read;
pub mod clock_core;
pub mod elevated;
pub mod denoise;
pub mod fastenhancer;
pub mod packet_copy;
pub mod quality;
pub mod spectral_floor;
pub mod navigation;
pub mod gain;
pub mod dsp_voice;
pub mod bypass_mix;
pub mod casting;
pub mod shutdown;
pub mod session;
pub mod lifecycle;
pub mod report_store;
pub mod scheduling;
pub mod diagnostic_bundle;
pub mod cpu_metrics;
pub mod performance;
pub mod agc;
pub mod opened_identity;
pub mod transport;
pub mod recovery;
pub mod setup_plan;
pub mod limiter;
pub mod policy;
pub mod queue;
pub mod drift;
pub mod restart;
pub mod music;
pub mod session_log;
pub mod log_analyze;
pub mod startup;
pub mod selftest;
use anyhow::{bail, Result};
use ndarray::{ArrayView2, ArrayViewMut2};
use df::tract::{DfParams,DfTract,RuntimeParams,ReduceMask};
pub const FRAME:usize=480;
pub struct Processor { model:DfTract, limiter:limiter::Limiter }
impl Processor {
 /// The approved reference: quality defaults (attenuation limit 30 dB, no post-filter, MAX mask).
 pub fn new()->Result<Self>{Self::with(&quality::Quality::default())}
 /// Builds the model for one set of quality switches. `atten` and `post_filter` can move later through
 /// the setters below without a rebuild; `mask_mean` is part of the decoder graph, so it is fixed here.
 pub fn with(q:&quality::Quality)->Result<Self>{
  let params=DfParams::from_bytes(include_bytes!("../model.tar.gz"))?;
  let mask=if q.mask_mean{ReduceMask::MEAN}else{ReduceMask::MAX};
  let rp=RuntimeParams::default_with_ch(1).with_atten_lim(q.atten.db()).with_thresholds(-15.,35.,35.).with_post_filter(q.beta()).with_mask_reduce(mask);
  let model=DfTract::new(params,&rp)?;
  if model.sr!=48000 || model.hop_size!=FRAME {bail!("Unsupported model format")}
  Ok(Self{model,limiter:limiter::Limiter::new()})
 }
 /// Live attenuation limit, in dB (100 means no limit). Lands at the next processed frame.
 pub fn set_atten_lim(&mut self,db:f32){self.model.set_atten_lim(db)}
 /// Live post-filter beta: 0 turns it off, 0.01 or 0.02 turn it on.
 pub fn set_post_filter_beta(&mut self,beta:f32){self.model.set_pf_beta(beta)}
 /// How many 10 ms frames the model answers late: the dry/wet blend and the bypass delay need it.
 pub fn lookahead_frames(&self)->usize{self.model.lookahead}
 pub fn process(&mut self,input:&[f32;FRAME],out:&mut[f32;FRAME],dynamics:bool)->Result<()> {
  if input.iter().any(|x|!x.is_finite()){bail!("Non-finite input")}
  self.model.process(ArrayView2::from_shape((1,FRAME),input)?,ArrayViewMut2::from_shape((1,FRAME),&mut out[..])?)?;
  for x in out {if !x.is_finite(){bail!("Non-finite model output")};if dynamics{*x=self.limiter.process(*x as f64) as f32;}}
  Ok(())
 }
}

#[cfg(test)]mod tests{use super::*;#[test]fn rejects_nonfinite_before_model(){let mut p=Processor::new().unwrap();let mut input=[0.;FRAME];input[9]=f32::NAN;assert!(p.process(&input,&mut[0.;FRAME],true).is_err());}#[test]fn silence_finite_and_bounded(){let mut p=Processor::new().unwrap();let mut y=[0.;FRAME];for _ in 0..100{p.process(&[0.;FRAME],&mut y,true).unwrap();assert!(y.iter().all(|x|x.is_finite()&&x.abs()<=0.89));}}}

/// Preloaded pristine state factory. Never process the template: each session
/// deep-clones the initial recurrent state while sharing only immutable plans.
/// Equality/independence is covered by source tests; Windows timing unmeasured.
pub struct Factory{template:Option<DfTract>,model:denoise::Model,attn_limit_db:u32}
impl Factory{
 pub fn new()->Result<Self>{Self::with(&quality::Quality::default())}
 /// The quality page's switches decide how the DFN3 model is built; the model choice stays DFN3 here.
 pub fn with(q:&quality::Quality)->Result<Self>{Ok(Self{template:Some(Processor::with(q)?.model),model:denoise::Model::Dfn3,attn_limit_db:denoise::DEFAULT_ATTN_LIMIT_DB})}
 /// A factory for the chosen model. DeepFilterNet3 is the default and loads exactly as before; an ONNX
 /// model loads its own weights and never touches the DFN3 template, so a session pays for one model.
 pub fn for_model(model:denoise::Model,attn_limit_db:u32)->Result<Self>{let template=if model.is_dfn3(){Some(Processor::new()?.model)}else{None};Ok(Self{template,model,attn_limit_db})}
 pub fn model(&self)->denoise::Model{self.model}
 /// A fresh DeepFilterNet3 processor. The frozen parity harness calls this, so its meaning does not change.
 pub fn fresh(&self)->Processor{match &self.template{Some(t)=>Processor{model:t.clone(),limiter:limiter::Limiter::new()},None=>Processor::new().expect("The DeepFilterNet3 model is built into the app")}}
 /// The denoiser this session runs: the chosen model behind the unchanged 480-sample frame contract.
 pub fn denoiser(&self)->Result<Denoiser,String>{
  match self.model{
   denoise::Model::Dfn3=>Ok(Denoiser::Dfn3(Box::new(self.fresh()))),
   denoise::Model::FastEnhancer(s)=>Ok(Denoiser::FastEnhancer{model:Box::new(crate::fastenhancer::FastEnhancer::new(s,None)?),in_acc:Vec::with_capacity(crate::fastenhancer::FRAME*3),out_acc:Vec::with_capacity(crate::fastenhancer::FRAME*3)}),
   m=>Ok(Denoiser::Onnx{dpdfnet:Box::new(denoise::Dpdfnet::new(m,self.attn_limit_db,None)?),limiter:Box::new(limiter::Limiter::new())}),
  }
 }
}
#[cfg(test)]mod factory_tests{use super::*;#[test]fn fresh_states_match_and_do_not_share_history(){let factory=Factory::new().unwrap();let mut changed=factory.fresh();let mut cold=Processor::new().unwrap();let mut cloned=factory.fresh();for _ in 0..12{changed.process(&[0.2;FRAME],&mut[0.;FRAME],true).unwrap();}for _ in 0..12{let mut a=[0.;FRAME];let mut b=[0.;FRAME];cold.process(&[0.05;FRAME],&mut a,true).unwrap();cloned.process(&[0.05;FRAME],&mut b,true).unwrap();assert_eq!(a.map(f32::to_bits),b.map(f32::to_bits));}}
 #[test]fn the_default_factory_is_deepfilternet3(){assert_eq!(Factory::new().unwrap().model(),denoise::Model::Dfn3);assert_eq!(Factory::new().unwrap().attn_limit_db,denoise::DEFAULT_ATTN_LIMIT_DB);}
 #[test]fn choosing_a_model_never_changes_the_dfn3_bytes(){let default=Factory::new().unwrap();let mut a=default.fresh();let mut explicit=Factory::for_model(denoise::Model::Dfn3,denoise::DEFAULT_ATTN_LIMIT_DB).unwrap().fresh();let mut r=7u32;for _ in 0..20{let mut x=[0f32;FRAME];for v in x.iter_mut(){r=r.wrapping_mul(1664525).wrapping_add(1013904223);*v=((r>>8) as f32/16777216.-0.5)*0.2}let(mut ya,mut yb)=([0f32;FRAME],[0f32;FRAME]);a.process(&x,&mut ya,false).unwrap();explicit.process(&x,&mut yb,false).unwrap();assert_eq!(ya.map(f32::to_bits),yb.map(f32::to_bits),"DFN3 output changed when the model was named explicitly");}}
}

/// The session's noise reduction: the unchanged DFN3 processor, or an ONNX model behind the same
/// 480-sample frame contract. Nothing else in the path knows which one is running.
pub enum Denoiser{
 Dfn3(Box<Processor>),
 Onnx{dpdfnet:Box<denoise::Dpdfnet>,limiter:Box<limiter::Limiter>},
 /// The 320-sample streaming family behind the app's 480-sample frame contract. Three model
 /// frames are exactly two app frames, so the bridge collects 480 in, runs 320 at a time, and
 /// emits 480 as soon as it has them: one app frame of latency, reported as DELAY_FASTENHANCER.
 FastEnhancer{model:Box<crate::fastenhancer::FastEnhancer>,in_acc:Vec<f32>,out_acc:Vec<f32>},
}
impl Denoiser{
 pub fn process(&mut self,input:&[f32;FRAME],out:&mut[f32;FRAME],dynamics:bool)->Result<()>{
  match self{
   Self::Dfn3(p)=>p.process(input,out,dynamics),
   Self::FastEnhancer{model,in_acc,out_acc}=>{
    in_acc.extend_from_slice(input);
    while in_acc.len()>=crate::fastenhancer::FRAME{
     let mut f=[0f32;crate::fastenhancer::FRAME];
     f.copy_from_slice(&in_acc[..crate::fastenhancer::FRAME]);
     in_acc.drain(0..crate::fastenhancer::FRAME);
     let mut o=[0f32;crate::fastenhancer::FRAME];
     model.process(&f,&mut o).map_err(|e|anyhow::anyhow!(e))?;
     out_acc.extend_from_slice(&o);
    }
    if out_acc.len()<FRAME{out.fill(0.);}else{out.copy_from_slice(&out_acc[..FRAME]);out_acc.drain(0..FRAME);}
    Ok(())
   }
   Self::Onnx{dpdfnet,limiter:l}=>{
    dpdfnet.process(input,out).map_err(|e|anyhow::anyhow!(e))?;
    for x in out.iter_mut(){if !x.is_finite(){bail!("Non-finite model output")}else if dynamics{*x=l.process(*x as f64) as f32;}}
    Ok(())
   }
  }
 }
 pub fn model(&self)->denoise::Model{match self{Self::Dfn3(_)=>denoise::Model::Dfn3,Self::Onnx{dpdfnet,..}=>dpdfnet.model(),Self::FastEnhancer{model,..}=>denoise::Model::FastEnhancer(model.student())}}
 /// The quality chain needs the model's lookahead; the ONNX models report their own delay instead.
 pub fn lookahead_frames(&self)->usize{match self{Self::Dfn3(p)=>p.lookahead_frames(),Self::Onnx{..}|Self::FastEnhancer{..}=>self.model().delay_samples()}}
 /// The quality switches reach the DFN3 processor only: an ONNX model has its own attenuation limit
 /// and no post-filter, so the page's switches apply where the model understands them.
 pub fn set_atten_lim(&mut self,db:f32){if let Self::Dfn3(p)=self{p.set_atten_lim(db)}}
 pub fn set_post_filter_beta(&mut self,beta:f32){if let Self::Dfn3(p)=self{p.set_post_filter_beta(beta)}}
 /// How far behind the microphone this model's output is, in samples: the path aligns the raw side of
 /// the bypass fade to it, and a session reports it.
 pub fn delay_samples(&self)->usize{self.model().delay_samples()}
}
#[cfg(test)]mod denoiser_tests{use super::*;#[test]fn dfn3_denoiser_is_the_unchanged_processor(){let f=Factory::new().unwrap();let mut d=f.denoiser().unwrap();assert_eq!(d.model(),denoise::Model::Dfn3);assert_eq!(d.delay_samples(),denoise::DELAY_DFN3);let mut y=[0.;FRAME];d.process(&[0.;FRAME],&mut y,false).unwrap();assert!(y.iter().all(|x|x.is_finite()));}}

pub mod voicepack;
pub mod voice_stage;
pub mod voice_path;
pub mod payload;
pub mod settings;
pub mod self_monitor;
pub mod update;
pub mod voice_label;
pub mod shift_params;
