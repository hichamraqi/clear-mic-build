//! Audio-thread adapter for the voice changer: device frames (48 kHz, FRAME samples) -> stage rate -> converter worker thread -> back to 48 kHz frames.
//! Off: `process` copies the frame bit for bit, no resampling, no buffering, no allocation.
//! On: the converter runs on its own thread behind a bounded prebuffer (`latency_ms`), so the audio thread never blocks on it.
//! Until the prebuffer holds `latency_ms` of converted audio the output is silence, never the raw microphone.
//! If the converter falls behind, the output goes silent again (counted in `VoicePathStats::starves`) and re-warms; it never sends the raw microphone.
use crate::voice_stage::{OverloadPolicy,StageError,VoiceStage};
use rubato::{FftFixedIn,Resampler};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool,AtomicU64,Ordering};
use std::sync::{Arc,Condvar,Mutex};

pub const DEVICE_RATE:usize=48000;
pub const FRAME:usize=480;
/// Silence fed through the converter in `prepare`, before capture opens: pays model page-in and runtime
/// initialisation off the audio thread. Covers the 560 ms analysis window with margin.
const PRIME_MS:usize=700;
/// Ring caps: about one second of audio in each direction. Overflow drops the oldest samples
/// (bounded delay beats unbounded growth) and is counted.
const CAP:usize=DEVICE_RATE;

/// Sample queue with a blocking wait for the worker side.
struct Ring{q:Mutex<VecDeque<f32>>,wake:Condvar}
impl Ring{
 fn new()->Self{Self{q:Mutex::new(VecDeque::new()),wake:Condvar::new()}}
 /// Append samples, dropping the oldest when full. Returns the dropped count.
 fn push(&self,buf:&[f32],cap:usize)->u64{
  if buf.is_empty(){return 0}
  let mut q=self.q.lock().unwrap();let mut dropped=0u64;
  for &x in buf{if q.len()>=cap{q.pop_front();dropped+=1;}q.push_back(x);}
  drop(q);self.wake.notify_one();dropped
 }
 fn pop_all(&self,out:&mut Vec<f32>){out.extend(self.q.lock().unwrap().drain(..));}
 /// Block until samples exist or `stop` is set; returns what is there (empty on stop).
 fn wait(&self,stop:&AtomicBool)->Vec<f32>{
  let mut q=self.q.lock().unwrap();
  loop{
   if !q.is_empty(){return q.drain(..).collect();}
   if stop.load(Ordering::Acquire){return Vec::new();}
   let (g,_)=self.wake.wait_timeout(q,std::time::Duration::from_millis(50)).unwrap();q=g;
  }
 }
}

/// Converter progress written by the worker thread, read for the status line.
#[derive(Default)]
struct Shared{late:AtomicU64,chunks:AtomicU64,max_us:AtomicU64,in_dropped:AtomicU64,out_dropped:AtomicU64,alive:AtomicBool}

struct Worker{stop:Arc<AtomicBool>,join:Option<std::thread::JoinHandle<()>>,in_r:Arc<Ring>,out_r:Arc<Ring>}
impl Drop for Worker{fn drop(&mut self){self.stop.store(true,Ordering::Release);self.in_r.wake.notify_one();if let Some(j)=self.join.take(){let _=j.join();}}}

/// Point-in-time converter health for the status line and diagnostics.
#[derive(Debug,Clone,Copy,Default,PartialEq)]
pub struct VoicePathStats{pub chunks:u64,pub late_chunks:u64,pub starves:u64,pub max_chunk_us:u64,pub input_dropped:u64,pub output_dropped:u64,pub worker_alive:bool}

