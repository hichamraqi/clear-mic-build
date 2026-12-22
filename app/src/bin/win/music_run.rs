//! Unfiltered music on Windows (v34 B). The rules are in clear_mic::music. This file opens the music capture
//! end and the headphone output, and moves 10 ms stereo blocks between them and the mixers.
//! Music trouble is reported in its own status lines and never stops the voice session.
//! Music never enters DeepFilterNet, the voice gain, the voice limiter or the voice clock.
use super::{identity,text};
use clear_mic::music::{self,CallMixer,Consumer,MonitorMixer,BLOCK};
use clear_mic::transport::Route;
use std::{mem::{size_of,zeroed},ptr::{null,null_mut},sync::{Arc,Mutex,atomic::{AtomicBool,AtomicI32,AtomicU64,Ordering}},sync::mpsc::{sync_channel,Receiver,SyncSender,TryRecvError,TrySendError},thread::{self,JoinHandle},time::{Duration,Instant}};
use windows_sys::Win32::Media::Audio::*;
use windows_sys::Win32::Foundation::{HANDLE,CloseHandle};
use windows_sys::Win32::System::Threading::{CreateEventW,ResetEvent,WaitForSingleObject};

pub type Frame=[[f32;2];BLOCK];
/// Stereo 16-bit bytes in one 10 ms block.
const BYTES:usize=BLOCK*4;
/// Capture ring and output ring. The output keeps at most three blocks queued (30 ms).
const RING:usize=8;
const QUEUED_MAX:usize=3;
/// Each side may hold 16 blocks (160 ms) before the oldest are dropped and counted.
const CHANNEL:usize=16;
/// Retry period for reopening a device after it fails. At most one reopen per period.
const RETRY:Duration=Duration::from_secs(5);

/// Settings chosen in the window. Levels are dB values in the range -30 to +30.
pub struct Config{pub route:Route,pub music_render:String,pub headphones:Option<String>,pub call_db:i32,pub phones_db:i32,pub ducking:bool}

pub struct Shared{stop:AtomicBool,dropped:AtomicU64,call_db:AtomicI32,phones_db:AtomicI32,duck:AtomicBool,capture_status:Mutex<String>,phones_status:Mutex<String>}

/// Music side of one session. Owned by the audio thread; threads stop and join on drop.
pub struct Pipeline{shared:Arc<Shared>,call_rx:Receiver<Frame>,call:Consumer,mixer:CallMixer,applied_call_db:i32,applied_duck:bool,threads:Vec<JoinHandle<()>>}

fn set(m:&Mutex<String>,s:&str){if let Ok(mut g)=m.lock(){*g=s.to_string()}}
fn wait(shared:&Shared,d:Duration){let end=Instant::now()+d;while !shared.stop.load(Ordering::Acquire)&&Instant::now()<end{thread::sleep(Duration::from_millis(50))}}
fn chk(code:u32,what:&str)->Result<(),String>{if code==0{Ok(())}else{Err(format!("{what} failed (Windows audio code {code})"))}}
fn to_i16(x:f32)->i16{(x.clamp(-1.,1.)*32767.).round() as i16}

/// Stereo 16-bit block with stable heap storage for the driver (the header points into it).
struct Blk{data:Box<[i16;BLOCK*2]>,header:Box<WAVEHDR>}
impl Blk{
 fn new()->Self{let mut data=Box::new([0i16;BLOCK*2]);let mut header:Box<WAVEHDR>=Box::new(unsafe{zeroed()});header.lpData=data.as_mut_ptr() as *mut u8;header.dwBufferLength=BYTES as u32;Self{data,header}}
 fn flags(&self)->u32{unsafe{std::ptr::addr_of!(self.header.dwFlags).read_volatile()}}
 fn recorded(&self)->u32{unsafe{std::ptr::addr_of!(self.header.dwBytesRecorded).read_volatile()}}
}

fn format()->WAVEFORMATEX{WAVEFORMATEX{wFormatTag:WAVE_FORMAT_PCM as u16,nChannels:2,nSamplesPerSec:48000,nAvgBytesPerSec:192000,nBlockAlign:4,wBitsPerSample:16,cbSize:0}}

unsafe fn in_name(id:u32)->Option<String>{let mut c:WAVEINCAPSW=zeroed();if waveInGetDevCapsW(id as usize,&mut c,size_of::<WAVEINCAPSW>() as u32)!=0{return None}let name=c.szPname;Some(text(&name))}
pub(super) unsafe fn out_name(id:u32)->Option<String>{let mut c:WAVEOUTCAPSW=zeroed();if waveOutGetDevCapsW(id as usize,&mut c,size_of::<WAVEOUTCAPSW>() as u32)!=0{return None}let name=c.szPname;Some(text(&name))}

