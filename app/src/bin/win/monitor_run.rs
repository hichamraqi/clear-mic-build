//! Self-monitor output: plays the processed voice on the user's own headphones.
//! Its own device, its own thread and its own clock. Nothing here can delay or block capture: the audio
//! thread only appends to the shared ring, so a monitor device that stalls, is busy or disappears can lose
//! monitor audio and nothing else. Off by default; the device is chosen at Start and the volume is live.
use super::{Block,check,identity,music_run};
use clear_mic::self_monitor::SelfMonitor;
use std::sync::{Arc,Mutex,atomic::{AtomicBool,Ordering}};
use std::thread;
use std::time::{Duration,Instant};
use std::{mem::*,ptr::*};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Media::Audio::*;
use windows_sys::Win32::System::Threading::{CreateEventW,ResetEvent,WaitForSingleObject};

/// Same rate as capture and as the processed frame, so the monitor path never resamples.
const RATE:u32=48000;
/// 10 ms per block: Stop is heard at once and the pump mostly sleeps.
const BLOCK:usize=480;
const RING:usize=4;
const QUEUED_MAX:usize=3;
const RETRY:Duration=Duration::from_secs(5);

fn wave_format()->WAVEFORMATEX{WAVEFORMATEX{wFormatTag:WAVE_FORMAT_PCM as u16,nChannels:1,nSamplesPerSec:RATE,nAvgBytesPerSec:RATE*2,nBlockAlign:2,wBitsPerSample:16,cbSize:0}}
fn to_i16(x:f32)->i16{(x.clamp(-1.,1.)*32767.).round() as i16}

struct Output{handle:HWAVEOUT,event:HANDLE,blocks:Vec<Block>,next:usize}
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
 fn write(&mut self,s:&[f32])->Result<(),String>{
  let i=self.next;
  for (out,x) in self.blocks[i].data.iter_mut().zip(s.iter()){*out=to_i16(*x);}
  unsafe{check(waveOutWrite(self.handle,&mut*self.blocks[i].header,size_of::<WAVEHDR>() as u32),"Write self-monitor audio")?;}
  self.next=(i+1)%RING;Ok(())
 }
}
impl Drop for Output{fn drop(&mut self){unsafe{
 if self.handle.is_null(){if !self.event.is_null(){CloseHandle(self.event);}return}
 let mut failed=waveOutReset(self.handle)!=0;
 for b in &mut self.blocks{if b.flags()&WHDR_PREPARED!=0&&waveOutUnprepareHeader(self.handle,&mut*b.header,size_of::<WAVEHDR>() as u32)!=0{failed=true;}}
 failed|=waveOutClose(self.handle)!=0;
 // A driver that refuses to release registered storage keeps it: never free memory it may still own.
 if failed{std::mem::forget(std::mem::take(&mut self.blocks));}
 // The wait event may only be closed once the device is closed.
 if !self.event.is_null(){CloseHandle(self.event);}
}}}

/// Opens the chosen headphones. Only a physical output device qualifies: a cable, this app's own device or an
/// unconfirmed identity is refused, so monitor sound can never be routed back into the call or the capture.
unsafe fn open(device:&str)->Result<Output,String>{
 let mut found=Vec::new();
 for id in 0..waveOutGetNumDevs(){if music_run::out_name(id).as_deref()==Some(device){found.push(id)}}
 if found.len()!=1{return Err("The self-monitor device was not found exactly once. Monitoring is off for this session.".into())}
 let id=found[0];
 let ident=identity::output_index(id).ok_or("Self-monitor device identity unavailable. Monitoring is off for this session.".to_string())?;
 if ident.cable||ident.vac_lite||ident.own{return Err("The self-monitor device is a virtual cable or this app's own device. Monitoring needs headphones. Monitoring is off for this session.".into())}
 let event=CreateEventW(null(),0,0,null());
 if event.is_null(){return Err("The self-monitor wait event could not be created. Monitoring is off for this session.".into())}
 let mut handle:HWAVEOUT=null_mut();
 if let Err(e)=check(waveOutOpen(&mut handle,id,&wave_format(),event as usize,0,CALLBACK_EVENT),"Open self-monitor device"){CloseHandle(event);return Err(e)}
 let mut out=Output{handle,event,blocks:Vec::with_capacity(RING),next:0};
 let opened=identity::output_opened(handle).map_err(|_|"Opened self-monitor device identity could not be confirmed. Monitoring is off for this session.".to_string())?;
 if opened!=ident{return Err("Opened self-monitor device differs from the choice. Monitoring is off for this session.".into())}
 for _ in 0..RING{out.blocks.push(Block::new(BLOCK));let b=out.blocks.last_mut().unwrap();check(waveOutPrepareHeader(handle,&mut*b.header,size_of::<WAVEHDR>() as u32),"Prepare self-monitor buffer")?;}
 Ok(out)
}

/// Writes what the ring holds until the session stops. Silence while monitoring is off: the device stays open
/// so turning it back on is instant, and nothing is pulled from the call path.
fn pump(out:&mut Output,mon:&SelfMonitor,stop:&AtomicBool)->Result<(),String>{
 let mut buf=[0f32;BLOCK];
 while !stop.load(Ordering::Acquire){
  if !out.ready(){out.await_ready(stop);continue}
  mon.pull(&mut buf);
  out.write(&buf)?;
 }
 Ok(())
}

fn wait(stop:&AtomicBool,d:Duration){let end=Instant::now()+d;while !stop.load(Ordering::Acquire)&&Instant::now()<end{thread::sleep(Duration::from_millis(50))}}

/// Starts the monitor thread. The device opens on that thread, so a missing or busy device never delays Start.
/// `note` is what the audio worker puts in its status line; a monitor problem never stops the session.
pub fn spawn(mon:Arc<SelfMonitor>,device:String,stop:Arc<AtomicBool>,note:Arc<Mutex<String>>)->std::io::Result<thread::JoinHandle<()>>{
 thread::Builder::new().name("clear-mic-self-monitor".into()).spawn(move||{
  while !stop.load(Ordering::Acquire){
   match unsafe{open(&device)}{
    Ok(mut out)=>{
     *note.lock().unwrap()=format!("playing on \"{device}\"");
     match pump(&mut out,&mon,&stop){
      Ok(())=>return,
      Err(e)=>{*note.lock().unwrap()=format!("stopped ({e}) and retries in five seconds; the microphone and the call are unaffected");}
     }
     drop(out);
    }
    Err(e)=>{*note.lock().unwrap()=format!("not started: {e} It retries in five seconds; the microphone and the call are unaffected.");}
   }
   wait(&stop,RETRY);
  }
 })
}
