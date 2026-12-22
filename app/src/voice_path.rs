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
/// Re-warm depth after a converter underrun: 100 ms, not the full prebuffer (see process()).
const POST_STARVE_WARM:usize=DEVICE_RATE/10;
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
 /// Append samples, dropping the oldest when full. Returns (dropped from the front, refused).
 /// The audio thread calls this, so the lock is only ever taken with `try_lock`: the worker thread
 /// (lower priority, no priority inheritance on a mutex) must never make the audio thread wait. A
 /// buffer the worker is holding the lock for is refused and counted, never queued late.
 fn push(&self,buf:&[f32],cap:usize)->(u64,u64){
  if buf.is_empty(){return (0,0)}
  let mut q=match self.q.try_lock(){Ok(q)=>q,Err(std::sync::TryLockError::WouldBlock)=>{
   // A few yields cover a drain that is already finishing; past that the buffer is refused.
   let mut got=None;
   for _ in 0..3{std::thread::yield_now();if let Ok(q)=self.q.try_lock(){got=Some(q);break;}}
   match got{Some(q)=>q,None=>return (0,buf.len() as u64)}},_=>return (0,buf.len() as u64)};
  let mut dropped=0u64;
  for &x in buf{if q.len()>=cap{q.pop_front();dropped+=1;}q.push_back(x);}
  drop(q);self.wake.notify_one();(dropped,0)
 }
 fn pop_all(&self,out:&mut Vec<f32>){
  // Same rule for the audio thread: a busy worker means this frame gets no converted audio (the
  // prebuffer covers it) instead of a wait on someone else's lock.
  if let Ok(mut q)=self.q.try_lock(){out.extend(q.drain(..));}
 }
 fn len(&self)->usize{self.q.try_lock().map(|q|q.len()).unwrap_or(0)}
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

/// Pause gate on the converted output, keyed to the input the worker is converting (exact chunk
/// alignment). The converter renders any input noise floor as louder rendered noise (measured 3.2x
/// on the Full stack), so DFN alone cannot silence pauses: when the input sits at its tracked noise
/// floor the gate closes, when speech returns it opens within ~30 ms. Thresholds ride at 2x/3x a
/// noise floor tracked only from noise-like frames, so any Windows mic level works and there is no
/// absolute level assumption (the 3005l silence came from the fixed 0.1 peak floor this replaced).
/// Gain is a per-sample one-pole: no clicks.
struct PauseGate{floor:f32,gain:f32,pos:usize,acc:f64,frame:usize,hist:VecDeque<f32>,targets:VecDeque<f32>,last_rms:f32,win:VecDeque<f32>,
 /// True only while the hum tracker reports a steady line. Without one there is nothing
 /// to pause on: a loud steady tone is a held note or a vowel, not room noise, and closing
 /// on it silenced real audio.
 steady:bool}
fn seeded_open_history()->VecDeque<f32>{(0..56).map(|_|1.0f32).collect()}
impl PauseGate{ /// The stage sets this from the hum tracker once per frame: true only while a steady line is held.
 fn set_steady(&mut self,steady:bool){self.steady=steady;}