/// Output device names as the window lists them (MME names, cut to 31 characters).
pub fn output_names()->Vec<String>{unsafe{(0..waveOutGetNumDevs()).filter_map(|id|out_name(id)).collect()}}
/// Capture names that the music pairing can use (cable capture ends only).

/// Opened music capture end. Stops, resets and unprepares on drop; keeps memory if the driver refuses.
struct Capture{handle:HWAVEIN,event:HANDLE,blocks:Vec<Blk>,next:usize}
impl Drop for Capture{fn drop(&mut self){unsafe{
 if self.handle.is_null(){if !self.event.is_null(){CloseHandle(self.event);}return}
 let mut failed=waveInStop(self.handle)!=0;failed|=waveInReset(self.handle)!=0;
 for b in &mut self.blocks{if b.flags()&WHDR_PREPARED!=0&&waveInUnprepareHeader(self.handle,&mut*b.header,size_of::<WAVEHDR>() as u32)!=0{failed=true;}}
 failed|=waveInClose(self.handle)!=0;
 if failed{std::mem::forget(std::mem::take(&mut self.blocks));}
 if !self.event.is_null(){CloseHandle(self.event);}
}}}

unsafe fn open_capture(prefixes:&[&str])->Result<(Capture,String),String>{
 let vb_only=music::needs_vb_cable_identity(prefixes);
 let mut candidates=Vec::new();
 for id in 0..waveInGetNumDevs(){if vb_only{let Some(ident)=identity::index(id) else{continue};if !ident.cable{continue}}if let Some(name)=in_name(id){candidates.push((id,name))}}
 let names:Vec<String>=candidates.iter().map(|c|c.1.clone()).collect();
 let idx=music::unique_capture_any(prefixes,&names).ok_or("No single matching music capture end was found. Music is not started.".to_string())?;
 let id=candidates[idx].0;
 let fmt=format();let mut handle:HWAVEIN=null_mut();
 let event=CreateEventW(null(),0,0,null());
 if event.is_null(){return Err("The music capture wait event could not be created. Music is not started.".into())}
 if let Err(e)=chk(waveInOpen(&mut handle,id,&fmt,event as usize,0,CALLBACK_EVENT),"Open music capture"){CloseHandle(event);return Err(e)}
 let mut cap=Capture{handle,event,blocks:Vec::with_capacity(RING),next:0};
 let opened=identity::opened(handle);
 if !music::opened_identity_ok(vb_only,opened.as_ref().ok().map(|o|(o.cable,o.own))){
  return Err(if vb_only{
   if opened.is_err(){"Opened music capture identity could not be confirmed. Music is not started.".to_string()}else{"Opened music capture is not the cable end. Music is not started.".to_string()}
  }else{"Opened music capture is Clear Mic's own capture end. Music is not started.".to_string()});
 }
 for _ in 0..RING{cap.blocks.push(Blk::new());let b=cap.blocks.last_mut().unwrap();chk(waveInPrepareHeader(handle,&mut*b.header,size_of::<WAVEHDR>() as u32),"Prepare music capture")?;}
 for b in &mut cap.blocks{chk(waveInAddBuffer(handle,&mut*b.header,size_of::<WAVEHDR>() as u32),"Queue music capture")?;}
 chk(waveInStart(handle),"Start music capture")?;
 let opened_name=candidates[idx].1.clone();
 Ok((cap,opened_name))
}

