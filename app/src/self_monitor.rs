//! Self-monitoring: the user hears the converted voice in their own headphones while speaking.
//! Separate from the call/output path: it owns its own buffer and gain and shares nothing with VoiceStage or the filters.
//! Off by default. Refuses to run unless the monitor output is a different device from the call output (no feedback loop).
//! The audio thread pushes and the monitor thread pulls from one shared ring. Push never waits for a lock, so a stalled,
//! busy or closed monitor device can only lose monitor audio: it can never delay or block capture.
use std::sync::atomic::{AtomicBool,AtomicU32,AtomicU64,AtomicUsize,Ordering};
use std::sync::Mutex;

#[derive(Debug,PartialEq)]
pub enum MonitorError{SameDeviceAsCallOutput,GainOutOfRange,NotArmed}

pub struct SelfMonitor{on:AtomicBool,armed:AtomicBool,gain_bits:AtomicU32,buf:Mutex<Vec<f32>>,max_buf:AtomicUsize,dropped:AtomicU64}
impl Default for SelfMonitor{fn default()->Self{Self{on:AtomicBool::new(false),armed:AtomicBool::new(false),gain_bits:AtomicU32::new(0.5f32.to_bits()),buf:Mutex::new(Vec::new()),max_buf:AtomicUsize::new(0),dropped:AtomicU64::new(0)}}}
impl SelfMonitor{
 pub fn is_on(&self)->bool{self.on.load(Ordering::Acquire)}
 /// `max_ms` bounds how much audio may wait; older audio is dropped, never the live path.
 /// The device and the buffer are fixed here, before the session opens its devices.
 pub fn enable(&self,monitor_device:&str,call_output_device:&str,rate:u32,max_ms:u32)->Result<(),MonitorError>{
  if monitor_device.is_empty()||monitor_device==call_output_device{return Err(MonitorError::SameDeviceAsCallOutput);}
  self.max_buf.store((rate as usize*max_ms as usize)/1000,Ordering::Relaxed);
  if let Ok(mut b)=self.buf.lock(){b.clear();}
  self.armed.store(true,Ordering::Release);self.on.store(true,Ordering::Release);Ok(())
 }
 /// Monitoring off without touching capture: the microphone keeps running.
 pub fn disable(&self){self.on.store(false,Ordering::Release);if let Ok(mut b)=self.buf.lock(){b.clear();}}
 /// Back on with the device and buffer the last successful `enable` accepted. Refused before any enable.
 pub fn arm(&self)->Result<(),MonitorError>{
  if !self.armed.load(Ordering::Acquire){return Err(MonitorError::NotArmed);}
  self.on.store(true,Ordering::Release);Ok(())
 }
 pub fn gain(&self)->f32{f32::from_bits(self.gain_bits.load(Ordering::Relaxed))}
 pub fn set_gain(&self,g:f32)->Result<(),MonitorError>{
  if !(0.0..=1.0).contains(&g){return Err(MonitorError::GainOutOfRange);}
  self.gain_bits.store(g.to_bits(),Ordering::Relaxed);Ok(())
 }
 /// Monitor audio dropped because the monitor side was behind. Never the call path.
 pub fn dropped(&self)->u64{self.dropped.load(Ordering::Relaxed)}
 /// Takes converted audio. Does nothing when off. Never blocks: while the monitor thread holds the buffer
 /// this audio is dropped and counted. Never touches the call output.
 pub fn push(&self,converted:&[f32]){
  if !self.is_on(){return;}
  let g=self.gain();
  let Ok(mut b)=self.buf.try_lock() else{self.dropped.fetch_add(converted.len() as u64,Ordering::Relaxed);return;};
  b.extend(converted.iter().map(|x|x*g));
  let max=self.max_buf.load(Ordering::Relaxed);
  if b.len()>max{let drop=b.len()-max;b.drain(..drop);self.dropped.fetch_add(drop as u64,Ordering::Relaxed);}
 }
 /// Fills `out` for the headphones; silence when off or when nothing is waiting.
 pub fn pull(&self,out:&mut [f32]){
  let mut filled=0;
  if self.is_on(){if let Ok(mut b)=self.buf.lock(){let n=out.len().min(b.len());out[..n].copy_from_slice(&b[..n]);b.drain(..n);filled=n;}}
  for x in &mut out[filled..]{*x=0.0;}
 }
}
#[cfg(test)]mod tests{use super::*;
 #[test]fn off_by_default_and_silent(){let m=SelfMonitor::default();assert!(!m.is_on());m.push(&[1.0;8]);let mut o=[9.0f32;4];m.pull(&mut o);assert_eq!(o,[0.0;4]);}
 #[test]fn refuses_same_device_as_call_output(){let m=SelfMonitor::default();assert_eq!(m.enable("Speakers","Speakers",16000,200),Err(MonitorError::SameDeviceAsCallOutput));assert_eq!(m.enable("","Speakers",16000,200),Err(MonitorError::SameDeviceAsCallOutput));assert!(!m.is_on());m.enable("Headphones","Speakers",16000,200).unwrap();assert!(m.is_on());}
 #[test]fn gain_applies_and_is_bounded(){let m=SelfMonitor::default();m.enable("H","S",1000,1000).unwrap();m.set_gain(0.5).unwrap();m.push(&[1.0,1.0]);let mut o=[0.0;3];m.pull(&mut o);assert_eq!(o,[0.5,0.5,0.0]);assert!(m.set_gain(1.5).is_err());assert!(m.set_gain(-0.1).is_err());}
 #[test]fn old_audio_is_dropped_not_the_new(){let m=SelfMonitor::default();m.enable("H","S",1000,4).unwrap();m.set_gain(1.0).unwrap();m.push(&[1.0,2.0,3.0,4.0,5.0,6.0]);let mut o=[0.0;4];m.pull(&mut o);assert_eq!(o,[3.0,4.0,5.0,6.0]);}
 #[test]fn disable_clears_and_monitoring_comes_back_without_capture(){let m=SelfMonitor::default();m.enable("H","S",1000,1000).unwrap();m.push(&[1.0]);m.disable();let mut o=[7.0];m.pull(&mut o);assert_eq!(o,[0.0]);assert!(m.arm().is_ok());assert!(m.is_on());}
 #[test]fn arm_is_refused_before_enable(){let m=SelfMonitor::default();assert_eq!(m.arm(),Err(MonitorError::NotArmed));assert!(!m.is_on());}
 /// The hard requirement: a monitor that holds the buffer can never make the audio thread wait.
 #[test]fn push_never_waits_for_the_monitor(){let m=SelfMonitor::default();m.enable("H","S",1000,1000).unwrap();let held=m.buf.lock().unwrap();m.push(&[1.0;16]);assert!(m.dropped()>=16);drop(held);let mut o=[0.0;4];m.pull(&mut o);assert_eq!(o,[0.0;4]);}
}