 /// Open thresholds ride at 2x/3x the tracked noise floor: any Windows mic level works.
 const OPEN_LO:f32=2.0;
 const OPEN_HI:f32=3.0;
 fn new(rate:usize)->Self{Self{floor:0.05,gain:1.0,pos:0,acc:0.0,frame:rate/100,hist:seeded_open_history(),targets:VecDeque::new(),last_rms:0.,win:VecDeque::new(),steady:false}}
 /// The gate starts held open for one full window so the first words after Start always pass.
 /// Compute the gate target for each 10 ms input frame and queue it. The stage converts input in
 /// order with no sample loss, so one queued target per frame stays aligned with the output.
 /// Gating is relative to the tracked noise floor: speech sits far above it and opens the gate,
 /// a constant low hum under speech sits at it and closes the gate. Heuristic constants; tune on
 /// the owner's voice.
 fn push_input(&mut self,input:&[f32]){
  for &x in input{
   self.acc+=(x as f64)*(x as f64);self.pos+=1;
   if self.pos==self.frame{
    let rms=(self.acc/self.frame as f64).sqrt() as f32;self.acc=0.0;self.pos=0;
    // Noise floor: tracked only from frames BELOW the current floor, converging down in ~1 s.
    // Round 23: the old 1.5x band admitted most speech frames, so continuous speech pulled the
    // floor into the speech band, lo = 2x floor rose above the speech itself, and the gate
    // locked shut within 2-3 s - permanently, because the closed-gate up-creep kept ratcheting
    // the floor up. Downward-only tracking plus no up-creep means speech can never raise it.
    if rms<self.floor{self.floor+=(rms-self.floor)*0.02;}
    self.floor=self.floor.max(1e-5);
    self.win.push_back(rms);if self.win.len()>1000{self.win.pop_front();}
    let lo=Self::OPEN_LO*self.floor;let hi=Self::OPEN_HI*self.floor;
    // No steady line means no pause: the gate is open by decision, not by luck. The hum tracker
    // is the only thing that can say a level is a line rather than a voice.
    let mut t=if self.steady{((rms-lo)/(hi-lo)).clamp(0.0,1.0)}else{1.0};
    // Anti-lockout rescue: a sustained signal well above the absolute noise range that is the
    // ONLY level in the last 10 s cannot be a noise floor (there is no quieter reference to
    // track), so the floor estimate under it is wrong - pull it down until the signal passes
    // at full gain. A window that also holds louder frames (speech over a hum tail) is
    // dispersed and never rescued, so pause noise still closes the gate.
    if t<1.0&&rms>0.002&&self.win.len()>=100{
     let(mut wmin,mut wmax)=(f32::MAX,0.0f32);
     for &v in self.win.iter(){wmin=wmin.min(v);wmax=wmax.max(v);}
     if wmax<=2.0*rms&&wmin>=0.5*rms{
      self.floor=(rms*0.25).min(self.floor*0.95);
      let lo=Self::OPEN_LO*self.floor;let hi=Self::OPEN_HI*self.floor;
      t=((rms-lo)/(hi-lo)).clamp(0.0,1.0);
     }
    }
    // The converter renders each chunk from a 560 ms ring of past input: after the input goes
    // quiet, the stream still carries real speech content for up to one window, and only then
    // the rendered pause noise. Queue the MAX of the last 56 frames (560 ms): the gate holds
    // open through the speech tail and consonant gaps, closes exactly when the rendered content
    // becomes pause noise, and reopens within ~2 frames when speech returns (the brief rendered
    // noise tail after a pause ends lands under new speech and is masked by it).
    self.hist.push_back(t*t);
    if self.hist.len()>56{self.hist.pop_front();}
    self.targets.push_back(self.hist.iter().copied().fold(0.0f32,f32::max));self.last_rms=rms;
   }
  }
 }
 /// Smooth the queued targets onto the converted samples (per-sample one-pole: no clicks).
 /// Fast open (~2 frames), slow close (~15 frames): speech onsets never get cut.
 fn apply(&mut self,out:&mut [f32]){
  let mut left=self.frame;
  for x in out.iter_mut(){
   if left==self.frame{
    if let Some(t)=self.targets.pop_front(){
     let k=if t>self.gain{0.5}else{0.07};
     self.gain+=(t-self.gain)*k;
    }
    left=0;
   }
   *x*=self.gain;left+=1;
  }
 }
}