#[derive(Default)]
pub struct VoicePath{
 stage:VoiceStage,
 down:Option<FftFixedIn<f32>>,up:Option<FftFixedIn<f32>>,
 rate:usize,up_in:Vec<f32>,queue:VecDeque<f32>,scratch:Vec<f32>,
 worker:Option<Worker>,shared:Arc<Shared>,target:usize,warming:bool,starves:u64,
}
impl VoicePath{
 pub fn is_off(&self)->bool{self.worker.is_none()&&self.stage.is_off()}
 pub fn stage(&self)->&VoiceStage{&self.stage}
 pub fn stage_mut(&mut self)->&mut VoiceStage{&mut self.stage}
 /// Call after `stage_mut().enable...` succeeded, BEFORE capture opens. Builds the two resamplers for the stage
 /// rate, primes the converter on silence (model page-in happens here, never on the audio thread), then starts
 /// the converter worker thread. `latency_ms` is the prebuffer depth (clamped to 100..=1500); the added delay is
 /// the price of a converter that must never block the audio thread.
 pub fn prepare(&mut self,latency_ms:u32)->Result<(),String>{
  let r=self.stage.rate() as usize;
  if r==0{self.disable();return Ok(());}
  if !r.is_multiple_of(100)||r>DEVICE_RATE*2{return Err(format!("voice rate {r} Hz is not supported"));}
  let block=r/100;
  let mk=|from:usize,to:usize,chunk:usize|FftFixedIn::<f32>::new(from,to,chunk,2,1).map_err(|e|e.to_string());
  self.down=Some(mk(DEVICE_RATE,r,FRAME)?);self.up=Some(mk(r,DEVICE_RATE,block)?);
  // The prebuffer absorbs lateness: never stop the session and never send the raw microphone for a late chunk.
  self.stage.set_overload_policy(OverloadPolicy::Absorb);
  // Prime on silence before capture opens: model page-in and runtime init happen here, off the audio thread.
  let silence=vec![0.0f32;r*PRIME_MS/1000];let mut sink=Vec::new();
  self.stage.process(&silence,&mut sink).map_err(|e|match e{StageError::Stopped(m)=>m.to_string(),StageError::Convert(m)=>m})?;
  self.rate=r;self.up_in.clear();self.queue.clear();
  self.target=(latency_ms.clamp(100,1500) as usize)*DEVICE_RATE/1000;self.warming=true;self.starves=0;
  let shared=Arc::new(Shared::default());
  // Seed the shared counters with the priming run, so status and tests see the full picture from the first frame.
  let st=self.stage.stats();
  shared.chunks.store(st.chunks,Ordering::Relaxed);shared.late.store(st.late_total,Ordering::Relaxed);shared.max_us.store((st.max_ms*1000.0) as u64,Ordering::Relaxed);
  let in_r=Arc::new(Ring::new());let out_r=Arc::new(Ring::new());
  let stop=Arc::new(AtomicBool::new(false));
  let mut stage=std::mem::take(&mut self.stage);
  let (w_in,w_out,w_stop,w_shared)=(in_r.clone(),out_r.clone(),stop.clone(),shared.clone());
  let join=std::thread::Builder::new().name("clear-mic-voice".into()).spawn(move||{
   // The converter is the machine's lowest-priority citizen: the prebuffer absorbs its jitter,
   // the audio thread and driver path always win. (Windows-only; unverified in the Linux dev sandbox.)
   #[cfg(windows)]
   unsafe{windows_sys::Win32::System::Threading::SetThreadPriority(windows_sys::Win32::System::Threading::GetCurrentThread(),windows_sys::Win32::System::Threading::THREAD_PRIORITY_LOWEST);}
   let mut out=Vec::new();
   loop{
    if w_stop.load(Ordering::Acquire){break;}
    let batch=w_in.wait(&w_stop);
    if batch.is_empty(){if w_stop.load(Ordering::Acquire){break;}continue;}
    // A convert error kills the worker: the audio side starves visibly, never raw.
    if stage.process(&batch,&mut out).is_err(){break;}
    w_out.push(&out,CAP);
    let st=stage.stats();
    w_shared.late.store(st.late_total,Ordering::Relaxed);
    w_shared.chunks.store(st.chunks,Ordering::Relaxed);
    w_shared.max_us.store((st.max_ms*1000.0) as u64,Ordering::Relaxed);
   }
   w_shared.alive.store(false,Ordering::Release);
  }).map_err(|e|format!("voice worker thread: {e}"))?;
  shared.alive.store(true,Ordering::Release);
  self.worker=Some(Worker{stop,join:Some(join),in_r,out_r});
  self.shared=shared;
  Ok(())
 }
 pub fn disable(&mut self){self.worker=None;self.stage.disable();self.down=None;self.up=None;self.rate=0;self.up_in.clear();self.queue.clear();}
 pub fn stats(&self)->VoicePathStats{
  VoicePathStats{chunks:self.shared.chunks.load(Ordering::Relaxed),late_chunks:self.shared.late.load(Ordering::Relaxed),starves:self.starves,max_chunk_us:self.shared.max_us.load(Ordering::Relaxed),input_dropped:self.shared.in_dropped.load(Ordering::Relaxed),output_dropped:self.shared.out_dropped.load(Ordering::Relaxed),worker_alive:self.shared.alive.load(Ordering::Acquire)}
 }
 /// One device frame in, one device frame out. `out.len()` must equal `input.len()`. Never blocks on the converter.
 pub fn process(&mut self,input:&[f32],out:&mut [f32])->Result<(),StageError>{
  debug_assert_eq!(input.len(),out.len());
  let Some(w)=&self.worker else{out.copy_from_slice(input);return Ok(());};
  if input.len()!=FRAME{out.copy_from_slice(input);return Ok(());}
  let d=self.down.as_mut().unwrap().process(&[input],None).map_err(|e|StageError::Convert(e.to_string()))?;
  self.scratch.clear();self.scratch.extend_from_slice(&d[0]);
  let dropped=w.in_r.push(&self.scratch,CAP);
  if dropped>0{self.shared.in_dropped.fetch_add(dropped,Ordering::Relaxed);}
  w.out_r.pop_all(&mut self.up_in);
  let block=self.rate/100;
  while self.up_in.len()>=block{
   let chunk:Vec<f32>=self.up_in.drain(..block).collect();
   let u=self.up.as_mut().unwrap().process(&[&chunk[..]],None).map_err(|e|StageError::Convert(e.to_string()))?;
   self.queue.extend(u[0].iter().copied());
  }
  // Bounded queue: if the converter bursts, drop the oldest audio rather than grow the delay without limit (about 1 s on top of the prebuffer).
  let mut od=0u64;while self.queue.len()>DEVICE_RATE{self.queue.pop_front();od+=1;}
  if od>0{self.shared.out_dropped.fetch_add(od,Ordering::Relaxed);}
  if self.warming&&self.queue.len()>=self.target{self.warming=false;}
  if !self.warming&&self.queue.len()>=out.len(){
   for o in out.iter_mut(){*o=self.queue.pop_front().unwrap_or(0.0);}
  }else{
   for o in out.iter_mut(){*o=0.0;}
   if !self.warming{self.warming=true;self.starves+=1;} // fell behind: silence this frame, re-warm, count it
  }
  Ok(())
 }
}

