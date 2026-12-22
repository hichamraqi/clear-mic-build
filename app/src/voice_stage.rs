//! Voice changer stage. Off by default. When off, `process` copies the input bit for bit and touches nothing else.
//! The stage owns its converter and its deadline guard. It shares no state with the hum filter or the denoise model.
use crate::voicepack::{Converter, ConverterFactory, Deadline, Manifest};
use std::time::Instant;

#[derive(Default)]
pub struct VoiceStage{conv:Option<Box<dyn Converter+Send>>,deadline:Deadline,chunk_ms:u32,pending:Vec<f32>,policy:OverloadPolicy,stats:LatencyStats,rate:u32,quality:crate::voicepack::Quality}
/// What happens when conversion falls behind real time.
/// `Stop` (default) is VOICE-PACK.md rule 7: the session stops with a message and the raw microphone is never used.
/// `Passthrough` sends the raw microphone instead and must be chosen explicitly by the user; the caller shows `StageError`-free status via `LatencyStats::passthrough_chunks`.
#[derive(Debug,Clone,Copy,PartialEq,Default)]
pub enum OverloadPolicy{#[default]Stop,Passthrough,
 /// Count the late chunk and keep its converted audio; never stop, never send the raw microphone.
 /// The buffered worker path uses this: its prebuffer absorbs lateness.
 Absorb}