/// Fixed-point level aggregation for the session log: sums of squares x1e12, peaks x1e6.
fn accum(buf:&[f32],ss:&AtomicU64,n:&AtomicU64,pk:&AtomicU64){
 let mut s=0f64;let mut p=0f32;
 for &x in buf{s+=(x as f64)*(x as f64);let a=x.abs();if a>p{p=a;}}
 ss.fetch_add((s*1e12) as u64,Ordering::Relaxed);n.fetch_add(buf.len() as u64,Ordering::Relaxed);pk.fetch_max((p*1e6) as u64,Ordering::Relaxed);
}
/// One drained second of voice-path levels for the session log. RMS x1e6 fixed point.
pub struct VoiceSecond{pub cin_rms_e6:u64,pub cin_peak_e6:u64,pub cout_rms_e6:u64,pub cout_peak_e6:u64,pub inq_samples:u64,pub outq_samples:u64}
/// Converter progress written by the worker thread, read for the status line.
/// The level accumulators are per-second fixed-point aggregates drained by `take_second`:
/// sums of squares x1e12, peaks x1e6. They hold statistics, never samples.
#[derive(Default)]
struct Shared{late:AtomicU64,late_base:AtomicU64,chunks:AtomicU64,max_us:AtomicU64,in_dropped:AtomicU64,out_dropped:AtomicU64,alive:AtomicBool,steady_line:AtomicBool,gate_gain:AtomicU64,gate_floor:AtomicU64,gate_rms:AtomicU64,cin_ss:AtomicU64,cin_samp:AtomicU64,cin_peak:AtomicU64,cout_ss:AtomicU64,cout_samp:AtomicU64,cout_peak:AtomicU64}

struct Worker{stop:Arc<AtomicBool>,join:Option<std::thread::JoinHandle<()>>,in_r:Arc<Ring>,out_r:Arc<Ring>,done:Arc<(Mutex<bool>,Condvar)>}
/// Converter threads that outlived their session. They are still owned here, never forgotten: the UI
/// thread joins them as soon as they end (see reap_abandoned), so nothing keeps a converter alive for good.
static ABANDONED:Mutex<Vec<std::thread::JoinHandle<()>>>=Mutex::new(Vec::new());
fn abandoned()->&'static Mutex<Vec<std::thread::JoinHandle<()>>>{&ABANDONED}
/// Joins the converter threads of earlier sessions that have ended since. Called on the UI thread at a
/// session end. Never blocks: only handles that have already finished are joined; the rest stay queued.
pub fn reap_abandoned()->usize{
 let mut list=ABANDONED.lock().unwrap_or_else(|e|e.into_inner());
 let before=list.len();let mut i=0;
 while i<list.len(){if list[i].is_finished(){let h=list.remove(i);let _=h.join();}else{i+=1;}}
 before-list.len()
}
impl Drop for Worker{fn drop(&mut self){
 self.stop.store(true,Ordering::Release);self.in_r.wake.notify_one();
 // A converter stuck inside a model call must not hang the caller (this runs on the audio thread at
 // the end of a session). Wait on the worker's own completion signal, never by polling: a finished
 // worker is joined at once, and one that is still busy keeps its handle in ABANDONED for the UI
 // thread instead of being forgotten here.
 if let Some(j)=self.join.take(){
  let (flag,cv)=&*self.done;
  let guard=flag.lock().unwrap_or_else(|e|e.into_inner());
  let (guard,_)=cv.wait_timeout_while(guard,std::time::Duration::from_millis(500),|done|!*done).unwrap_or_else(|e|e.into_inner());
  let finished=*guard;drop(guard);
  if finished{let _=j.join();}else{abandoned().lock().unwrap_or_else(|e|e.into_inner()).push(j);}
 }
}}

/// Point-in-time converter health for the status line and diagnostics.
#[derive(Debug,Clone,Copy,Default,PartialEq)]
pub struct VoicePathStats{pub chunks:u64,pub late_chunks:u64,pub starves:u64,pub max_chunk_us:u64,pub input_dropped:u64,pub output_dropped:u64,pub worker_alive:bool,pub gate_gain:f32,pub gate_floor:f32,pub gate_rms:f32}