#[cfg(test)]mod tests{use super::*;use crate::voicepack::Converter;
 struct Gain2{n:usize}
 impl Converter for Gain2{fn chunk_samples(&self)->usize{self.n}fn sample_rate(&self)->u32{16000}fn convert(&mut self,i:&[f32],o:&mut Vec<f32>)->Result<(),String>{o.extend(i.iter().map(|x|x*0.5));Ok(())}}
 fn manifest()->crate::voicepack::Manifest{crate::voicepack::Manifest{name:"t".into(),model_id:"x".into(),sample_rate:16000,chunk_ms:160,files:vec![],languages_tested:vec![],licence_confirmed:true,profile:Default::default(),group:String::new()}}
 fn on()->VoicePath{let mut p=VoicePath::default();
  // enable through the stage directly; rate comes from the manifest in the real path
  struct F;impl crate::voicepack::ConverterFactory for F{fn supports(&self,_:&str)->bool{true}fn build(&self,_:&crate::voicepack::Manifest,_:&mut dyn FnMut(&str)->Option<Vec<u8>>)->Result<Box<dyn Converter+Send>,String>{Ok(Box::new(Gain2{n:2560}))}}
  p.stage_mut().enable_from_pack(&F,&manifest(),&mut |_|None).unwrap();p.prepare(100).unwrap();p}
 fn sine_frame(f:usize)->Vec<f32>{(0..FRAME).map(|i|0.6*(2.0*std::f32::consts::PI*440.0*((f*FRAME+i) as f32)/48000.0).sin()).collect()}
 // Feed frames paced at 1 ms so the worker thread gets scheduled, and give it bounded time to catch up.
 fn feed(p:&mut VoicePath,from:usize,frames:usize,out:&mut [f32]){for f in from..from+frames{p.process(&sine_frame(f),out).unwrap();std::thread::sleep(std::time::Duration::from_millis(1));}}
 fn wait_chunks(p:&VoicePath,n:u64){for _ in 0..2000{if p.stats().chunks>=n{return}std::thread::sleep(std::time::Duration::from_millis(1));}panic!("worker did not reach {n} converted chunks");}
 #[test]fn off_is_bit_identical(){
  let mut p=VoicePath::default();assert!(p.is_off());
  let input:Vec<f32>=(0..FRAME).map(|i|f32::from_bits(0x3e80_0000u32.wrapping_add(i as u32*104729))).collect();
  let mut out=vec![0.0;FRAME];p.process(&input,&mut out).unwrap();
  assert!(input.iter().zip(&out).all(|(a,b)|a.to_bits()==b.to_bits()));
 }
 #[test]fn priming_runs_the_converter_before_prepare_returns(){
  let calls=Arc::new(AtomicU64::new(0));let c2=calls.clone();
  struct P{c:Arc<AtomicU64>}
  impl Converter for P{fn chunk_samples(&self)->usize{2560}fn sample_rate(&self)->u32{16000}fn convert(&mut self,i:&[f32],o:&mut Vec<f32>)->Result<(),String>{self.c.fetch_add(1,Ordering::Relaxed);o.extend_from_slice(i);Ok(())}}
  struct F{c:Arc<AtomicU64>}
  impl crate::voicepack::ConverterFactory for F{fn supports(&self,_:&str)->bool{true}fn build(&self,_:&crate::voicepack::Manifest,_:&mut dyn FnMut(&str)->Option<Vec<u8>>)->Result<Box<dyn Converter+Send>,String>{Ok(Box::new(P{c:self.c.clone()}))}}
  let _=c2;let mut p=VoicePath::default();
  p.stage_mut().enable_from_pack(&F{c:calls.clone()},&manifest(),&mut |_|None).unwrap();
  p.prepare(100).unwrap();
  // 700 ms of silence at 16 kHz is four full 160 ms chunks: at least three must have run before capture could open.
  assert!(calls.load(Ordering::Relaxed)>=3,"priming must convert silence before prepare returns, got {}",calls.load(Ordering::Relaxed));
 }
 #[test]fn on_outputs_silence_until_warm_never_raw_mic(){
  let mut p=on();let input=vec![0.5f32;FRAME];let mut out=vec![9.0;FRAME];
  p.process(&input,&mut out).unwrap();
  assert!(out.iter().all(|x|*x==0.0),"first frame must be silence, not the microphone");
 }
 #[test]fn on_converts_a_sine_after_warmup_with_bounded_delay(){
  let mut p=on();let mut out=vec![0.0;FRAME];let mut first_nonzero=None;let mut delivered=None;let mut peak=0.0f32;
  let primed=p.stats().chunks; // priming already converted some silence chunks before capture "opened"
  for f in 0..600{
   p.process(&sine_frame(f),&mut out).unwrap();
   assert!(out.iter().all(|x|x.is_finite()));
   if out.iter().any(|x|x.abs()>1e-3){first_nonzero.get_or_insert(f);}
   if p.stats().chunks>primed{delivered.get_or_insert(f);} // first frame where the worker is observed to have converted live input
   if f>40{peak=peak.max(out.iter().fold(0.0,|a,b|a.max(b.abs())));}
   if first_nonzero.is_some()&&f>60{break;}
   std::thread::sleep(std::time::Duration::from_millis(1));
  }
  assert!(p.stats().worker_alive,"converter worker must still be alive");
  let fnz=first_nonzero.expect("converted audio must appear");
  let d=delivered.expect("the worker must convert live input");
  // Two-sided bound, independent of runner scheduling: no output before the first full chunk of input can
  // exist (never early raw audio), and output soon after the worker's first delivery - the prebuffer depth
  // decides the delay, not the worker's luck getting scheduled (CI flake at frame 38). The up-resampler's
  // window ramps the first few blocks up from zero, so allow it ~6 frames plus margin.
  assert!(fnz>=10,"converted audio cannot exist before one full chunk of input, got frame {fnz}");
  assert!(fnz<=d+12,"converted audio must follow the worker's first delivery, got frame {fnz}, delivery observed at {d}");
  assert!((0.2..=0.4).contains(&peak),"gain 0.5 of a 0.6 sine, got {peak}");
 }
 #[test]fn starvation_goes_silent_is_counted_and_recovers(){
  let gate=Arc::new((Mutex::new(true),Condvar::new()));let g2=gate.clone();
  struct G{g:Arc<(Mutex<bool>,Condvar)>}
  impl Converter for G{fn chunk_samples(&self)->usize{2560}fn sample_rate(&self)->u32{16000}
   fn convert(&mut self,i:&[f32],o:&mut Vec<f32>)->Result<(),String>{
    let mut open=self.g.0.lock().unwrap();
    while !*open{let(g,_)=self.g.1.wait_timeout(open,std::time::Duration::from_millis(25)).unwrap();open=g;}
    o.extend_from_slice(i);Ok(())}}
  struct F{g:Arc<(Mutex<bool>,Condvar)>}
  impl crate::voicepack::ConverterFactory for F{fn supports(&self,_:&str)->bool{true}fn build(&self,_:&crate::voicepack::Manifest,_:&mut dyn FnMut(&str)->Option<Vec<u8>>)->Result<Box<dyn Converter+Send>,String>{Ok(Box::new(G{g:self.g.clone()}))}}
  let mut p=VoicePath::default();
  p.stage_mut().enable_from_pack(&F{g:gate.clone()},&manifest(),&mut |_|None).unwrap();p.prepare(100).unwrap();
  let mut out=vec![0.0;FRAME];
  feed(&mut p,0,20,&mut out);
  wait_chunks(&p,5); // past the four priming chunks: the worker is converting live input
  feed(&mut p,20,30,&mut out);
  wait_chunks(&p,6);
  assert!(out.iter().any(|x|x.abs()>1e-3),"must be streaming before the starvation test");
  *g2.0.lock().unwrap()=false; // converter stalls
  let mut last=vec![1.0;FRAME];
  for f in 50..140{feed(&mut p,f,1,&mut out);last.copy_from_slice(&out);}
  assert!(last.iter().all(|x|*x==0.0),"starved output must be silence, not the microphone");
  assert!(p.stats().starves>=1,"starvation must be counted");
  *g2.0.lock().unwrap()=true;g2.1.notify_all(); // converter recovers
  let mut recovered=false;
  for f in 140..230{feed(&mut p,f,1,&mut out);if out.iter().any(|x|x.abs()>1e-3){recovered=true;break;}}
  assert!(recovered,"after the stall the prebuffer must re-warm and stream again");
 }
 #[test]fn disable_returns_to_exact_copy(){
  let mut p=on();p.disable();assert!(p.is_off());let input=vec![0.25f32;FRAME];let mut out=vec![0.0;FRAME];p.process(&input,&mut out).unwrap();assert_eq!(input,out);
 }
}