/// Reads full blocks, converts to float stereo and offers them to each consumer without blocking.
/// Returns Ok(false) when the voice side has gone away.
fn run_capture(cap:&mut Capture,shared:&Shared,call_tx:&SyncSender<Frame>,phones_tx:Option<&SyncSender<Frame>>)->Result<bool,String>{
 let mut last=Instant::now();
 while !shared.stop.load(Ordering::Acquire){
  let i=cap.next;
  if cap.blocks[i].flags()&WHDR_DONE==0{
   if last.elapsed()>Duration::from_secs(3){return Err("no music audio arrived for 3 seconds".into())}
   // Wait for the driver to finish a block instead of asking again every millisecond.
   unsafe{ResetEvent(cap.event);}
   if cap.blocks[i].flags()&WHDR_DONE==0{unsafe{WaitForSingleObject(cap.event,20);}}
   continue;
  }
  last=Instant::now();
  if cap.blocks[i].recorded()!=BYTES as u32{return Err("partial music block".into())}
  let mut frame=[[0f32;2];BLOCK];
  for (f,pair) in frame.iter_mut().zip(cap.blocks[i].data.chunks_exact(2)){f[0]=pair[0] as f32/32768.;f[1]=pair[1] as f32/32768.;}
  unsafe{chk(waveInAddBuffer(cap.handle,&mut*cap.blocks[i].header,size_of::<WAVEHDR>() as u32),"Requeue music capture")?;}
  cap.next=(i+1)%RING;
  match call_tx.try_send(frame){
   Ok(())=>{},
   Err(TrySendError::Full(_))=>{shared.dropped.fetch_add(1,Ordering::Relaxed);},
   Err(TrySendError::Disconnected(_))=>return Ok(false),
  }
  if let Some(tx)=phones_tx{match tx.try_send(frame){Ok(())=>{},Err(TrySendError::Full(_))=>{shared.dropped.fetch_add(1,Ordering::Relaxed);},Err(TrySendError::Disconnected(_))=>{}}}
 }
 Ok(true)
}

fn capture_thread(prefix:&'static [&'static str],shared:Arc<Shared>,call_tx:SyncSender<Frame>,phones_tx:Option<SyncSender<Frame>>){
 while !shared.stop.load(Ordering::Acquire){
  match unsafe{open_capture(prefix)}{
   Ok((mut cap,dev))=>{
    set(&shared.capture_status,&format!("Music capture running on \"{dev}\". Music is not filtered."));
    match run_capture(&mut cap,&shared,&call_tx,phones_tx.as_ref()){
     Ok(false)=>return,
     Ok(true)=>{},
     Err(e)=>set(&shared.capture_status,&format!("Music capture stopped: {e}. Reopening in 5 seconds.")),
    }
    drop(cap);
   }
   Err(e)=>set(&shared.capture_status,&format!("{e} Retrying in 5 seconds.")),
  }
  wait(&shared,RETRY);
 }
}

/// Headphone output. Its own clock and servo: it does not share timing with the call side.
struct Output{handle:HWAVEOUT,event:HANDLE,blocks:Vec<Blk>,next:usize}
impl Output{
 fn queued(&self)->usize{self.blocks.iter().filter(|b|b.flags()&WHDR_INQUEUE!=0).count()}
 fn ready(&self)->bool{self.queued()<QUEUED_MAX&&self.blocks[self.next].flags()&WHDR_INQUEUE==0}
 /// Sleeps until the driver reports a finished block, or 20 ms so Stop is still heard at once.
 /// The event is reset before the check, so a completion landing in between is not lost. No polling.
 fn await_ready(&self,stop:&AtomicBool){
  unsafe{ResetEvent(self.event);}
  if self.ready()||stop.load(Ordering::Acquire){return}
  unsafe{WaitForSingleObject(self.event,20);}
 }
 fn write(&mut self,s:&[[f32;2];BLOCK])->Result<(),String>{
  let i=self.next;
  for (pair,fr) in self.blocks[i].data.chunks_exact_mut(2).zip(s.iter()){pair[0]=to_i16(fr[0]);pair[1]=to_i16(fr[1]);}
  unsafe{chk(waveOutWrite(self.handle,&mut*self.blocks[i].header,size_of::<WAVEHDR>() as u32),"Write headphone monitor")?;}
  self.next=(i+1)%RING;Ok(())
 }
}
impl Drop for Output{fn drop(&mut self){unsafe{
 if self.handle.is_null(){if !self.event.is_null(){CloseHandle(self.event);}return}
 let mut failed=waveOutReset(self.handle)!=0;
 for b in &mut self.blocks{if b.flags()&WHDR_PREPARED!=0&&waveOutUnprepareHeader(self.handle,&mut*b.header,size_of::<WAVEHDR>() as u32)!=0{failed=true;}}
 failed|=waveOutClose(self.handle)!=0;
 if failed{std::mem::forget(std::mem::take(&mut self.blocks));}
 if !self.event.is_null(){CloseHandle(self.event);}
}}}