#[derive(Default)]
pub struct VoicePath{
 stage:VoiceStage,
 down:Option<FftFixedIn<f32>>,up:Option<FftFixedIn<f32>>,
 rate:usize,up_in:Vec<f32>,queue:VecDeque<f32>,scratch:Vec<f32>,
 worker:Option<Worker>,shared:Arc<Shared>,target:usize,warming:bool,starves:u64,
/// The converter's own delay in ms, captured at `prepare` before the stage moves to the worker thread.
stage_delay_ms:usize,
}
impl VoicePath{
 pub fn is_off(&self)->bool{self.worker.is_none()&&self.stage.is_off()}
 /// The hum tracker's verdict, once per frame: true only while it holds a steady line. The pause
 /// gate lives on the converter thread, so the verdict travels through the shared block.
 pub fn set_steady_line(&mut self,steady:bool){self.shared.steady_line.store(steady,Ordering::Relaxed);}
 /// The delay the filtered chain adds at the current settings, in device samples: the prebuffer the stage
 /// output waits in, plus the stage's own reported delay. The live bypass holds the microphone back by this
 /// much, so its crossfade joins two samples of the same instant instead of cutting that time out of the
 /// stream. 0 while the path is off.
 pub fn delay_samples(&self)->usize{
  if self.worker.is_none(){return 0;}
  let resamplers=match (&self.down,&self.up){(Some(d),Some(u))=>d.output_delay()+u.output_delay(),_=>0};
  self.target+self.stage_delay_ms*DEVICE_RATE/1000+resamplers
 }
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
  shared.chunks.store(st.chunks,Ordering::Relaxed);shared.late.store(st.late_total,Ordering::Relaxed);shared.late_base.store(st.late_total,Ordering::Relaxed);shared.max_us.store((st.max_ms*1000.0) as u64,Ordering::Relaxed);
  let in_r=Arc::new(Ring::new());let out_r=Arc::new(Ring::new());
  let stop=Arc::new(AtomicBool::new(false));
  // Read the converter's delay while the stage is still here: `take` below leaves a default stage,
  // whose hint is 0, and the bypass would then hold back too little audio (an audible jump when the
  // bypass is switched during a session).
  self.stage_delay_ms=self.stage.latency_hint_ms() as usize;
  let mut stage=std::mem::take(&mut self.stage);
  let stage_rate=r;
  let (w_in,w_out,w_stop,w_shared)=(in_r.clone(),out_r.clone(),stop.clone(),shared.clone());
  let done=Arc::new((Mutex::new(false),Condvar::new()));let w_done=done.clone();
  let join=std::thread::Builder::new().name("clear-mic-voice".into()).spawn(move||{
   // The converter runs at BELOW_NORMAL, one step under the audio thread and the driver path: the
   // prebuffer absorbs its jitter and it never competes with audio for the CPU. (Windows-only.)
   #[cfg(windows)]
   unsafe{windows_sys::Win32::System::Threading::SetThreadPriority(windows_sys::Win32::System::Threading::GetCurrentThread(),windows_sys::Win32::System::Threading::THREAD_PRIORITY_BELOW_NORMAL);}
   let mut out=Vec::new();
   let mut gate=PauseGate::new(stage_rate);
   loop{
    if w_stop.load(Ordering::Acquire){break;}
    let mut batch=w_in.wait(&w_stop);
    gate.set_steady(w_shared.steady_line.load(Ordering::Relaxed));
    if batch.is_empty(){if w_stop.load(Ordering::Acquire){break;}continue;}
    // Resync to live: when the converter falls behind, the backlog of unconverted input is
    // stale audio that would either play seconds late or be shed on the output side after
    // wasting the CPU this machine does not have. Keep the newest ~2 chunks, drop the rest
    // BEFORE converting (the gate only ever sees converted input, so targets stay aligned).
    let keep=2*stage.chunk();
    if batch.len()>keep{
     let stale=(batch.len()-keep) as u64;
     batch.drain(..batch.len()-keep);
     w_shared.in_dropped.fetch_add(stale,Ordering::Relaxed);
    }
    gate.push_input(&batch);
    accum(&batch,&w_shared.cin_ss,&w_shared.cin_samp,&w_shared.cin_peak);
    // A convert error kills the worker: the audio side starves visibly, never raw.
    if stage.process(&batch,&mut out).is_err(){break;}
    accum(&out,&w_shared.cout_ss,&w_shared.cout_samp,&w_shared.cout_peak);
    // Gate pauses here, on the worker: input and converted output are the same samples in the same
    // order, so the queued per-frame targets align exactly; the prebuffer never sees the gate.
    gate.apply(&mut out);
    w_out.push(&out,CAP);
    let st=stage.stats();
    w_shared.late.store(st.late_total,Ordering::Relaxed);
    w_shared.chunks.store(st.chunks,Ordering::Relaxed);
    w_shared.max_us.store((st.max_ms*1000.0) as u64,Ordering::Relaxed);
    w_shared.gate_gain.store(gate.gain.to_bits() as u64,Ordering::Relaxed);
    w_shared.gate_floor.store(gate.floor.to_bits() as u64,Ordering::Relaxed);
    w_shared.gate_rms.store(gate.last_rms.to_bits() as u64,Ordering::Relaxed);
   }
   w_shared.alive.store(false,Ordering::Release);
   // Signal completion before the thread ends, so the session end waits on this instead of polling.
   *w_done.0.lock().unwrap_or_else(|e|e.into_inner())=true;w_done.1.notify_all();
  }).map_err(|e|format!("voice worker thread: {e}"))?;
  shared.alive.store(true,Ordering::Release);
  self.worker=Some(Worker{stop,join:Some(join),in_r,out_r,done});
  self.shared=shared;
  Ok(())
 }
 pub fn disable(&mut self){self.worker=None;self.stage.disable();self.down=None;self.up=None;self.rate=0;self.up_in.clear();self.queue.clear();self.stage_delay_ms=0;}
 pub fn stats(&self)->VoicePathStats{
  // late_chunks excludes the priming run's baseline (D-6): page-in can make the first primed chunk
  // slower than one chunk, and that must not mask the gate telemetry behind the "behind real time" note.
  VoicePathStats{chunks:self.shared.chunks.load(Ordering::Relaxed),late_chunks:self.shared.late.load(Ordering::Relaxed).saturating_sub(self.shared.late_base.load(Ordering::Relaxed)),starves:self.starves,max_chunk_us:self.shared.max_us.load(Ordering::Relaxed),input_dropped:self.shared.in_dropped.load(Ordering::Relaxed),output_dropped:self.shared.out_dropped.load(Ordering::Relaxed),worker_alive:self.shared.alive.load(Ordering::Acquire),gate_gain:f32::from_bits(self.shared.gate_gain.load(Ordering::Relaxed) as u32),gate_floor:f32::from_bits(self.shared.gate_floor.load(Ordering::Relaxed) as u32),gate_rms:f32::from_bits(self.shared.gate_rms.load(Ordering::Relaxed) as u32)}
 }
 /// Drain the per-second level accumulators (1 Hz, audio side). Ring depths are sampled here too.
 pub fn take_second(&self)->VoiceSecond{
  let rms=|ss:&AtomicU64,n:&AtomicU64|{let s=ss.swap(0,Ordering::Relaxed);let c=n.swap(0,Ordering::Relaxed);if c==0{0}else{((s as f64/c as f64).sqrt()*1e3) as u64}};
  let (inq,outq)=match &self.worker{Some(w)=>(w.in_r.len() as u64,w.out_r.len() as u64),None=>(0,0)};
  VoiceSecond{cin_rms_e6:rms(&self.shared.cin_ss,&self.shared.cin_samp),cin_peak_e6:self.shared.cin_peak.swap(0,Ordering::Relaxed),cout_rms_e6:rms(&self.shared.cout_ss,&self.shared.cout_samp),cout_peak_e6:self.shared.cout_peak.swap(0,Ordering::Relaxed),inq_samples:inq,outq_samples:outq}
 }
 /// Converted-audio queue depth in samples (audio side).
 pub fn queue_samples(&self)->usize{self.queue.len()}
 /// True while the prebuffer is still filling (output is silence during warm-up).
 pub fn is_warming(&self)->bool{self.warming}
 /// One device frame in, one device frame out. `out.len()` must equal `input.len()`. Never blocks on the converter.
 pub fn process(&mut self,input:&[f32],out:&mut [f32])->Result<(),StageError>{
  debug_assert_eq!(input.len(),out.len());
  let Some(w)=&self.worker else{out.copy_from_slice(input);return Ok(());};
  // Voice is on: an unexpected frame size yields silence, never the raw microphone.
  if input.len()!=FRAME{for o in out.iter_mut(){*o=0.0;}return Ok(());}
  let d=self.down.as_mut().unwrap().process(&[input],None).map_err(|e|StageError::Convert(e.to_string()))?;
  self.scratch.clear();self.scratch.extend_from_slice(&d[0]);
  let (dropped,refused)=w.in_r.push(&self.scratch,CAP);
  if dropped>0{self.shared.in_dropped.fetch_add(dropped,Ordering::Relaxed);}
  if refused>0{self.shared.in_dropped.fetch_add(refused,Ordering::Relaxed);}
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
   if !self.warming{
    self.warming=true;self.starves+=1;
    // A starve means the converter is behind; demanding the full prebuffer again turns a brief
    // underrun into seconds of silence on a machine that converts near real time (3005m "no
    // sound at all": re-warm at ~0.7x real time costs ~1.3 s of silence per starve). Re-warm
    // shallow after a starve so audio resumes quickly; the first warm still uses the full buffer.
    self.target=self.target.min(POST_STARVE_WARM);
   }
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
 /// The bypass holds the microphone back by this much, so it has to cover the prebuffer it is compensating for.
 #[test]fn the_chain_delay_covers_the_prebuffer(){
  let p=on();
  assert!(p.delay_samples()>=DEVICE_RATE/10,"{} samples",p.delay_samples());
  assert!(p.delay_samples()<DEVICE_RATE/2,"{} samples",p.delay_samples());
  assert_eq!(VoicePath::default().delay_samples(),0);
 }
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
 #[test]fn on_outputs_silence_for_unexpected_frame_size_never_raw(){
  let mut p=on();let input=vec![0.5f32;240];let mut out=vec![9.0;240];
  p.process(&input,&mut out).unwrap();
  assert!(out.iter().all(|x|*x==0.0),"voice on with a non-{FRAME} frame must be silence, not the raw microphone");
 }
 #[test]fn priming_lateness_is_not_reported_as_session_late(){
  // Page-in makes the first primed chunk slower than one chunk on a cold machine; that baseline
  // must not trip the "behind real time" status note and hide the gate telemetry (D-6).
  struct SlowFirst{n:u64}
  impl Converter for SlowFirst{fn chunk_samples(&self)->usize{2560}fn sample_rate(&self)->u32{16000}fn convert(&mut self,i:&[f32],o:&mut Vec<f32>)->Result<(),String>{self.n+=1;if self.n==1{std::thread::sleep(std::time::Duration::from_millis(400));}o.extend_from_slice(i);Ok(())}}
  struct F;
  impl crate::voicepack::ConverterFactory for F{fn supports(&self,_:&str)->bool{true}fn build(&self,_:&crate::voicepack::Manifest,_:&mut dyn FnMut(&str)->Option<Vec<u8>>)->Result<Box<dyn Converter+Send>,String>{Ok(Box::new(SlowFirst{n:0}))}}
  let mut p=VoicePath::default();
  p.stage_mut().enable_from_pack(&F,&manifest(),&mut |_|None).unwrap();
  p.prepare(100).unwrap();
  // The first primed chunk slept 400 ms > one 160 ms chunk, so the seeded late baseline is 1;
  // without the baseline subtraction this would report late_chunks = 1 and mask the gate note.
  assert_eq!(p.stats().late_chunks,0,"priming lateness must not be reported as session lateness");
 }
 #[test]fn on_outputs_silence_until_warm_never_raw_mic(){
  let mut p=on();let input=vec![0.5f32;FRAME];let mut out=vec![9.0;FRAME];
  p.process(&input,&mut out).unwrap();
  assert!(out.iter().all(|x|*x==0.0),"first frame must be silence, not the microphone");
 }
 #[test]fn post_starve_rewarm_is_shallow_not_the_full_prebuffer(){
  // A converter slower than real time must not turn every underrun into a full-prebuffer
  // silence (the 3005m "no sound at all" amplifier). Frames are fed at 1 ms each, so a
  // 2560-sample input chunk arrives every ~16 ms; a 50 ms convert makes production ~0.3x
  // consumption (480 samples per frame). Starves are unavoidable; long silent runs are not.
  struct Slow2{n:usize}
  impl Converter for Slow2{fn chunk_samples(&self)->usize{self.n}fn sample_rate(&self)->u32{16000}fn convert(&mut self,i:&[f32],o:&mut Vec<f32>)->Result<(),String>{std::thread::sleep(std::time::Duration::from_millis(50));o.extend(i.iter().map(|x|x*0.5));Ok(())}}
  struct SF;impl crate::voicepack::ConverterFactory for SF{fn supports(&self,_:&str)->bool{true}fn build(&self,_:&crate::voicepack::Manifest,_:&mut dyn FnMut(&str)->Option<Vec<u8>>)->Result<Box<dyn Converter+Send>,String>{Ok(Box::new(Slow2{n:2560}))}}
  let mut p=VoicePath::default();p.stage_mut().enable_from_pack(&SF,&manifest(),&mut |_|None).unwrap();p.prepare(300).unwrap();
  let mut out=vec![0.0;FRAME];let mut silent_run=0usize;let mut max_run=0usize;let mut played=false;
  for f in 0..3000{p.process(&sine_frame(f),&mut out).unwrap();std::thread::sleep(std::time::Duration::from_millis(1));
   let energy:f32=out.iter().map(|x|x*x).sum();
   if energy>0.0{played=true;silent_run=0;}else if played{silent_run+=1;max_run=max_run.max(silent_run);}
  }
  assert!(p.stats().starves>0,"the slow converter must starve the path, starves={}",p.stats().starves);
  assert!(max_run<=70,"post-starve re-warm must be shallow (measured ~52 frames = one chunk wait; the old full-prebuffer re-warm costs 100+), got a silent run of {max_run} frames");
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
 #[test]fn pause_gate_never_locks_out_sustained_speech(){
  // Round-23 lockout: continuous speech rode the floor up into the speech band and the gate
  // closed forever (28-29 of 30 s silent). 30 s of constant 0.01 RMS speech must keep gate
  // gain above 0.5 for >= 90% of frames. Fails before (gain collapses by second 3), passes after.
  let mut g=PauseGate::new(48000);let fr=480;let mut n=0usize;let mut above=0usize;
  for _ in 0..3000{
   let input:Vec<f32>=(0..fr).map(|_|{n+=1;0.01*1.414*(n as f32*0.35).sin()}).collect();
   g.push_input(&input);let mut out=input.clone();g.apply(&mut out);
   if g.gain>0.5{above+=1;}
  }
  assert!(above>=2700,"sustained speech must keep the gate open: gain>0.5 for {above}/3000 frames");
 }
 #[test]fn pause_gate_opens_on_low_level_speech_and_closes_on_its_noise(){
  // The 3005l silence: his real mic is far below the sample the first gate was tuned on.
  // Speech RMS 0.01 with a 0.003 noise tail: gate must pass speech and still kill the pause noise.
  let mut g=PauseGate::new(48000);let fr=480;
  let run=|g:&mut PauseGate,rms:f32,frames:usize,phase0:usize|{let mut pk=0.0f32;let mut n=phase0;
   for _ in 0..frames{let input:Vec<f32>=(0..fr).map(|_|{n+=1;rms*1.414*(n as f32*0.35).sin()}).collect();g.push_input(&input);let mut out=input.clone();g.apply(&mut out);pk=out.iter().fold(0.0f32,|a,b|a.max(b.abs())).max(pk*0.99);}pk};
  run(&mut g,0.01,150,0); // settle on speech
  let noise_out=run(&mut g,0.003,300,0);
  assert!(noise_out<0.003*1.5,"gate must close on the noise tail, got {noise_out}");
  let speech_out=run(&mut g,0.01,200,0);
  assert!(speech_out>0.008,"gate must open on low-level speech, got {speech_out}");
 }
 #[test]fn pause_gate_tracks_very_quiet_setups(){
  // Speech RMS 0.002 over noise 0.0005: thresholds must scale down, not assume absolute level.
  let mut g=PauseGate::new(48000);let fr=480;
  let mut n=0usize;
  let mut run=|g:&mut PauseGate,rms:f32,frames:usize|{let mut last_pk=0.0f32;for _ in 0..frames{let input:Vec<f32>=(0..fr).map(|_|{n+=1;rms*1.414*(n as f32*0.35).sin()}).collect();g.push_input(&input);let mut out=input.clone();g.apply(&mut out);last_pk=out.iter().fold(0.0f32,|a,b|a.max(b.abs()));}last_pk};
  run(&mut g,0.0005,200);
  let noise_out=run(&mut g,0.0005,200);
  assert!(noise_out<0.001,"closed on tiny noise, got {noise_out}");
  let speech_out=run(&mut g,0.002,300);
  assert!(speech_out>0.0016,"opens on tiny speech, got {speech_out}");
 }
 #[test]fn pause_gate_closes_on_quiet_passages_and_reopens_for_speech(){
  let mut p=on();let mut out=vec![0.0;FRAME];
  // Loud phase: 200 frames of 0.6 sine to establish the peak envelope and fill the prebuffer.
  for f in 0..200{p.process(&sine_frame(f),&mut out).unwrap();std::thread::sleep(std::time::Duration::from_millis(1));}
  let loud=out.iter().fold(0.0f32,|a,b|a.max(b.abs()));
  assert!(loud>0.2,"converted loud sine must pass, got {loud}");
  // Quiet phase: 400 frames of a 0.005 sine (~his DFN'd hum tail). The gate must pull the output to ~zero.
  let mut quiet_peak=0.0f32;
  for f in 0..400{
   let fr:Vec<f32>=(0..FRAME).map(|i|0.005*((f*FRAME+i)as f32*0.1).sin()).collect();
   p.process(&fr,&mut out).unwrap();
   if f>200{quiet_peak=quiet_peak.max(out.iter().fold(0.0,|a,b|a.max(b.abs())));}
   std::thread::sleep(std::time::Duration::from_millis(1));
  }
  assert!(quiet_peak<0.05,"gate must close on a quiet passage, got peak {quiet_peak}");
  // Reopen: loud again; the output must come back (fast attack). The worker is waited for explicitly rather than
  // assumed to be scheduled inside 120 ms of wall clock: a test that passes or fails on how busy the runner is
  // guards the machine, not the gate. The assertion is unchanged.
  let before=p.stats().chunks;
  let mut back=0.0f32;
  for f in 0..120{p.process(&sine_frame(f),&mut out).unwrap();std::thread::sleep(std::time::Duration::from_millis(1));
   back=back.max(out.iter().fold(0.0f32,|a,b|a.max(b.abs())));}
  wait_chunks(&p,before+2);
  for f in 120..160{p.process(&sine_frame(f),&mut out).unwrap();back=back.max(out.iter().fold(0.0f32,|a,b|a.max(b.abs())));}
  assert!(back>0.2,"gate must reopen for speech, got {back}");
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
 #[test]fn the_bypass_delay_survives_the_stage_moving_to_the_worker(){
  // The converter's own delay must still be counted after prepare moved the stage to its thread;
  // otherwise the bypass holds back too little audio and switching it jumps.
  let p=on();
  assert!(p.delay_samples()>0,"the live bypass needs the real converter delay");
  assert!(p.delay_samples()>=p.target,"never less than the prebuffer");
 }
 #[test]fn disable_returns_to_exact_copy(){
  let mut p=on();p.disable();assert!(p.is_off());let input=vec![0.25f32;FRAME];let mut out=vec![0.0;FRAME];p.process(&input,&mut out).unwrap();assert_eq!(input,out);
 }
}
