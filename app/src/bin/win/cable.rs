//! SOURCE CANDIDATE: exact vendor devnode allowlist, never WAVE_MAPPER.
//! Does not install, remove or configure any device. Native validation pending.
use std::{io,mem::{zeroed,size_of},ptr::*};
use windows_sys::Win32::Media::Audio::*;
use windows_sys::Win32::Media::{MMTIME,TIME_SAMPLES};
use super::identity;
use clear_mic::transport::Route;
use std::sync::{Arc,atomic::{AtomicBool,Ordering}};
const N:usize=480;
struct Block{data:Box<[i16;N*2]>,header:Box<WAVEHDR>}
impl Block{fn flags(&self)->u32{unsafe{std::ptr::addr_of!(self.header.dwFlags).read_volatile()}}}
pub struct Cable{handle:HWAVEOUT,blocks:Vec<Block>,next:usize,started:bool,packets:u64,skipped:u64,cleanup:Arc<AtomicBool>}
pub struct Status{pub queued_bytes:u32,pub packets:u64,pub skipped:u64}
fn err(s:&str)->io::Error{io::Error::other(s)}
fn check(n:u32)->io::Result<()>{if n==0{Ok(())}else{Err(io::Error::from_raw_os_error(n as i32))}}
impl Cable{
 pub fn open(route:Route,cleanup:Arc<AtomicBool>)->io::Result<Self>{unsafe{
  // The endpoint itself is preferred; an alias of the same cable (VB-CABLE's "CABLE In 16ch" on the
  // A+B pack) is used only when the endpoint itself is absent. Matching both at once made the choice
  // ambiguous, and the session then refused to start with no audio at all.
  let mut primary=Vec::new();let mut alias=Vec::new();let mut seen:Vec<String>=Vec::new();
  for id in 0..waveOutGetNumDevs(){
   let Some(identity)=identity::output_index(id) else{continue};
   if !(match route{Route::VbCable=>identity.cable,Route::Vac471Lite=>identity.vac_lite}){continue}
   let mut caps:WAVEOUTCAPSW=zeroed();check(waveOutGetDevCapsW(id as usize,&mut caps,size_of::<WAVEOUTCAPSW>() as u32))?;
   // Both vendor hardware identity and endpoint label required. The label is not the sole identity
   // proof; duplicates of the same rank are still rejected.
   let name=caps.szPname;let label=super::text(&name);
   if route.accepts_primary_label(&label){seen.push(label.clone());primary.push((id,identity));}
   else if route.accepts_render_label(&label){seen.push(format!("{label} (alias)"));alias.push((id,identity));}
  }
  let mut found=if primary.is_empty(){alias}else{primary};
  let names=if seen.is_empty(){"none".to_string()}else{seen.join(", ")};
  if found.is_empty(){return Err(err(&format!("The selected virtual route is not installed: no endpoint matched {names}. Nothing was opened; no fallback to another route, the default device or speakers")))}
  // More than one endpoint of the same rank is not a reason to refuse a session: the lowest device
  // number is used and the log says what was found, so a duplicated driver entry cannot silence the app.
  found.sort_by_key(|(id,_)|*id);
  if found.len()>1{super::boot(&format!("route: {} matching endpoints ({}); using the first, device {}",found.len(),names,found[0].0));}
  let (id,before)=found.remove(0);
  let fmt=WAVEFORMATEX{wFormatTag:WAVE_FORMAT_PCM as u16,nChannels:2,nSamplesPerSec:48000,nAvgBytesPerSec:192000,nBlockAlign:4,wBitsPerSample:16,cbSize:0};
  let mut handle=null_mut();check(waveOutOpen(&mut handle,id,&fmt,0,0,CALLBACK_NULL))?;
  let mut this=Self{handle,blocks:Vec::with_capacity(clear_mic::policy::RENDER_BLOCKS),next:0,started:false,packets:0,skipped:0,cleanup};
  let opened=identity::output_opened(handle).map_err(|e|err(&format!("Opened virtual route identity lookup failed ({e:?}); stopped before writing audio")))?;
  if opened!=before{return Err(err("Opened virtual route identity differs from selected route; stopped before writing audio"))}
  let current=identity::output_index(id).ok_or_else(||err("Selected virtual route identity recheck unavailable; stopped before writing audio"))?;
  if current!=before{return Err(err("Selected virtual route identity changed during open; stopped before writing audio"))}
  check(waveOutPause(handle))?;
  for _ in 0..clear_mic::policy::RENDER_BLOCKS{let mut data=Box::new([0i16;N*2]);let mut header:Box<WAVEHDR>=Box::new(zeroed());header.lpData=data.as_mut_ptr() as *mut u8;header.dwBufferLength=(N*4) as u32;let mut b=Block{data,header};check(waveOutPrepareHeader(handle,&mut*b.header,size_of::<WAVEHDR>() as u32))?;this.blocks.push(b);}
  Ok(this)
 }}
 pub fn begin(&mut self)->io::Result<()>{Ok(())}
 /// Samples the device has played since the stream opened, one count per channel, read from WinMM's own
 /// position counter. Non-blocking. Returns the WinMM error code when the device refuses the call, and
 /// `Err(u32::MAX)` when it answers with a time format other than samples.
 pub fn played_samples(&self)->Result<u32,u32>{unsafe{
  let mut t:MMTIME=zeroed();t.wType=TIME_SAMPLES;
  let r=waveOutGetPosition(self.handle,&mut t,size_of::<MMTIME>() as u32);
  if r!=0{return Err(r)}
  if t.wType!=TIME_SAMPLES{return Err(u32::MAX)}
  Ok(t.u.sample)
 }}
 pub fn status(&self)->io::Result<Status>{
  let queued=self.blocks.iter().filter(|b|b.flags()&WHDR_INQUEUE!=0).count() as u32;
  Ok(Status{queued_bytes:queued*N as u32*4,packets:self.packets,skipped:self.skipped})
 }
 pub fn send(&mut self,frame:&[f32;N])->io::Result<bool>{unsafe{
  let b=&mut self.blocks[self.next];if b.flags()&WHDR_INQUEUE!=0{
   // A full bounded ring drops this 10 ms packet and reports it as not sent. The caller counts runs of skips
   // and stops after RENDER_SKIP_LIMIT in a row (policy::RenderSkips, reason 12).
   self.skipped+=1;
   return Ok(false)}
  for (&sample,pair) in frame.iter().zip(b.data.chunks_exact_mut(2)){
   if !sample.is_finite()||sample.abs()>0.890001{return Err(err("Invalid approved limiter output"))}
   let pcm=(sample*32767.).round() as i16;pair[0]=pcm;pair[1]=pcm;
  }
  check(waveOutWrite(self.handle,&mut*b.header,size_of::<WAVEHDR>() as u32))?;self.next=(self.next+1)%self.blocks.len();self.packets+=1;
  if !self.started&&self.packets>=3{check(waveOutRestart(self.handle))?;self.started=true;}
  Ok(true)
 }}
 /// Same ring, skip and stall rules as send, for a stereo block (voice plus music, already limited).
 pub fn send_stereo(&mut self,frame:&[[f32;2];N])->io::Result<bool>{unsafe{
  let b=&mut self.blocks[self.next];if b.flags()&WHDR_INQUEUE!=0{
   self.skipped+=1;
   return Ok(false)}
  for (fr,pair) in frame.iter().zip(b.data.chunks_exact_mut(2)){
   if !fr[0].is_finite()||!fr[1].is_finite()||fr[0].abs()>0.890001||fr[1].abs()>0.890001{return Err(err("Invalid approved limiter output"))}
   pair[0]=(fr[0]*32767.).round() as i16;pair[1]=(fr[1]*32767.).round() as i16;
  }
  check(waveOutWrite(self.handle,&mut*b.header,size_of::<WAVEHDR>() as u32))?;self.next=(self.next+1)%self.blocks.len();self.packets+=1;
  if !self.started&&self.packets>=3{check(waveOutRestart(self.handle))?;self.started=true;}
  Ok(true)
 }}
}
impl Drop for Cable{fn drop(&mut self){unsafe{if self.handle.is_null(){return}let mut retain=waveOutReset(self.handle)!=0;for b in &mut self.blocks{if b.flags()&WHDR_PREPARED!=0&&waveOutUnprepareHeader(self.handle,&mut*b.header,size_of::<WAVEHDR>() as u32)!=0{retain=true;}}
 // The cable can refuse the first close while the driver is tearing down; a leaked render handle keeps
 // the route busy for the whole machine, so it is retried before it is given up on.
 let mut closed=waveOutClose(self.handle)==0;
 for _ in 0..2{if closed{break}std::thread::sleep(std::time::Duration::from_millis(20));closed=waveOutClose(self.handle)==0;}
 if !closed{retain=true}
 if retain{self.cleanup.store(false,Ordering::Release);std::mem::forget(std::mem::take(&mut self.blocks));}}}}
