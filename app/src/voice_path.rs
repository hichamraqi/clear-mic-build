//! Audio-thread adapter for the voice changer: device frames (48 kHz, FRAME samples) -> stage rate -> VoiceStage -> back to 48 kHz frames.
//! Off: `process` copies the frame bit for bit, no resampling, no buffering, no allocation.
//! On: the stage output is re-chunked into whole frames. Until the first converted audio exists the output is silence, never the raw microphone.
use crate::voice_stage::{StageError,VoiceStage};
use rubato::{FftFixedIn,Resampler};
use std::collections::VecDeque;

pub const DEVICE_RATE:usize=48000;
pub const FRAME:usize=480;

#[derive(Default)]
pub struct VoicePath{
 stage:VoiceStage,
 down:Option<FftFixedIn<f32>>,up:Option<FftFixedIn<f32>>,
 rate:usize,down_in:Vec<f32>,up_in:Vec<f32>,queue:VecDeque<f32>,conv_out:Vec<f32>,scratch:Vec<f32>,
}
impl VoicePath{
 pub fn is_off(&self)->bool{self.stage.is_off()}
 pub fn stage(&self)->&VoiceStage{&self.stage}
 pub fn stage_mut(&mut self)->&mut VoiceStage{&mut self.stage}
 /// Call after `stage_mut().enable...` succeeded. Builds the two resamplers for the stage rate. Fails when the rate does not divide evenly into 10 ms blocks.
 pub fn prepare(&mut self)->Result<(),String>{
  let r=self.stage.rate() as usize;
  if r==0{self.disable();return Ok(());}
  if !r.is_multiple_of(100)||r>DEVICE_RATE*2{return Err(format!("voice rate {r} Hz is not supported"));}
  let block=r/100;
  let mk=|from:usize,to:usize,chunk:usize|FftFixedIn::<f32>::new(from,to,chunk,2,1).map_err(|e|e.to_string());
  self.down=Some(mk(DEVICE_RATE,r,FRAME)?);self.up=Some(mk(r,DEVICE_RATE,block)?);
  self.rate=r;self.down_in.clear();self.up_in.clear();self.queue.clear();Ok(())
 }
 pub fn disable(&mut self){self.stage.disable();self.down=None;self.up=None;self.rate=0;self.down_in.clear();self.up_in.clear();self.queue.clear();}
 /// One device frame in, one device frame out. `out.len()` must equal `input.len()`.
 pub fn process(&mut self,input:&[f32],out:&mut [f32])->Result<(),StageError>{
  debug_assert_eq!(input.len(),out.len());
  let (Some(down),Some(up))=(self.down.as_mut(),self.up.as_mut()) else{out.copy_from_slice(input);return Ok(());};
  if self.stage.is_off()||input.len()!=FRAME{out.copy_from_slice(input);return Ok(());}
  let d=down.process(&[input],None).map_err(|e|StageError::Convert(e.to_string()))?;
  self.scratch.clear();self.scratch.extend_from_slice(&d[0]);
  let mut conv=std::mem::take(&mut self.conv_out);
  self.stage.process(&self.scratch,&mut conv)?;
  self.up_in.extend_from_slice(&conv);self.conv_out=conv;
  let block=self.rate/100;
  while self.up_in.len()>=block{
   let chunk:Vec<f32>=self.up_in.drain(..block).collect();
   let u=up.process(&[&chunk[..]],None).map_err(|e|StageError::Convert(e.to_string()))?;
   self.queue.extend(u[0].iter().copied());
  }
  // Bounded queue: if the converter bursts, drop the oldest audio rather than grow the delay without limit (about 1 s).
  while self.queue.len()>DEVICE_RATE{self.queue.pop_front();}
  if self.queue.len()>=out.len(){for o in out.iter_mut(){*o=self.queue.pop_front().unwrap_or(0.0);}}else{for o in out.iter_mut(){*o=0.0;}}
  Ok(())
 }
}

#[cfg(test)]mod tests{use super::*;use crate::voicepack::Converter;
 struct Gain2{n:usize}
 impl Converter for Gain2{fn chunk_samples(&self)->usize{self.n}fn sample_rate(&self)->u32{16000}fn convert(&mut self,i:&[f32],o:&mut Vec<f32>)->Result<(),String>{o.extend(i.iter().map(|x|x*0.5));Ok(())}}
 fn on()->VoicePath{let mut p=VoicePath::default();
  // enable through the stage directly; rate comes from the manifest in the real path
  let m=crate::voicepack::Manifest{name:"t".into(),model_id:"x".into(),sample_rate:16000,chunk_ms:160,files:vec![],languages_tested:vec![],licence_confirmed:true,profile:Default::default(),group:String::new()};
  struct F;impl crate::voicepack::ConverterFactory for F{fn supports(&self,_:&str)->bool{true}fn build(&self,_:&crate::voicepack::Manifest,_:&mut dyn FnMut(&str)->Option<Vec<u8>>)->Result<Box<dyn Converter+Send>,String>{Ok(Box::new(Gain2{n:2560}))}}
  p.stage_mut().enable_from_pack(&F,&m,&mut |_|None).unwrap();p.prepare().unwrap();p}
 #[test]fn off_is_bit_identical(){
  let mut p=VoicePath::default();assert!(p.is_off());
  let input:Vec<f32>=(0..FRAME).map(|i|f32::from_bits(0x3e80_0000u32.wrapping_add(i as u32*104729))).collect();
  let mut out=vec![0.0;FRAME];p.process(&input,&mut out).unwrap();
  assert!(input.iter().zip(&out).all(|(a,b)|a.to_bits()==b.to_bits()));
 }
 #[test]fn on_outputs_silence_until_warm_never_raw_mic(){
  let mut p=on();let input=vec![0.5f32;FRAME];let mut out=vec![9.0;FRAME];
  p.process(&input,&mut out).unwrap();
  assert!(out.iter().all(|x|*x==0.0),"first frame must be silence, not the microphone");
 }
 #[test]fn on_converts_a_sine_after_warmup_with_bounded_delay(){
  let mut p=on();let mut out=vec![0.0;FRAME];let mut first_nonzero=None;let mut peak=0.0f32;
  for f in 0..80{
   let input:Vec<f32>=(0..FRAME).map(|i|0.6*(2.0*std::f32::consts::PI*440.0*((f*FRAME+i) as f32)/48000.0).sin()).collect();
   p.process(&input,&mut out).unwrap();
   assert!(out.iter().all(|x|x.is_finite()));
   if out.iter().any(|x|x.abs()>1e-3){first_nonzero.get_or_insert(f);}
   if f>40{peak=peak.max(out.iter().fold(0.0,|a,b|a.max(b.abs())));}
  }
  let fnz=first_nonzero.expect("converted audio must appear");
  assert!(fnz<=20,"delay should be about one 160 ms chunk plus resampler delay, got frame {fnz}");
  assert!((0.2..=0.4).contains(&peak),"gain 0.5 of a 0.6 sine, got {peak}");
 }
 #[test]fn disable_returns_to_exact_copy(){
  let mut p=on();p.disable();assert!(p.is_off());let input=vec![0.25f32;FRAME];let mut out=vec![0.0;FRAME];p.process(&input,&mut out).unwrap();assert_eq!(input,out);
 }
}