/// Timing of the converter, for the status line and the log. Times are per chunk.
#[derive(Debug,Clone,Copy,PartialEq,Default)]
pub struct LatencyStats{pub chunks:u64,pub last_ms:f64,pub max_ms:f64,pub mean_ms:f64,pub late_total:u64,pub passthrough_chunks:u64}
#[derive(Debug,PartialEq)]
pub enum StageError{Stopped(&'static str),Convert(String)}
impl std::fmt::Display for StageError{fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{match self{Self::Stopped(m)=>write!(f,"{m}"),Self::Convert(m)=>write!(f,"{m}")}}}

impl VoiceStage{
 pub fn is_off(&self)->bool{self.conv.is_none()}
 /// What the converter says its own delay is, in milliseconds. 0 while the stage is off.
 pub fn latency_hint_ms(&self)->u32{self.conv.as_ref().map(|c|c.latency_hint_ms()).unwrap_or(0)}
 /// Turn the stage on with a converter built from a verified pack. `chunk_ms` comes from the manifest.
 /// Input samples per converted chunk at the stage rate.
 pub fn chunk(&self)->usize{self.chunk_ms as usize*self.rate as usize/1000}
 pub fn enable(&mut self,conv:Box<dyn Converter+Send>,chunk_ms:u32){self.conv=Some(conv);self.chunk_ms=chunk_ms;self.deadline=Deadline::default();self.pending.clear();self.stats=LatencyStats::default();}
 /// Turn the stage on with a built-in DSP voice: no pack, no files, no hash to verify. The converter
 /// reports its own chunk size and rate, so the stage learns both from it and never from a manifest.
 pub fn enable_builtin(&mut self,conv:Box<dyn Converter+Send>)->Result<(),String>{
  let n=conv.chunk_samples();let r=conv.sample_rate();
  if n==0||r==0{return Err("built-in voice reported no chunk size or sample rate".into())}
  let chunk_ms=((n as u64*1000)/r as u64).max(1) as u32;
  self.enable(conv,chunk_ms);self.rate=r;Ok(())
 }
 /// Build the converter from a verified pack through `factory` and turn the stage on. Refused when no factory supports the model id.
 pub fn enable_from_pack(&mut self,factory:&dyn ConverterFactory,m:&Manifest,read:&mut dyn FnMut(&str)->Option<Vec<u8>>)->Result<(),String>{
  if !factory.supports(&m.model_id){return Err(format!("this build cannot run voice model \"{}\"",m.model_id));}
  let c=factory.build(m,read)?;
  let r=c.sample_rate();let r=if r==0{m.sample_rate}else{r};
  self.enable(c,m.chunk_ms);self.rate=r;self.quality=m.profile;Ok(())
 }
 pub fn set_overload_policy(&mut self,p:OverloadPolicy){self.policy=p;}
 pub fn overload_policy(&self)->OverloadPolicy{self.policy}
 pub fn stats(&self)->LatencyStats{self.stats}
 /// Rate of the samples `process` expects and returns while on (0 while off, meaning any rate).
 /// Profile of the pack the stage was enabled from (Full when off). Chosen by the user before Start.
 pub fn quality(&self)->crate::voicepack::Quality{if self.conv.is_some(){self.quality}else{Default::default()}}
 pub fn rate(&self)->u32{if self.conv.is_some(){self.rate}else{0}}
 pub fn disable(&mut self){self.conv=None;self.pending.clear();}
 /// Off: `out` becomes an exact copy of `input`. On: input is cut into converter chunks, a late chunk run stops the session.
 /// The raw microphone is never returned while on; samples wait in `pending` until a full chunk exists.
 pub fn process(&mut self,input:&[f32],out:&mut Vec<f32>)->Result<(),StageError>{
  out.clear();
  let Some(conv)=self.conv.as_mut() else{out.extend_from_slice(input);return Ok(());};
  self.pending.extend_from_slice(input);
  let n=conv.chunk_samples();
  if n==0{return Err(StageError::Convert("converter chunk size is zero".into()));}
  let mut tmp=Vec::new();
  while self.pending.len()>=n{
   let chunk:Vec<f32>=self.pending.drain(..n).collect();
   tmp.clear();
   let t=Instant::now();
   conv.convert(&chunk,&mut tmp).map_err(StageError::Convert)?;
   let ms=t.elapsed().as_secs_f64()*1000.0;
   let st=&mut self.stats;st.chunks+=1;st.last_ms=ms;if ms>st.max_ms{st.max_ms=ms;}st.mean_ms+=(ms-st.mean_ms)/st.chunks as f64;
   match self.deadline.record(ms,self.chunk_ms){
    Ok(())=>out.extend_from_slice(&tmp),
    Err(m)=>{
     st.late_total=self.deadline.late_total;
     match self.policy{
      OverloadPolicy::Stop=>return Err(StageError::Stopped(m)),
      OverloadPolicy::Passthrough=>{st.passthrough_chunks+=1;out.extend_from_slice(&chunk);self.deadline.reset_streak();}
      OverloadPolicy::Absorb=>{out.extend_from_slice(&tmp);self.deadline.reset_streak();}
     }
    }
   }
   st.late_total=st.late_total.max(self.deadline.late_total);
  }
  Ok(())
 }
}

#[cfg(test)]mod tests{use super::*;
 struct Double{n:usize}
 impl Converter for Double{fn chunk_samples(&self)->usize{self.n}fn convert(&mut self,i:&[f32],o:&mut Vec<f32>)->Result<(),String>{o.extend(i.iter().map(|x|x*2.0));Ok(())}}
 struct Slow;
 impl Converter for Slow{fn chunk_samples(&self)->usize{4}fn convert(&mut self,i:&[f32],o:&mut Vec<f32>)->Result<(),String>{std::thread::sleep(std::time::Duration::from_millis(5));o.extend_from_slice(i);Ok(())}}
 #[test]fn off_is_bit_identical(){
  let mut s=VoiceStage::default();assert!(s.is_off());
  let input:Vec<f32>=(0..1000).map(|i|f32::from_bits(0x3f00_0000u32.wrapping_add(i*7919))).chain([f32::NAN,-0.0,f32::INFINITY]).collect();
  let mut out=Vec::new();s.process(&input,&mut out).unwrap();
  assert_eq!(out.len(),input.len());
  assert!(input.iter().zip(&out).all(|(a,b)|a.to_bits()==b.to_bits()));
 }
 #[test]fn on_waits_for_full_chunks_and_never_returns_raw_mic(){
  let mut s=VoiceStage::default();s.enable(Box::new(Double{n:4}),1000);
  let mut out=Vec::new();
  s.process(&[1.0,1.0,1.0],&mut out).unwrap();assert!(out.is_empty());
  s.process(&[1.0,1.0],&mut out).unwrap();assert_eq!(out,vec![2.0;4]);
 }
 struct Built;
 impl Converter for Built{fn chunk_samples(&self)->usize{480}fn sample_rate(&self)->u32{48000}fn convert(&mut self,i:&[f32],o:&mut Vec<f32>)->Result<(),String>{o.extend_from_slice(i);Ok(())}}
 #[test]fn builtin_voice_needs_no_pack(){
  let mut s=VoiceStage::default();
  assert!(s.enable_builtin(Box::new(Built)).is_ok());
  assert!(!s.is_off());assert_eq!(s.rate(),48000);assert_eq!(s.chunk(),480);
  let mut o=Vec::new();s.process(&[0.5;480],&mut o).unwrap();assert_eq!(o.len(),480);
  s.disable();assert!(s.is_off());assert_eq!(s.rate(),0);
 }
 #[test]fn builtin_voice_refuses_a_converter_that_reports_nothing(){
  struct Broken;
  impl Converter for Broken{fn chunk_samples(&self)->usize{0}fn convert(&mut self,_:&[f32],_:&mut Vec<f32>)->Result<(),String>{Ok(())}}
  let mut s=VoiceStage::default();
  assert!(s.enable_builtin(Box::new(Broken)).is_err());assert!(s.is_off());
 }
 #[test]fn disable_returns_to_exact_copy(){
  let mut s=VoiceStage::default();s.enable(Box::new(Double{n:2}),1000);s.disable();assert!(s.is_off());
  let mut out=Vec::new();s.process(&[0.5,0.25,0.125],&mut out).unwrap();assert_eq!(out,vec![0.5,0.25,0.125]);
 }
 #[test]fn late_conversion_stops_the_session(){
  let mut s=VoiceStage::default();s.enable(Box::new(Slow),1);
  let mut out=Vec::new();
  let r=s.process(&[0.0;12],&mut out);
  assert_eq!(r,Err(StageError::Stopped("Voice processing cannot keep up with real time, session stopped")));
 }
 #[test]fn two_stages_share_no_state(){
  let mut a=VoiceStage::default();let mut b=VoiceStage::default();
  a.enable(Box::new(Double{n:2}),1000);
  let mut o=Vec::new();a.process(&[1.0],&mut o).unwrap();
  b.process(&[3.0],&mut o).unwrap();assert_eq!(o,vec![3.0]);assert!(b.is_off()&&!a.is_off());
 }
 struct Fac;
 impl ConverterFactory for Fac{
  fn supports(&self,id:&str)->bool{id=="rvc-v2-40k"}
  fn build(&self,_:&Manifest,read:&mut dyn FnMut(&str)->Option<Vec<u8>>)->Result<Box<dyn Converter+Send>,String>{read("netg.onnx").ok_or("netg.onnx missing")?;Ok(Box::new(Double{n:2}))}
 }
 fn manifest(id:&str)->Manifest{Manifest{name:"t".into(),model_id:id.into(),sample_rate:16000,chunk_ms:1000,files:vec![],languages_tested:vec![],licence_confirmed:true,profile:Default::default(),group:String::new()}}
 #[test]fn enable_from_pack_uses_the_factory_and_checks_the_model_id(){
  let mut s=VoiceStage::default();let mut rd=|p:&str|if p=="netg.onnx"{Some(vec![1])}else{None};
  assert!(s.enable_from_pack(&Fac,&manifest("other"),&mut rd).unwrap_err().contains("cannot run"));assert!(s.is_off());
  let mut none=|_:&str|None;assert!(s.enable_from_pack(&Fac,&manifest("rvc-v2-40k"),&mut none).is_err());assert!(s.is_off());
  s.enable_from_pack(&Fac,&manifest("rvc-v2-40k"),&mut rd).unwrap();assert!(!s.is_off());assert_eq!(s.rate(),16000);
 }
 struct Fac16;
 struct Rate16;
 impl Converter for Rate16{fn chunk_samples(&self)->usize{2}fn sample_rate(&self)->u32{16000}fn convert(&mut self,i:&[f32],o:&mut Vec<f32>)->Result<(),String>{o.extend_from_slice(i);Ok(())}}
 impl ConverterFactory for Fac16{fn supports(&self,_:&str)->bool{true}fn build(&self,_:&Manifest,_:&mut dyn FnMut(&str)->Option<Vec<u8>>)->Result<Box<dyn Converter+Send>,String>{Ok(Box::new(Rate16))}}
 #[test]fn stage_remembers_the_chosen_profile(){
  let mut m=manifest("x");m.profile=crate::voicepack::Quality::Fast;let mut s=VoiceStage::default();s.enable_from_pack(&Fac16,&m,&mut |_:&str|None).unwrap();
  assert_eq!(s.quality(),crate::voicepack::Quality::Fast);s.disable();assert_eq!(s.quality(),crate::voicepack::Quality::Full);
 }
 #[test]fn converter_rate_wins_over_pack_metadata_rate(){
  let mut m=manifest("x");m.sample_rate=40000;let mut s=VoiceStage::default();let mut rd=|_:&str|None;
  s.enable_from_pack(&Fac16,&m,&mut rd).unwrap();assert_eq!(s.rate(),16000);
  let mut s2=VoiceStage::default();s2.enable_from_pack(&Fac,&manifest("rvc-v2-40k"),&mut |_:&str|Some(vec![1])).unwrap();assert_eq!(s2.rate(),16000);
 }
 #[test]fn stats_report_timing(){
  let mut s=VoiceStage::default();s.enable(Box::new(Double{n:2}),1000);let mut o=Vec::new();s.process(&[0.0;6],&mut o).unwrap();
  let st=s.stats();assert_eq!(st.chunks,3);assert!(st.max_ms>=st.last_ms&&st.mean_ms>=0.0);assert_eq!(st.passthrough_chunks,0);
 }
 #[test]fn default_policy_is_stop_and_passthrough_is_opt_in(){
  assert_eq!(VoiceStage::default().overload_policy(),OverloadPolicy::Stop);
  let mut s=VoiceStage::default();s.enable(Box::new(Slow),1);s.set_overload_policy(OverloadPolicy::Passthrough);
  let mut o=Vec::new();let input=[0.25f32;12];
  s.process(&input,&mut o).unwrap();
  assert_eq!(o.len(),12);let st=s.stats();assert!(st.passthrough_chunks>=1);assert!(st.late_total>=3);
 }
 #[test]fn absorb_keeps_converted_audio_and_never_stops(){
  let mut s=VoiceStage::default();s.enable(Box::new(Slow),1);s.set_overload_policy(OverloadPolicy::Absorb);
  let mut o=Vec::new();let input=[0.25f32;12];
  s.process(&input,&mut o).unwrap();
  assert_eq!(o.len(),12);let st=s.stats();assert!(st.late_total>=3);assert_eq!(st.passthrough_chunks,0);
  s.process(&input,&mut o).unwrap();
  assert_eq!(s.stats().late_total,6,"late_total must keep counting across absorbed streaks, got {}",s.stats().late_total);
 }
}
