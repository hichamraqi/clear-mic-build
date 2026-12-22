//! Spoken status announcements (G1) and cue beeps to the headphones only (G2).
//! Everything here runs on the UI thread (WM_TIMER / WM_COMMAND handlers). The audio worker never
//! calls this module: its messages reach here through the status text the timer picks up.
//! Speech is optional: nvdaControllerClient64.dll (64-bit build) is loaded at runtime on first use
//! from next to the exe or the normal DLL search path. When NVDA or the dll is absent, speak() is a
//! silent no-op and the focusable Status edit remains the fallback. No new build dependency.
use super::{state,wide};
use std::sync::atomic::{AtomicU8,AtomicUsize,Ordering};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Media::Audio::*;
use windows_sys::Win32::System::LibraryLoader::*;

type SpeakFn=unsafe extern "system" fn(*const u16)->i32;
type TestFn=unsafe extern "system" fn()->i32;
type CancelFn=unsafe extern "system" fn()->i32;

const UNTRIED:u8=0;const MISSING:u8=1;const READY:u8=2;
static SPEECH:AtomicU8=AtomicU8::new(UNTRIED);
// The resolved entry points, as plain numbers in atomics so no `static mut` and no lock is needed.
// They are written before SPEECH becomes READY and read only after an Acquire load sees READY, so a
// reader never observes a half-filled set. 0 means "not loaded".
static SPEAK:AtomicUsize=AtomicUsize::new(0);
static TEST:AtomicUsize=AtomicUsize::new(0);
static CANCEL:AtomicUsize=AtomicUsize::new(0);

/// Dll names tried in order. NVDA ships a per-bitness client library; a 64-bit exe needs the 64-bit one.
pub fn dll_candidates()->&'static [&'static str]{
 #[cfg(target_pointer_width="64")]{&["nvdaControllerClient64.dll","nvdaControllerClient.dll"]}
 #[cfg(not(target_pointer_width="64"))]{&["nvdaControllerClient32.dll","nvdaControllerClient.dll"]}
}

fn load_once(){
 if SPEECH.load(Ordering::Acquire)!=UNTRIED{return}
 unsafe{
  for name in dll_candidates(){
   let h=LoadLibraryW(wide(name).as_ptr());
   if h.is_null(){continue}
   let speak=GetProcAddress(h,b"nvdaController_speakText\0".as_ptr());
   let test=GetProcAddress(h,b"nvdaController_testIfRunning\0".as_ptr());
   if let (Some(sp),Some(te))=(speak,test){
    SPEAK.store(sp as usize,Ordering::Relaxed);TEST.store(te as usize,Ordering::Relaxed);
    CANCEL.store(GetProcAddress(h,b"nvdaController_cancelSpeech\0".as_ptr()).map(|c|c as usize).unwrap_or(0),Ordering::Relaxed);
    SPEECH.store(READY,Ordering::Release);return;
   }
  }
  SPEECH.store(MISSING,Ordering::Release);
 }
}

/// The per-second progress line is the only status text never spoken: it changes every second and
/// would flood NVDA. Everything else (starts, stops, errors, overloads) is spoken on change.
pub fn should_speak(text:&str)->bool{
 !text.trim().is_empty()&&!text.starts_with("Processed packets submitted to selected vendor virtual endpoint")
}

/// True for status texts that mean the session stopped on its own (safety): these interrupt
/// NVDA's speech queue instead of waiting behind it. A user-requested stop is not urgent.
pub fn is_urgent(text:&str)->bool{
 text.starts_with("Stopped:")||text.starts_with("Processing overload")
}

/// Speak a status change through NVDA when the client dll is present. Silent no-op otherwise.
/// Long texts are cut so a detailed status cannot talk for minutes. Urgent (safety stop) texts
/// cancel the pending queue first so they are heard immediately.
pub fn speak(text:&str){
 if !should_speak(text){return}
 load_once();
 if SPEECH.load(Ordering::Acquire)!=READY{return}
 let (sp,te,ca)=(SPEAK.load(Ordering::Acquire),TEST.load(Ordering::Acquire),CANCEL.load(Ordering::Acquire));
 if sp==0||te==0{return}
 unsafe{
  let sp:SpeakFn=std::mem::transmute(sp);let te:TestFn=std::mem::transmute(te);
  if te()==0{
   if is_urgent(text)&&ca!=0{let c:CancelFn=std::mem::transmute(ca);c();}
   let cut:String=text.chars().take(400).collect();sp(wide(&cut).as_ptr());
  }
 }
}

