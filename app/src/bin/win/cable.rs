//! SOURCE CANDIDATE: exact vendor devnode allowlist, never WAVE_MAPPER.
//! Does not install, remove or configure any device. Native validation pending.
use std::{io,mem::{zeroed,size_of},ptr::*};
use windows_sys::Win32::Media::Audio::*;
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
  let mut found=Vec::new();
  for id in 0..waveOutGetNumDevs(){
   let Some(identity)=identity::output_index(id) else{continue};
   if !(match route{Route::VbCable=>identity.cable,Route::Vac471Lite=>identity.vac_lite}){continue}
   let mut caps:WAVEOUTCAPSW=zeroed();check(waveOutGetDevCapsW(id as usize,&mut caps,size_of::<WAVEOUTCAPSW>() as u32))?;
   // Both vendor hardware identity and exact Pack46 endpoint label required.
   // The label is not the sole identity proof; duplicates are rejected.
   let name=caps.szPname;let label=super::text(&name);
   if route.accepts_render_label(&label) {found.push((id,identity));}
  }
  if found.len()!=1{return Err(err("Cannot uniquely identify the explicitly selected supported virtual render endpoint; no fallback to another route/default/speakers"))}
  let (id,before)=found.pop().unwrap();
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
impl Drop for Cable{fn drop(&mut self){unsafe{if self.handle.is_null(){return}let mut retain=waveOutReset(self.handle)!=0;for b in &mut self.blocks{if b.flags()&WHDR_PREPARED!=0&&waveOutUnprepareHeader(self.handle,&mut*b.header,size_of::<WAVEHDR>() as u32)!=0{retain=true;}}if waveOutClose(self.handle)!=0{retain=true}if retain{self.cleanup.store(false,Ordering::Release);std::mem::forget(std::mem::take(&mut self.blocks));}}}}
