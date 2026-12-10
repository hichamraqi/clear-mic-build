pub mod bounded_read;
pub mod packet_copy;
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
pub mod opened_identity;
pub mod transport;
pub mod recovery;
pub mod setup_plan;
pub mod limiter;
pub mod policy;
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
 pub fn new()->Result<Self>{
  let params=DfParams::from_bytes(include_bytes!("../model.tar.gz"))?;
  let rp=RuntimeParams::default_with_ch(1).with_atten_lim(100.).with_thresholds(-15.,35.,35.).with_post_filter(0.).with_mask_reduce(ReduceMask::MAX);
  let model=DfTract::new(params,&rp)?;
  if model.sr!=48000 || model.hop_size!=FRAME {bail!("Unsupported model format")}
  Ok(Self{model,limiter:limiter::Limiter::new()})
 }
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
pub struct Factory{template:DfTract}
impl Factory{pub fn new()->Result<Self>{Ok(Self{template:Processor::new()?.model})}pub fn fresh(&self)->Processor{Processor{model:self.template.clone(),limiter:limiter::Limiter::new()}}}
#[cfg(test)]mod factory_tests{use super::*;#[test]fn fresh_states_match_and_do_not_share_history(){let factory=Factory::new().unwrap();let mut changed=factory.fresh();let mut cold=Processor::new().unwrap();let mut cloned=factory.fresh();for _ in 0..12{changed.process(&[0.2;FRAME],&mut[0.;FRAME],true).unwrap();}for _ in 0..12{let mut a=[0.;FRAME];let mut b=[0.;FRAME];cold.process(&[0.05;FRAME],&mut a,true).unwrap();cloned.process(&[0.05;FRAME],&mut b,true).unwrap();assert_eq!(a.map(f32::to_bits),b.map(f32::to_bits));}}}
pub mod voicepack;
pub mod voice_stage;
pub mod voice_path;
pub mod payload;
pub mod settings;
pub mod self_monitor;
pub mod update;
pub mod voice_label;
pub mod shift_params;