/// True when speech through the NVDA client dll is ready. Used for the one-time startup note.
pub fn speech_ready()->bool{load_once();SPEECH.load(Ordering::Acquire)==READY}

/// One cue beep as 16-bit mono samples. Bounded to +-0.25 so it stays far under the limiter ceiling.
pub fn sine(freq_hz:u32,ms:u32,rate:u32)->Vec<i16>{
 let n=(rate as usize*ms as usize)/1000;
 (0..n).map(|i|{
  let t=i as f64/rate as f64;
  // 10 ms raised-cosine edges so the cue has no click.
  let edge=(0.01*rate as f64) as usize;
  let a=if i<edge{i as f64/edge.max(1) as f64}else if i+edge>n{(n-i) as f64/edge.max(1) as f64}else{1.};
  (0.25*a*(2.*std::f64::consts::PI*freq_hz as f64*t).sin()*32767.) as i16
 }).collect()
}

pub enum Cue{Start,Stop,Error}
fn cue_shape(c:&Cue)->(u32,u32){match c{Cue::Start=>(880,120),Cue::Stop=>(440,120),Cue::Error=>(660,400)}}

/// Play a cue on the chosen headphones device, never on a virtual cable. When no safe headphones
/// device is known or the open fails, the beep is played on the first output that is not a cable;
/// a plain MessageBeep (default device) is used only when nothing cable-like exists at all.
/// `device` is an index into the waveOut list (same order as the window's output lists).
pub fn cue(c:Cue,device:Option<usize>){
 let (f,ms)=cue_shape(&c);
 let samples=sine(f,ms,48000);
 let outputs=super::music_run::output_names();
 // An explicit choice is cable-checked in play_on. The fallback is the first non-cable output, so
 // the beep can never enter the call route (checklist R2). MessageBeep goes to the default device,
 // which waveOut cannot name, so with a cable installed the default could be the cable: then the
 // beep is skipped entirely and speech (when the client dll is present) carries the cue.
 let played=device.is_some_and(|id|unsafe{play_on(id,&samples)})||clear_mic::music::first_non_cable(&outputs).is_some_and(|id|unsafe{play_on(id,&samples)});
 if !played&&beep_fallback_allowed(&outputs){unsafe{windows_sys::Win32::System::Diagnostics::Debug::MessageBeep(if matches!(c,Cue::Error){MB_ICONERROR}else{MB_OK});}}
}

/// The MessageBeep fallback is allowed only when no output is a virtual cable: the default device
/// cannot be identified through waveOut, so any installed cable could be the default and the beep
/// would leak into the call. An empty list (enumeration failed) also refuses: nothing proven safe.
pub fn beep_fallback_allowed(outputs:&[String])->bool{!outputs.is_empty()&&outputs.iter().all(|n|!clear_mic::music::looks_like_cable(n))}