unsafe fn open_output(name:&str,music_render:&str)->Result<Output,String>{
 let mut found=Vec::new();
 for id in 0..waveOutGetNumDevs(){if out_name(id).as_deref()==Some(name){found.push(id)}}
 if found.len()!=1{return Err("The headphones device was not found exactly once. Monitor is not started.".into())}
 let id=found[0];
 let ident=identity::output_index(id).ok_or("Headphones identity unavailable. Monitor is not started.".to_string())?;
 if let Err(r)=music::headphones_check(name,Some(music_render)){return Err(r.text().into())}
 if ident.cable||ident.vac_lite||ident.own{return Err("The headphones device is a virtual cable. Monitor is not started.".into())}
 let fmt=format();let mut handle:HWAVEOUT=null_mut();
 let event=CreateEventW(null(),0,0,null());
 if event.is_null(){return Err("The headphone wait event could not be created. Monitor is not started.".into())}
 if let Err(e)=chk(waveOutOpen(&mut handle,id,&fmt,event as usize,0,CALLBACK_EVENT),"Open headphone monitor"){CloseHandle(event);return Err(e)}
 let mut out=Output{handle,event,blocks:Vec::with_capacity(RING),next:0};
 let opened=identity::output_opened(handle).map_err(|_|"Opened headphones identity could not be confirmed. Monitor is not started.".to_string())?;
 if opened!=ident{return Err("Opened headphones identity differs from the choice. Monitor is not started.".into())}
 for _ in 0..RING{out.blocks.push(Blk::new());let b=out.blocks.last_mut().unwrap();chk(waveOutPrepareHeader(handle,&mut*b.header,size_of::<WAVEHDR>() as u32),"Prepare headphone monitor")?;}
 Ok(out)
}

/// Returns Ok(false) when the call side has gone away and the thread should end.
fn run_output(out:&mut Output,shared:&Shared,rx:&Receiver<Frame>,music_render:&str)->Result<bool,String>{
 let _ = music_render;
 let mut cons=Consumer::new()?;
 let mut applied=shared.phones_db.load(Ordering::Relaxed);
 let mut mon=MonitorMixer::new(gain_of(applied));
 let mut music=[[0f32;2];BLOCK];let mut mixed=[[0f32;2];BLOCK];
 while !shared.stop.load(Ordering::Acquire){
  loop{match rx.try_recv(){Ok(f)=>cons.push(&f),Err(TryRecvError::Empty)=>break,Err(TryRecvError::Disconnected)=>return Ok(false)}}
  if !out.ready(){out.await_ready(&shared.stop);continue}
  let db=shared.phones_db.load(Ordering::Relaxed);
  if db!=applied{mon.set_level(gain_of(db));applied=db;}
  cons.pull(&mut music);mon.mix(&music,&mut mixed);out.write(&mixed)?;
 }
 Ok(true)
}

fn gain_of(db:i32)->f32{music::level_gain(db).unwrap_or(1.)}

fn output_thread(name:String,music_render:String,shared:Arc<Shared>,rx:Receiver<Frame>){
 while !shared.stop.load(Ordering::Acquire){
  match unsafe{open_output(&name,&music_render)}{
   Ok(mut out)=>{
    set(&shared.phones_status,"Headphone monitor running. Music is not filtered.");
    match run_output(&mut out,&shared,&rx,&music_render){
     Ok(false)=>return,
     Ok(true)=>{},
     Err(e)=>set(&shared.phones_status,&format!("Headphone monitor stopped: {e}. Reopening in 5 seconds.")),
    }
    drop(out);
   }
   Err(e)=>set(&shared.phones_status,&format!("{e} Retrying in 5 seconds.")),
  }
  wait(&shared,RETRY);
 }
}

impl Shared{
 /// Built on the UI thread at Start so level changes can reach a running session.
 pub fn new(cfg:&Config)->Arc<Shared>{
  Arc::new(Shared{stop:AtomicBool::new(false),dropped:AtomicU64::new(0),call_db:AtomicI32::new(cfg.call_db),phones_db:AtomicI32::new(cfg.phones_db),duck:AtomicBool::new(cfg.ducking),capture_status:Mutex::new("Music capture starting.".into()),phones_status:Mutex::new(if cfg.headphones.is_some(){"Headphone monitor starting.".into()}else{"Headphone monitor is off.".into()})})
 }
 /// Live level changes from the UI thread; the engine reads these on every block.
 pub fn set_call_db(&self,db:i32){self.call_db.store(db,Ordering::Relaxed)}
 pub fn set_phones_db(&self,db:i32){self.phones_db.store(db,Ordering::Relaxed)}
 pub fn set_ducking(&self,on:bool){self.duck.store(on,Ordering::Relaxed)}
}

