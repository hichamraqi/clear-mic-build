//! Self-monitoring: the user hears the converted voice in their own headphones while speaking.
//! Separate from the call/output path: it owns its own buffer and gain and shares nothing with VoiceStage or the filters.
//! Off by default. Refuses to run unless the monitor output is a different device from the call output (no feedback loop).
#[derive(Debug,PartialEq)]
pub enum MonitorError{SameDeviceAsCallOutput,GainOutOfRange}
pub struct SelfMonitor{on:bool,gain:f32,buf:Vec<f32>,max_buf:usize}
impl Default for SelfMonitor{fn default()->Self{Self{on:false,gain:0.5,buf:Vec::new(),max_buf:0}}}
impl SelfMonitor{
 pub fn is_on(&self)->bool{self.on}
 /// `max_ms` bounds how much audio may wait; older audio is dropped, never the live path.
 pub fn enable(&mut self,monitor_device:&str,call_output_device:&str,rate:u32,max_ms:u32)->Result<(),MonitorError>{
  if monitor_device.is_empty()||monitor_device==call_output_device{return Err(MonitorError::SameDeviceAsCallOutput);}
  self.on=true;self.buf.clear();self.max_buf=(rate as usize*max_ms as usize)/1000;Ok(())
 }
 pub fn disable(&mut self){self.on=false;self.buf.clear();}
 pub fn set_gain(&mut self,g:f32)->Result<(),MonitorError>{if !(0.0..=1.0).contains(&g){return Err(MonitorError::GainOutOfRange);}self.gain=g;Ok(())}
 /// Takes converted audio. Does nothing when off. Never touches the call output.
 pub fn push(&mut self,converted:&[f32]){
  if !self.on{return;}
  self.buf.extend(converted.iter().map(|x|x*self.gain));
  if self.buf.len()>self.max_buf{let drop=self.buf.len()-self.max_buf;self.buf.drain(..drop);}
 }
 /// Fills `out` for the headphones; silence when nothing is waiting.
 pub fn pull(&mut self,out:&mut [f32]){
  let n=out.len().min(self.buf.len());
  out[..n].copy_from_slice(&self.buf[..n]);self.buf.drain(..n);
  for x in &mut out[n..]{*x=0.0;}
 }
}
#[cfg(test)]mod tests{use super::*;
 #[test]fn off_by_default_and_silent(){let mut m=SelfMonitor::default();assert!(!m.is_on());m.push(&[1.0;8]);let mut o=[9.0f32;4];m.pull(&mut o);assert_eq!(o,[0.0;4]);}
 #[test]fn refuses_same_device_as_call_output(){let mut m=SelfMonitor::default();assert_eq!(m.enable("Speakers","Speakers",16000,200),Err(MonitorError::SameDeviceAsCallOutput));assert_eq!(m.enable("","Speakers",16000,200),Err(MonitorError::SameDeviceAsCallOutput));assert!(!m.is_on());m.enable("Headphones","Speakers",16000,200).unwrap();assert!(m.is_on());}
 #[test]fn gain_applies_and_is_bounded(){let mut m=SelfMonitor::default();m.enable("H","S",1000,1000).unwrap();m.set_gain(0.5).unwrap();m.push(&[1.0,1.0]);let mut o=[0.0;3];m.pull(&mut o);assert_eq!(o,[0.5,0.5,0.0]);assert!(m.set_gain(1.5).is_err());assert!(m.set_gain(-0.1).is_err());}
 #[test]fn old_audio_is_dropped_not_the_new(){let mut m=SelfMonitor::default();m.enable("H","S",1000,4).unwrap();m.set_gain(1.0).unwrap();m.push(&[1.0,2.0,3.0,4.0,5.0,6.0]);let mut o=[0.0;4];m.pull(&mut o);assert_eq!(o,[3.0,4.0,5.0,6.0]);}
 #[test]fn disable_clears(){let mut m=SelfMonitor::default();m.enable("H","S",1000,1000).unwrap();m.push(&[1.0]);m.disable();let mut o=[7.0];m.pull(&mut o);assert_eq!(o,[0.0]);}
}