/// One-shot blocking waveOut play of a short buffer on one explicit output device. UI thread only,
/// cues are <= 400 ms. Every handle/header is released before return.
unsafe fn play_on(id:usize,samples:&[i16])->bool{
 let name=super::music_run::output_names().get(id).cloned();
 match name{Some(n) if clear_mic::music::looks_like_cable(&n)=>return false,_=>{}}
 let fmt=WAVEFORMATEX{wFormatTag:WAVE_FORMAT_PCM as u16,nChannels:1,nSamplesPerSec:48000,nAvgBytesPerSec:96000,nBlockAlign:2,wBitsPerSample:16,cbSize:0};
 let mut data=samples.to_vec().into_boxed_slice();
 let mut header:Box<WAVEHDR>=Box::new(std::mem::zeroed());
 header.lpData=data.as_mut_ptr() as *mut u8;header.dwBufferLength=(data.len()*2) as u32;
 let mut out:HWAVEOUT=null_mut();
 if waveOutOpen(&mut out,id as u32,&fmt,0,0,CALLBACK_NULL)!=0{return false}
 let mut ok=waveOutPrepareHeader(out,&mut*header,std::mem::size_of::<WAVEHDR>() as u32)==0;
 if ok{ok=waveOutWrite(out,&mut*header,std::mem::size_of::<WAVEHDR>() as u32)==0;}
 if ok{
  let wait=(samples.len()/48+500) as u32;let start=std::time::Instant::now();
  while std::ptr::addr_of!(header.dwFlags).read_volatile()&WHDR_DONE==0&&(start.elapsed().as_millis() as u32)<wait{std::thread::sleep(std::time::Duration::from_millis(10));}
 }
 waveOutUnprepareHeader(out,&mut*header,std::mem::size_of::<WAVEHDR>() as u32);
 waveOutClose(out);
 ok
}

/// Headphones device for cues: the music headphone monitor combo when set, else None (the caller's
/// non-cable fallback then applies). The self-monitor device joins this once monitoring is wired.
pub unsafe fn cue_device(hwnd:HWND)->Option<usize>{
 let _=state();
 let p=SendMessageW(super::GetDlgItem(hwnd,super::MUSIC_PHONES),CB_GETCURSEL,0,0);
 if p>0{Some((p-1) as usize)}else{None}
}
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use std::ptr::null_mut;

#[cfg(test)]mod tests{use super::*;
 #[test]fn progress_line_is_never_spoken(){
  assert!(!should_speak("Processed packets submitted to selected vendor virtual endpoint 10/20. anything"));
  assert!(!should_speak("   "));
  assert!(should_speak("Stopped: Processing overload. Never raw mic."));
  assert!(should_speak("Build 3.0.0.5. Loading exact DFN3 model."));
 }
 #[test]fn sine_is_bounded_and_sized(){
  let s=sine(880,120,48000);assert_eq!(s.len(),5760);
  assert!(s.iter().all(|x|x.abs()<=32767));
  assert!(s.iter().map(|x|x.abs()).max().unwrap()>8000,"cue must be audible");
  assert_eq!(s[0],0,"starts on a zero edge, no click");
  assert!(*s.last().unwrap()<200,"ends near zero, no click");
 }
 #[test]fn urgent_only_for_safety_stops(){
  assert!(is_urgent("Stopped: Processing overload. Never raw mic."));
  assert!(is_urgent("Processing overload. Stopping, never raw mic."));
  assert!(!is_urgent("Stopping and releasing devices..."));
  assert!(!is_urgent("Build 3.0.0.5. Loading exact DFN3 model."));
  assert!(!is_urgent("Audio worker ended. Windows capture/render close calls completed."));
 }
 #[test]fn beep_fallback_only_without_any_cable(){
  assert!(!beep_fallback_allowed(&["CABLE Input (VB-Audio Virtual Cable)".into(),"Line 1 (Virtual Audio Cable)".into()]));
  assert!(!beep_fallback_allowed(&["CABLE Input (VB-Audio Virtual Cable)".into(),"Headphones (Realtek)".into()]),"the default could be the cable; waveOut cannot tell");
  assert!(beep_fallback_allowed(&["Headphones (Realtek)".into()]));
  assert!(!beep_fallback_allowed(&[]));
 }
 #[test]fn fallback_device_skips_cables(){
  assert_eq!(clear_mic::music::first_non_cable(&["CABLE Input (VB-Audio Virtual Cable)".into(),"Headphones (Realtek)".into()]),Some(1));
  assert_eq!(clear_mic::music::first_non_cable(&["CABLE Input (VB-Audio Virtual Cable)".into()]),None);
  assert_eq!(clear_mic::music::first_non_cable(&[]),None);
 }
 #[test]fn candidate_dll_matches_bitness(){
  let c=dll_candidates();
  #[cfg(target_pointer_width="64")]{assert_eq!(c[0],"nvdaControllerClient64.dll");}
  assert!(c.iter().all(|n|n.ends_with(".dll")));
 }
}