/// What the music path will do, in one line, before a device is opened: the render the member chose, the
/// capture ends it pairs with, every capture name found, and which of them match. A silent music path then
/// explains itself in the log instead of needing a question.
pub fn describe_start(cfg:&Config)->String{
 let prefixes=match music::music_cable_check(&cfg.music_render,cfg.route){Ok(p)=>p,Err(r)=>return format!("render \"{}\" refused: {}.",cfg.music_render,r.text())};
 let mut names:Vec<String>=Vec::new();
 unsafe{for id in 0..waveInGetNumDevs(){if let Some(n)=in_name(id){names.push(n);}}}
 let hits:Vec<&String>=names.iter().filter(|n|{let l=n.to_ascii_lowercase();prefixes.iter().any(|p|l.starts_with(&p.to_ascii_lowercase()))}).collect();
 let list=|v:&[String]|if v.is_empty(){"none".to_string()}else{v.join(" | ")};
 format!("render \"{}\" pairs with {:?}; capture ends found: {}; matching: {} ({}).",cfg.music_render,prefixes,list(&names),hits.iter().map(|s|s.as_str()).collect::<Vec<_>>().join(" | "),match hits.len(){0=>"none matched, so music cannot start",1=>"exactly one matched",_=>"more than one matched, so music cannot start"})
}
impl Pipeline{
 /// Checks every guard rule first, then starts the threads. Any refusal starts nothing.
 /// `shared` comes from the UI thread (Shared::new) so live level changes reach the engine.
 pub fn start(cfg:&Config,shared:Arc<Shared>)->Result<Pipeline,String>{
  let prefix=match music::music_cable_check(&cfg.music_render,cfg.route){Ok(p)=>p,Err(r)=>return Err(r.text().into())};
  if let Some(h)=&cfg.headphones{if let Err(r)=music::headphones_check(h,Some(&cfg.music_render)){return Err(r.text().into())}}
  let (call_tx,call_rx)=sync_channel::<Frame>(CHANNEL);
  let (phones_tx,phones_rx)=match cfg.headphones{Some(_)=>{let (t,r)=sync_channel::<Frame>(CHANNEL);(Some(t),Some(r))},None=>(None,None)};
  let mut threads=Vec::new();
  {let s=shared.clone();let p:&'static [&'static str]=prefix;
   threads.push(thread::Builder::new().name("clear-mic-music-capture".into()).spawn(move||capture_thread(p,s,call_tx,phones_tx)).map_err(|_|"Music capture thread could not start. Music is not started.".to_string())?);}
  if let (Some(name),Some(rx))=(cfg.headphones.clone(),phones_rx){
   let s=shared.clone();let render=cfg.music_render.clone();
   threads.push(thread::Builder::new().name("clear-mic-headphone-monitor".into()).spawn(move||output_thread(name,render,s,rx)).map_err(|_|"Headphone monitor thread could not start.".to_string())?);
  }
  let applied=cfg.call_db;
  Ok(Pipeline{shared,call_rx,call:Consumer::new()?,mixer:CallMixer::new(gain_of(applied),cfg.ducking),applied_call_db:applied,applied_duck:cfg.ducking,threads})
 }

 /// Voice packet in, voice plus music out. Never fails: an empty or late music side is silence.
 pub fn mix(&mut self,voice:&[f32;BLOCK])->[[f32;2];BLOCK]{
  loop{match self.call_rx.try_recv(){Ok(f)=>self.call.push(&f),Err(_)=>break}}
  let db=self.shared.call_db.load(Ordering::Relaxed);
  if db!=self.applied_call_db{self.mixer.set_level(gain_of(db));self.applied_call_db=db;}
  let duck=self.shared.duck.load(Ordering::Relaxed);
  if duck!=self.applied_duck{self.mixer.set_ducking(duck);self.applied_duck=duck;}
  let mut music=[[0f32;2];BLOCK];let mut out=[[0f32;2];BLOCK];
  self.call.pull(&mut music);
  self.mixer.mix(voice,&music,&mut out);
  out
 }

 /// Short status lines for the window and the 1 Hz status. Counts are numbers only, never audio.
 pub fn status(&self)->String{
  let cap=self.shared.capture_status.lock().map(|s|s.clone()).unwrap_or_default();
  let ph=self.shared.phones_status.lock().map(|s|s.clone()).unwrap_or_default();
  let c=self.call.counters();
  format!("{cap} {ph} Music buffer: underruns {}, overruns {}, dropped blocks {}.",c.underruns,c.overruns,self.shared.dropped.load(Ordering::Relaxed))
 }
}

impl Drop for Pipeline{fn drop(&mut self){
 self.shared.stop.store(true,Ordering::Release);
 for t in self.threads.drain(..){let _=t.join();}
}}
