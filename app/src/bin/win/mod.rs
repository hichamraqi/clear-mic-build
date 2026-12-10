mod thread_metrics;
mod cpu_monitor;
mod cable;
mod clock;
mod identity;
mod diagnostics;
mod trial;
mod music_run;
mod monitor_run;
mod timing;
mod jsonlog;
mod announce;
mod updater;
mod shift_page;
use diagnostics::{Log,Event};
use std::{ptr::*,mem::*,sync::{Arc,Mutex,atomic::{AtomicBool,AtomicU32,Ordering}},thread,time::{Duration,Instant}};
use windows_sys::Win32::UI::Controls::{BST_CHECKED,BST_UNCHECKED};
use windows_sys::Win32::System::Registry::{HKEY,HKEY_CURRENT_USER,KEY_QUERY_VALUE,KEY_SET_VALUE,REG_SZ,RegCloseKey,RegDeleteValueW,RegOpenKeyExW,RegQueryValueExW,RegSetValueExW};
use windows_sys::Win32::UI::Shell::{Shell_NotifyIconW,NOTIFYICONDATAW,NIM_ADD,NIM_MODIFY,NIM_DELETE,NIF_ICON,NIF_MESSAGE,NIF_TIP,NIF_INFO,NIIF_WARNING};
use windows_sys::Win32::{Foundation::*,Graphics::Gdi::*,Media::Audio::*,System::LibraryLoader::*,UI::{Input::KeyboardAndMouse::*,WindowsAndMessaging::*}};
use clear_mic::{FRAME,transport::Route};
fn wide(s:&str)->Vec<u16>{s.encode_utf16().chain(Some(0)).collect()}
fn text(v:&[u16])->String{String::from_utf16_lossy(&v[..v.iter().position(|&c|c==0).unwrap_or(v.len())])}
// Internal opt-in retains actual DSP/transport in the binary; not a release flag.

const GAIN:i32=112;const UP:i32=113;const DOWN:i32=114;const RESET:i32=115;const ROUTE:i32=109;const INPUT:i32=101;const DELETELOG:i32=107;const START:i32=103;const STOP:i32=104;const STATUS:i32=105;const REFRESH:i32=106;const EXPORT:i32=108;
// v34: optional music mixer controls (off by default; read only when Start is pressed).
const MUSIC_ON:i32=120;const MUSIC_RENDER:i32=121;const MUSIC_PHONES:i32=122;const CALL_LEVEL:i32=123;const PHONE_LEVEL:i32=124;const DUCK:i32=125;
// Noise reduction on/off (the filter that ships inside the app; there is nothing to download).
const NOISE:i32=132;const SHIFT:i32=131;
// Self-monitor: the user hears the processed voice in their own headphones. Off by default; the device is fixed at
// Start, the volume is live, and turning it off never stops the microphone.
const MONITOR_ON:i32=133;const MONITOR_DEV:i32=134;const MON_VOL_DOWN:i32=135;const MON_VOL_UP:i32=136;const MON_VOL:i32=137;const BYPASS:i32=138;
/// Jitter target for the built-in shifter: its own delay is ~34 ms, so the buffer stays at the minimum.
const DSP_BUFFER_MS:u32=100;
/// Self-monitor ring: the most monitor audio that may wait. Older audio is dropped; the call path is never touched.
const MONITOR_BUFFER_MS:u32=80;
// Updater (docs/UPDATER-SPEC.md). Ids 140-143 are unused elsewhere.
const UPDATE_CHECK:i32=140;const UPDATE_INSTALL:i32=141;const UPDATE_LATER:i32=142;const UPDATE_RESTORE:i32=143;
/// One shared Tab order for the main window, in visual order. Used by keyboard() and by the tab-order test below.
const MAIN_TAB_ORDER:&[i32]=&[INPUT,ROUTE,GAIN,UP,DOWN,RESET,START,STOP,REFRESH,DELETELOG,STATUS,EXPORT,AUTOSTART,MUSIC_ON,MUSIC_RENDER,MUSIC_PHONES,CALL_LEVEL,PHONE_LEVEL,DUCK,NOISE,BYPASS,SHIFT,MONITOR_ON,MONITOR_DEV,MON_VOL_DOWN,MON_VOL_UP,UPDATE_CHECK,UPDATE_INSTALL,UPDATE_LATER,UPDATE_RESTORE];
#[derive(Clone,PartialEq,Eq)]struct Device{id:u32,name:String,caps:String,identity:identity::Identity}
unsafe fn input_device(id:u32)->Option<Device>{let mut c:WAVEINCAPSW=zeroed();if waveInGetDevCapsW(id as usize,&mut c,size_of::<WAVEINCAPSW>() as u32)!=0{return None}let identity=identity::index(id)?;if identity.own || identity.cable || identity.vac_lite{return None}let name_array=c.szPname;let (mid,pid,version,formats,channels)=(c.wMid,c.wPid,c.vDriverVersion,c.dwFormats,c.wChannels);Some(Device{id,name:text(&name_array),caps:format!("{mid}:{pid}:{version}:{formats}:{channels}"),identity})}
unsafe fn validate_input(input:&Device)->Result<(),String>{
 if input.id>=waveInGetNumDevs() || input_device(input.id).as_ref()!=Some(input){return Err("Microphone list changed. Refresh and select the physical microphone again".into())}Ok(())
}
struct State{pitch_live:Arc<std::sync::atomic::AtomicI32>,bypass:Arc<AtomicBool>,monitor:Arc<clear_mic::self_monitor::SelfMonitor>,monitor_note:Option<Arc<Mutex<String>>>,life:clear_mic::lifecycle::Lifecycle,gain:Arc<AtomicU32>,session:u64,inputs:Vec<Device>,outputs:Vec<String>,log:Log,stop:Arc<AtomicBool>,status:Arc<Mutex<String>>,worker:Option<thread::JoinHandle<bool>>,last:String,music_shared:Option<Arc<music_run::Shared>>}
static mut STATE:*mut State=null_mut();
/// Thread that created STATE (the UI thread). Checked by state() in debug builds.
static UI_THREAD:AtomicU32=AtomicU32::new(0);
/// The single UI state, as a reference. Invariants: STATE is set once in main before the window is shown,
/// it is freed only after the message loop ends, and only the UI thread touches it. Every caller runs inside
/// the window procedure or the message loop, so no two references are used at the same time.
/// SAFETY: the invariants above hold for every caller; the debug assertions check the non-null and thread rules.
/// The running session reads this once per audio chunk: a pitch change lands at the next hop, no restart.
unsafe fn pitch_changed(v:i32){state().pitch_live.store(v,Ordering::Relaxed);}
unsafe fn state()->&'static mut State{
 debug_assert!(!STATE.is_null(),"UI state used before it was created or after it was freed");
 debug_assert!(windows_sys::Win32::System::Threading::GetCurrentThreadId()==UI_THREAD.load(Ordering::Relaxed),"UI state used from another thread");
 &mut *STATE
}
unsafe fn child(parent:HWND,class:&str,label:&str,id:i32,x:i32,y:i32,w:i32,h:i32,style:u32)->HWND{
 let c=CreateWindowExW(0,wide(class).as_ptr(),wide(label).as_ptr(),WS_CHILD|WS_VISIBLE|style,x,y,w,h,parent,id as usize as HMENU,GetModuleHandleW(null()),null());
 let font=GetStockObject(DEFAULT_GUI_FONT);SendMessageW(c,WM_SETFONT,font as usize,1);c
}
unsafe fn refresh(hwnd:HWND){let s=state();if s.worker.is_some(){return}
 s.log.event(Event::Refresh);s.inputs.clear();
 for id in 0..waveInGetNumDevs(){if let Some(d)=input_device(id){s.inputs.push(d);}}
 let route=GetDlgItem(hwnd,ROUTE);SendMessageW(route,CB_RESETCONTENT,0,0);for r in [Route::VbCable,Route::Vac471Lite]{SendMessageW(route,CB_ADDSTRING,0,wide(r.label()).as_ptr() as isize);}SendMessageW(route,CB_SETCURSEL,usize::MAX,0);
 let cb=GetDlgItem(hwnd,INPUT);SendMessageW(cb,CB_RESETCONTENT,0,0);for d in &s.inputs{SendMessageW(cb,CB_ADDSTRING,0,wide(&format!("{} [device {}]",d.name,d.id)).as_ptr() as isize);}SendMessageW(cb,CB_SETCURSEL,usize::MAX,0);
 s.outputs=music_run::output_names();fill_music(hwnd,&s.outputs);
 *s.status.lock().unwrap()=format!("Build 3.0.0.5, stamp {}. Stopped. Choose physical headset microphone AND already-installed virtual route. No automatic route/default selection. No driver installation. Processed audio never goes to physical speakers.",clear_mic::update::STAMP);
}
// v34: music combos list the same output names as the route list; the headphone combo starts with "Off".
unsafe fn fill_music(hwnd:HWND,names:&[String]){
 let render=GetDlgItem(hwnd,MUSIC_RENDER);SendMessageW(render,CB_RESETCONTENT,0,0);for n in names{SendMessageW(render,CB_ADDSTRING,0,wide(n).as_ptr() as isize);}SendMessageW(render,CB_SETCURSEL,usize::MAX,0);
 let phones=GetDlgItem(hwnd,MUSIC_PHONES);SendMessageW(phones,CB_RESETCONTENT,0,0);SendMessageW(phones,CB_ADDSTRING,0,wide("Off: no headphone monitor").as_ptr() as isize);for n in names{SendMessageW(phones,CB_ADDSTRING,0,wide(n).as_ptr() as isize);}SendMessageW(phones,CB_SETCURSEL,0,0);
 let mon=GetDlgItem(hwnd,MONITOR_DEV);SendMessageW(mon,CB_RESETCONTENT,0,0);SendMessageW(mon,CB_ADDSTRING,0,wide("Off: no self-monitor").as_ptr() as isize);for n in names{SendMessageW(mon,CB_ADDSTRING,0,wide(n).as_ptr() as isize);}SendMessageW(mon,CB_SETCURSEL,0,0);
}
// v34: level combos hold -30..+6 dB; index = dB + 30.
unsafe fn fill_levels(hwnd:HWND){for (id,default_db) in [(CALL_LEVEL,-6i32),(PHONE_LEVEL,0i32)]{let c=GetDlgItem(hwnd,id);for db in -30..=30i32{SendMessageW(c,CB_ADDSTRING,0,wide(&format!("{db} dB")).as_ptr() as isize);}SendMessageW(c,CB_SETCURSEL,(default_db+30) as usize,0);}}
/// Monitor level in percent. Applies at once: the running session reads the same shared value.
unsafe fn set_monitor_volume(hwnd:HWND,pct:u32){let p=pct.min(100);let s=state();let _=s.monitor.set_gain(p as f32/100.);SetWindowTextW(GetDlgItem(hwnd,MON_VOL),wide(&format!("{p}%")).as_ptr());}
unsafe fn level_db(h:HWND)->i32{SendMessageW(h,CB_GETCURSEL,0,0).clamp(0,60) as i32-30}
unsafe fn adjust_call_level(hwnd:HWND,delta:i32){let c=GetDlgItem(hwnd,CALL_LEVEL);let db=clear_mic::music::clamp_level_db(level_db(c)+delta);SendMessageW(c,CB_SETCURSEL,(db+30) as usize,0);let s=state();if let Some(sh)=&s.music_shared{sh.set_call_db(db)}settings_save(&settings_from_ui(hwnd));let note=if db>12{", high level, music will be heavily compressed"}else{""};announce::speak(&format!("Music level {db} dB{note}"));}
unsafe fn set_running(hwnd:HWND,running:bool){for id in [INPUT,ROUTE,START,REFRESH,DELETELOG,MUSIC_ON,MUSIC_RENDER,MUSIC_PHONES,NOISE,MONITOR_DEV]{EnableWindow(GetDlgItem(hwnd,id),(!running) as i32);}EnableWindow(GetDlgItem(hwnd,STOP),running as i32);update_buttons(hwnd,running);}
/// Updater buttons: nothing while a session runs (the status line belongs to the audio worker then) or while a check/download is busy.
unsafe fn update_buttons(hwnd:HWND,running:bool){
 let idle=!running&&!updater::busy();
 let want=[(UPDATE_CHECK,idle),(UPDATE_INSTALL,idle&&updater::pending()),(UPDATE_LATER,idle&&updater::pending()),(UPDATE_RESTORE,idle&&updater::backup_exists())];
 let focus=GetFocus();
 for (id,on) in want{let h=GetDlgItem(hwnd,id);EnableWindow(h,on as i32);if !on&&focus==h{let c=GetDlgItem(hwnd,UPDATE_CHECK);SetFocus(if idle{c}else{GetDlgItem(hwnd,START)});}}
}
fn launch_watchdog(watchdog_stop:Arc<AtomicBool>,watchdog_ended:Arc<AtomicBool>,watchdog_log:Log,mode:clear_mic::session::Mode)->std::io::Result<thread::JoinHandle<()>>{
 thread::Builder::new().name("trial-stop-watchdog".into()).spawn(move||{
  let start=Instant::now();let mut stopping=None;
  while !watchdog_ended.load(Ordering::Acquire){
   if watchdog_stop.load(Ordering::Acquire)&&stopping.is_none(){stopping=Some(Instant::now());}
   let elapsed=start.elapsed().as_millis().min(u64::MAX as u128) as u64;
   let stopping_ms=stopping.map(|t:Instant|t.elapsed().as_millis().min(u64::MAX as u128) as u64);
   match trial::action_for(mode,elapsed,stopping_ms,watchdog_ended.load(Ordering::Acquire)){
   trial::Action::ForceExit=>{
    watchdog_log.event(Event::ForcedExitRequested);std::thread::sleep(Duration::from_millis(100));
    unsafe{windows_sys::Win32::System::Threading::TerminateProcess(windows_sys::Win32::System::Threading::GetCurrentProcess(),124);}
    std::process::abort();
   },trial::Action::Continue=>{} }
   std::thread::sleep(Duration::from_millis(50));
  }
 })

}
// v36: remembered choices and unattended start. Names and numbers only, in %LOCALAPPDATA%\ClearMic\settings.txt.
static AUTO_START:AtomicBool=AtomicBool::new(false);
fn settings_path()->Option<std::path::PathBuf>{std::env::var_os("LOCALAPPDATA").map(|l|std::path::PathBuf::from(l).join("ClearMic").join("settings.txt"))}
fn settings_load()->Option<clear_mic::settings::Settings>{let f=std::fs::File::open(settings_path()?).ok()?;let b=clear_mic::bounded_read::read(f,clear_mic::settings::MAX_FILE as u64).ok()?;Some(clear_mic::settings::Settings::parse(&String::from_utf8_lossy(&b)))}
fn settings_save(c:&clear_mic::settings::Settings){if let Some(p)=settings_path(){if let Some(d)=p.parent(){let _=std::fs::create_dir_all(d);}let tmp=p.with_extension("tmp");if std::fs::write(&tmp,c.to_text()).is_ok(){let _=std::fs::rename(&tmp,&p);}}}
unsafe fn settings_from_ui(hwnd:HWND)->clear_mic::settings::Settings{
 let s=state();let mut c=settings_load().unwrap_or_default();
 let a=SendMessageW(GetDlgItem(hwnd,INPUT),CB_GETCURSEL,0,0);if a>=0{if let Some(d)=s.inputs.get(a as usize){c.input_name=d.name.clone();}}
 let r=SendMessageW(GetDlgItem(hwnd,ROUTE),CB_GETCURSEL,0,0);if (0..=1).contains(&r){c.route=Some(r as u8);}
 c.gain_db=s.gain.load(Ordering::Relaxed);
 c.music_on=SendMessageW(GetDlgItem(hwnd,MUSIC_ON),BM_GETCHECK,0,0)==BST_CHECKED as isize;
 let m=SendMessageW(GetDlgItem(hwnd,MUSIC_RENDER),CB_GETCURSEL,0,0);c.music_render=if m>=0{s.outputs.get(m as usize).cloned().unwrap_or_default()}else{String::new()};
 let p=SendMessageW(GetDlgItem(hwnd,MUSIC_PHONES),CB_GETCURSEL,0,0);c.music_phones=if p>0{s.outputs.get((p-1) as usize).cloned().unwrap_or_default()}else{String::new()};
 c.call_db=level_db(GetDlgItem(hwnd,CALL_LEVEL));c.phones_db=level_db(GetDlgItem(hwnd,PHONE_LEVEL));
 c.ducking=SendMessageW(GetDlgItem(hwnd,DUCK),BM_GETCHECK,0,0)==BST_CHECKED as isize;
 c.noise_reduction=SendMessageW(GetDlgItem(hwnd,NOISE),BM_GETCHECK,0,0)==BST_CHECKED as isize;c.monitor_on=SendMessageW(GetDlgItem(hwnd,MONITOR_ON),BM_GETCHECK,0,0)==BST_CHECKED as isize;let md=SendMessageW(GetDlgItem(hwnd,MONITOR_DEV),CB_GETCURSEL,0,0);c.monitor_device=if md>0{s.outputs.get((md-1) as usize).cloned().unwrap_or_default()}else{String::new()};c.monitor_volume=(s.monitor.gain()*100.0).round().clamp(0.,100.) as u32;c
}
/// Puts the remembered choices back into the controls. Returns true when the microphone and route were both found, so a session can resume.
/// Nothing is chosen that was not remembered: a device that is gone stays unselected and the status says so.
unsafe fn restore_last(hwnd:HWND)->bool{
 let Some(c)=settings_load() else{return false};let s=state();shift_page::load(c.shift_on,c.pitch_semitones,c.formant_pct);
 let mut notes:Vec<&str>=Vec::new();
 if let Some(i)=(!c.input_name.is_empty()).then(||s.inputs.iter().position(|d|d.name==c.input_name)).flatten(){SendMessageW(GetDlgItem(hwnd,INPUT),CB_SETCURSEL,i,0);}else if !c.input_name.is_empty(){notes.push("The microphone used last time is not connected.");}
 if let Some(r)=c.route{SendMessageW(GetDlgItem(hwnd,ROUTE),CB_SETCURSEL,r as usize,0);}
 s.gain.store(c.gain_db,Ordering::Relaxed);SetWindowTextW(GetDlgItem(hwnd,GAIN),wide(&format!("{} dB extra, total {} dB before limiter",c.gain_db,c.gain_db+3)).as_ptr());
 SendMessageW(GetDlgItem(hwnd,CALL_LEVEL),CB_SETCURSEL,(c.call_db+30) as usize,0);SendMessageW(GetDlgItem(hwnd,PHONE_LEVEL),CB_SETCURSEL,(c.phones_db+30) as usize,0);
 SendMessageW(GetDlgItem(hwnd,DUCK),BM_SETCHECK,(if c.ducking{BST_CHECKED}else{BST_UNCHECKED}) as usize,0);
 if c.music_on{
  match s.outputs.iter().position(|n|*n==c.music_render){
   Some(i)=>{SendMessageW(GetDlgItem(hwnd,MUSIC_RENDER),CB_SETCURSEL,i,0);SendMessageW(GetDlgItem(hwnd,MUSIC_ON),BM_SETCHECK,BST_CHECKED as usize,0);
    if let Some(j)=(!c.music_phones.is_empty()).then(||s.outputs.iter().position(|n|*n==c.music_phones)).flatten(){SendMessageW(GetDlgItem(hwnd,MUSIC_PHONES),CB_SETCURSEL,j+1,0);}}
   None=>notes.push("The music cable used last time is not available, so music stays off."),
  }
 }
 SendMessageW(GetDlgItem(hwnd,NOISE),BM_SETCHECK,if c.noise_reduction{BST_CHECKED as usize}else{BST_UNCHECKED as usize},0);
 set_monitor_volume(hwnd,c.monitor_volume);
 SendMessageW(GetDlgItem(hwnd,MONITOR_ON),BM_SETCHECK,if c.monitor_on{BST_CHECKED as usize}else{BST_UNCHECKED as usize},0);
 if let Some(j)=(!c.monitor_device.is_empty()).then(||s.outputs.iter().position(|n|*n==c.monitor_device)).flatten(){SendMessageW(GetDlgItem(hwnd,MONITOR_DEV),CB_SETCURSEL,j+1,0);}else if !c.monitor_device.is_empty(){notes.push("The self-monitor device used last time is not connected, so monitoring stays off.");}
 if !notes.is_empty(){*s.status.lock().unwrap()=notes.join(" ");}
 SendMessageW(GetDlgItem(hwnd,INPUT),CB_GETCURSEL,0,0)>=0&&SendMessageW(GetDlgItem(hwnd,ROUTE),CB_GETCURSEL,0,0)>=0&&c.can_resume()
}
/// First run only: switch "start with Windows" on, once. Later choices (including turning it off) are never undone.
unsafe fn first_run_defaults(hwnd:HWND){
 let mut c=settings_load().unwrap_or_default();if c.autostart_defaulted{return}
 if autostart_enabled()||autostart_set(true){SendMessageW(GetDlgItem(hwnd,AUTOSTART),BM_SETCHECK,BST_CHECKED as usize,0);}
 c.autostart_defaulted=true;settings_save(&c);
}
/// Starts a session from the restored choices without any dialog. Refuses (status text only) when a chosen voice cannot run.
unsafe fn start_auto(hwnd:HWND){
 let s=state();if s.worker.is_some(){return}
 AUTO_START.store(true,Ordering::Relaxed);start(hwnd);AUTO_START.store(false,Ordering::Relaxed);
}
unsafe fn start(hwnd:HWND){let s=state();let auto=AUTO_START.load(Ordering::Relaxed);if s.worker.is_some(){return}
 s.log.event(Event::Start);s.log.event(Event::Timing(timing::bits()));
 let selected_route=SendMessageW(GetDlgItem(hwnd,ROUTE),CB_GETCURSEL,0,0);
 let Some(route)=Route::from_selection(selected_route)else{MessageBoxW(hwnd,wide("Choose an already-installed supported virtual route. This app cannot create Line 1 or CABLE devices, and will not install a driver.").as_ptr(),wide("Clear Mic - choose route").as_ptr(),MB_OK|MB_ICONINFORMATION);s.log.event(Event::Cancel);return};
 let a=SendMessageW(GetDlgItem(hwnd,INPUT),CB_GETCURSEL,0,0);
 if a<0{MessageBoxW(hwnd,wide("Choose the physical microphone first.").as_ptr(),wide("Clear Mic").as_ptr(),MB_OK|MB_ICONINFORMATION);s.log.event(Event::Cancel);return}
 let Some(input)=s.inputs.get(a as usize).cloned() else{return};
 if let Err(e)=validate_input(&input){s.log.event(Event::WorkerError);*s.status.lock().unwrap()=format!("Stopped: {e}");return}
 let mode=clear_mic::session::Mode::Manual;
 let music_cfg=if SendMessageW(GetDlgItem(hwnd,MUSIC_ON),BM_GETCHECK,0,0)==BST_CHECKED as isize{
  let r=SendMessageW(GetDlgItem(hwnd,MUSIC_RENDER),CB_GETCURSEL,0,0);
  let Some(render)=(r>=0).then(||s.outputs.get(r as usize).cloned()).flatten() else{MessageBoxW(hwnd,wide("Choose the music cable first, or turn music off.").as_ptr(),wide("Clear Mic - music").as_ptr(),MB_OK|MB_ICONINFORMATION);s.log.event(Event::Cancel);return};
  let p=SendMessageW(GetDlgItem(hwnd,MUSIC_PHONES),CB_GETCURSEL,0,0);
  let headphones=if p>0{s.outputs.get((p-1) as usize).cloned()}else{None};
  Some(music_run::Config{route,music_render:render,headphones,call_db:level_db(GetDlgItem(hwnd,CALL_LEVEL)),phones_db:level_db(GetDlgItem(hwnd,PHONE_LEVEL)),ducking:SendMessageW(GetDlgItem(hwnd,DUCK),BM_GETCHECK,0,0)==BST_CHECKED as isize})
 }else{None};
 let music_warning=match &music_cfg{Some(c)=>format!("\r\n\r\nMusic is ON: music from \"{}\" is mixed into the processed voice sent to {}. Headphone monitor: {}. Call music level {} dB; headphone level {} dB. Music is never recorded or saved.",c.music_render,route.label(),c.headphones.as_deref().unwrap_or("off"),c.call_db,c.phones_db),None=>String::new()};
 let monitor_on=SendMessageW(GetDlgItem(hwnd,MONITOR_ON),BM_GETCHECK,0,0)==BST_CHECKED as isize;
 let monitor_sel=SendMessageW(GetDlgItem(hwnd,MONITOR_DEV),CB_GETCURSEL,0,0);
 let monitor_device=if monitor_on{let Some(dev)=(monitor_sel>0).then(||s.outputs.get((monitor_sel-1) as usize).cloned()).flatten() else{MessageBoxW(hwnd,wide("Choose the self-monitor headphones device, or turn the self-monitor off. No audio was opened.").as_ptr(),wide("Clear Mic - self-monitor").as_ptr(),MB_OK|MB_ICONINFORMATION);s.log.event(Event::Cancel);return};Some(dev)}else{None};
 if let Some(dev)=&monitor_device{if s.monitor.enable(dev,route.label(),48000,MONITOR_BUFFER_MS).is_err(){MessageBoxW(hwnd,wide("The self-monitor device cannot be the call route. Choose your headphones, or turn the self-monitor off. No audio was opened.").as_ptr(),wide("Clear Mic - self-monitor").as_ptr(),MB_OK|MB_ICONINFORMATION);s.log.event(Event::Cancel);return}}
 let bypass_warning=if SendMessageW(GetDlgItem(hwnd,BYPASS),BM_GETCHECK,0,0)==BST_CHECKED as isize{"\r\n\r\nBypass is ON: your voice goes to the selected route unfiltered, with no noise reduction and no pitch, and the app's level matching and limiter still apply. It is not a quality setting, and you can switch it off again while the session runs."}else{""};let monitor_warning=match &monitor_device{Some(d)=>format!("\r\n\r\nSelf-monitor is ON: you will hear your processed voice on \"{d}\". Use headphones. Sound from speakers can be picked up by the microphone again and sent twice."),None=>String::new()};
 let warning=format!("Session mode: {}\r\nExtra gain: +{} dB above original +3 dB; peak ceiling remains 0.89. More gain also raises residual noise and limiting.\r\nPhysical input: {} [device {}]\r\nSelected route: {}\r\nSelect {} as MICROPHONE only inside Telegram if you want Telegram to receive the processed audio. Do not change Telegram speaker/output to the cable.\r\n\r\nOnly the selected vendor virtual playback endpoint is opened; never physical speakers. The microphone captures whenever Start is active, even if Telegram has not selected this route. Stop releases capture. Timed modes request ordinary Stop at their selected duration and keep this window open. Manual mode has no timed session cutoff. All modes keep 5-second Stop-stall and overload/queue/clock protections. Long/live operation is not certified. This does not guarantee recovery from an OS/driver failure.\r\n\r\nNo driver or default/NVDA setting is installed or changed by this app. Fresh driver installation is a separate action with a documented Windows default-change risk and is NOT performed here. VAC Lite is for private home/non-income use only. Short timed processing and clean Stop were verified on this laptop; new controls, manual/long sessions, Telegram and NVDA interaction still need acceptance.\r\n\r\nTiming diagnostics: stage durations and 1 Hz logical-processor/process CPU counters are saved locally in bounded files; no audio or extra device identity is saved by timing reports. Export diagnostics includes available timing files. No automatic upload.{music_warning}{monitor_warning}{bypass_warning}

Start?",mode.label(),s.gain.load(Ordering::Relaxed),input.name,input.id,route.label(),route.recording_label());
 if !auto&&MessageBoxW(hwnd,wide(&warning).as_ptr(),wide("Clear Mic - confirm physical input").as_ptr(),MB_OKCANCEL|MB_ICONWARNING|MB_DEFBUTTON2)!=IDOK{s.log.event(Event::Cancel);return}
 settings_save(&settings_from_ui(hwnd));
 let gain=s.gain.clone();
 let log=s.log.clone();
 s.session=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d|d.as_millis().min(u64::MAX as u128) as u64).unwrap_or(0);let session=s.session;
 s.stop.store(false,Ordering::Release);*s.status.lock().unwrap()="Build 3.0.0.5. Loading the noise reduction filter. No microphone stream open yet. Audio worker requests standard Windows MMCSS Audio scheduling only for its lifetime, with no process priority/default change. Registration failures are explicit in report. Audio-free stage timings plus 1 Hz per-logical-core/process CPU counters active. Fixed-size performance-latest.json and cpu-latest.json replace prior reports; no samples/device IDs/names saved. Export diagnostics bundles the original log with available schema-1 timing files.".into();let stop=s.stop.clone();let status=s.status.clone();let music_shared=music_cfg.as_ref().map(music_run::Shared::new);s.music_shared=music_shared.clone();let music_for_worker=music_cfg.zip(music_shared);let noise_reduction=SendMessageW(GetDlgItem(hwnd,NOISE),BM_GETCHECK,0,0)==BST_CHECKED as isize;let pitch_live=s.pitch_live.clone();let bypass_for_worker=s.bypass.clone();let monitor_for_worker=monitor_device.clone().map(|d|(d,s.monitor.clone()));
 let worker_ended=Arc::new(AtomicBool::new(false));
 let watchdog=launch_watchdog(stop.clone(),worker_ended.clone(),log.clone(),mode);
 if watchdog.is_err(){s.stop.store(true,Ordering::Release);*s.status.lock().unwrap()="Stopped: trial watchdog unavailable. No audio opened.".into();return;}
 let ended_on_spawn_failure=worker_ended.clone();let spawned=thread::Builder::new().name("clear-mic-audio".into()).spawn(move||{let outcome=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||audio(&input,route,&stop,&status,&log,session,mode,gain,music_for_worker,noise_reduction,pitch_live,bypass_for_worker,monitor_for_worker)));stop.store(true,Ordering::Release);let failed=!matches!(&outcome,Ok(Ok(())));if failed{log.event(Event::WorkerError);}if outcome.is_err(){log.event(Event::Panic);}worker_ended.store(true,Ordering::Release);log.event(Event::WorkerEnded);let line=match outcome{Ok(Ok(()))=>format!("Audio worker ended. Windows capture/render close calls completed without reported error. No system defaults were set by this app. {}",status.lock().unwrap().clone()),Ok(Err(e))=>format!("Stopped: {e}. The raw microphone was not substituted."),Err(_)=>"Stopped safely after an internal error. The raw microphone was not substituted.".into()};*status.lock().unwrap()=line;failed});match spawned{Ok(worker)=>{s.worker=Some(worker);s.life.start();set_running(hwnd,true);SetFocus(GetDlgItem(hwnd,STOP));announce::cue(announce::Cue::Start,announce::cue_device(hwnd));},Err(_)=>{clear_mic::shutdown::launch_failed(&s.stop,&ended_on_spawn_failure);s.log.event(Event::WorkerError);*s.status.lock().unwrap()="Stopped: Windows audio worker thread could not be created. No audio device opened; session watchdog retired. No raw-microphone fallback.".into();set_running(hwnd,false);}}
}
// Explicitly leave read-onlyEDITs on Tab before IsDialogMessage can consume the key.
unsafe fn keyboard(hwnd:HWND,m:&MSG)->bool{if m.message==WM_KEYDOWN&&GetKeyState(VK_CONTROL as i32)<0&&(m.wParam==VK_UP as usize||m.wParam==VK_DOWN as usize){adjust_call_level(hwnd,if m.wParam==VK_UP as usize{1}else{-1});return true}if m.message!=WM_KEYDOWN||(m.hwnd!=hwnd&&IsChild(hwnd,m.hwnd)==0)||GetKeyState(VK_CONTROL as i32)<0||GetKeyState(VK_MENU as i32)<0{return false}if shift_page::is_open(){return shift_page::keyboard(hwnd,m)}let focus=GetFocus();if focus.is_null(){return false}if m.wParam==VK_TAB as usize{let enabled:Vec<bool>=MAIN_TAB_ORDER.iter().map(|&id|{let h=GetDlgItem(hwnd,id);!h.is_null()&&IsWindowEnabled(h)!=0&&IsWindowVisible(h)!=0}).collect();if let Some(id)=clear_mic::navigation::next_id(MAIN_TAB_ORDER,&enabled,Some(GetDlgCtrlID(focus)),GetKeyState(VK_SHIFT as i32)<0){SendMessageW(GetDlgItem(hwnd,INPUT),CB_SHOWDROPDOWN,0,0);SetFocus(GetDlgItem(hwnd,id));SendMessageW(hwnd,WM_UPDATEUISTATE,(1usize<<16)|2,0);}return true}if m.wParam==VK_RETURN as usize{if m.lParam&(1isize<<30)!=0{return true}let mut class=[0u16;32];GetClassNameW(focus,class.as_mut_ptr(),32);if text(&class)=="Button"&&IsWindowEnabled(focus)!=0{SendMessageW(focus,BM_CLICK,0,0);}else if text(&class)=="ComboBox"{SendMessageW(focus,CB_SHOWDROPDOWN,0,0);}return true}false}
// v33: system-tray (hidden icons) support. Minimising hides the window and leaves a tray icon; the audio session keeps running.
// Left click / Enter on the icon restores the window; right click / Applications key opens a menu (Show / Exit).
// Exit posts WM_CLOSE, i.e. the same verified stop-and-finalize path as the window's Close button.
const TRAY_ID:u32=1;const WM_TRAY:u32=WM_APP+1;const TRAY_SHOW:usize=9001;const TRAY_EXIT:usize=9002;
static TRAY_ADDED:AtomicBool=AtomicBool::new(false);static TRAY_HIDDEN_START:AtomicBool=AtomicBool::new(false);const WM_TRAY_SHOW:u32=WM_APP+2;
static TRAY_SHOWN:AtomicBool=AtomicBool::new(false);static TRAY_RUNNING:AtomicBool=AtomicBool::new(false);static TASKBAR_CREATED:AtomicU32=AtomicU32::new(0);
fn put_text(dst:&mut [u16],s:&str){let w=wide(s);let n=w.len().min(dst.len());dst[..n].copy_from_slice(&w[..n]);dst[n-1]=0;}
unsafe fn tray_data(hwnd:HWND,running:bool)->NOTIFYICONDATAW{
 let mut nid:NOTIFYICONDATAW=zeroed();nid.cbSize=size_of::<NOTIFYICONDATAW>() as u32;nid.hWnd=hwnd;nid.uID=TRAY_ID;
 nid.uFlags=NIF_ICON|NIF_MESSAGE|NIF_TIP;nid.uCallbackMessage=WM_TRAY;nid.hIcon=LoadIconW(null_mut(),IDI_APPLICATION);
 put_text(&mut nid.szTip,if running{"Clear Mic - microphone cleaning is running. Press Enter to open."}else{"Clear Mic - stopped. Press Enter to open."});nid}
unsafe fn tray_add(hwnd:HWND,running:bool){let ok=Shell_NotifyIconW(NIM_ADD,&tray_data(hwnd,running))!=0;TRAY_ADDED.store(ok,Ordering::Relaxed);TRAY_SHOWN.store(true,Ordering::Relaxed);TRAY_RUNNING.store(running,Ordering::Relaxed);}
unsafe fn tray_remove(hwnd:HWND){let mut nid:NOTIFYICONDATAW=zeroed();nid.cbSize=size_of::<NOTIFYICONDATAW>() as u32;nid.hWnd=hwnd;nid.uID=TRAY_ID;Shell_NotifyIconW(NIM_DELETE,&nid);TRAY_SHOWN.store(false,Ordering::Relaxed);TRAY_ADDED.store(false,Ordering::Relaxed);}
unsafe fn tray_hide_window(hwnd:HWND){if STATE.is_null(){return}let running=state().worker.is_some();if !TRAY_SHOWN.load(Ordering::Relaxed){tray_add(hwnd,running);}ShowWindow(hwnd,SW_HIDE);}
unsafe fn tray_restore(hwnd:HWND){
 if TRAY_SHOWN.load(Ordering::Relaxed){tray_remove(hwnd);}
 ShowWindow(hwnd,SW_RESTORE);SetForegroundWindow(hwnd);
 if !STATE.is_null(){
  // Started hidden at Windows logon: devices may not have been ready then, so refresh the lists the first time the window opens.
  if TRAY_HIDDEN_START.swap(false,Ordering::Relaxed)&&state().worker.is_none(){refresh(hwnd);}
  let running=state().worker.is_some();SetFocus(GetDlgItem(hwnd,if running{STOP}else{START}));}
}
// Keeps the tooltip truthful and warns (balloon/notification) if the session ends by itself while the window is hidden.
unsafe fn tray_state(hwnd:HWND,running:bool){
 // At Windows startup the taskbar may not exist yet: keep retrying until the icon is really added.
 if TRAY_SHOWN.load(Ordering::Relaxed)&&!TRAY_ADDED.load(Ordering::Relaxed){tray_add(hwnd,running);}
 if !TRAY_SHOWN.load(Ordering::Relaxed)||running==TRAY_RUNNING.load(Ordering::Relaxed){return}
 let was_running=TRAY_RUNNING.swap(running,Ordering::Relaxed);
 let mut nid=tray_data(hwnd,running);
 if was_running&&!running{nid.uFlags|=NIF_INFO;put_text(&mut nid.szInfoTitle,"Clear Mic stopped");put_text(&mut nid.szInfo,"The session ended. Open Clear Mic from the tray to check the status.");nid.dwInfoFlags=NIIF_WARNING;}
 Shell_NotifyIconW(NIM_MODIFY,&nid);
}
unsafe fn tray_menu(hwnd:HWND){
 let menu=CreatePopupMenu();if menu.is_null(){return}
 AppendMenuW(menu,MF_STRING,TRAY_SHOW,wide("&Show Clear Mic").as_ptr());AppendMenuW(menu,MF_STRING,TRAY_EXIT,wide("E&xit (stop and close)").as_ptr());
 let mut p:POINT=zeroed();GetCursorPos(&mut p);SetForegroundWindow(hwnd);
 let cmd=TrackPopupMenu(menu,TPM_RETURNCMD|TPM_RIGHTBUTTON|TPM_BOTTOMALIGN,p.x,p.y,0,hwnd,null());
 PostMessageW(hwnd,WM_NULL,0,0);DestroyMenu(menu);
 match cmd as usize{TRAY_SHOW=>tray_restore(hwnd),TRAY_EXIT=>{if TRAY_SHOWN.load(Ordering::Relaxed){tray_remove(hwnd);}PostMessageW(hwnd,WM_CLOSE,0,0);}_=>{}}
}
// v33: "Start with Windows" (per-user Run key, no admin). Windows then launches this exe with --tray: hidden in the system tray.
// The microphone/route are never chosen automatically, so after sign-in open the tray icon and press Start.
const AUTOSTART:i32=116;const RUN_KEY:&str="Software\\Microsoft\\Windows\\CurrentVersion\\Run";const RUN_VALUE:&str=clear_mic::startup::RUN_VALUE;
fn autostart_exe()->String{let mut buf=[0u16;1024];let n=unsafe{GetModuleFileNameW(null_mut(),buf.as_mut_ptr(),buf.len() as u32)} as usize;let path=String::from_utf16_lossy(&buf[..n.min(buf.len())]);path}
fn autostart_command()->String{clear_mic::startup::run_command(&autostart_exe())}
// Task Manager > Startup apps stores its own enabled/disabled flag; honour it so the checkbox never lies.
const APPROVED_KEY:&str="Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run";
unsafe fn startup_disabled_by_user()->bool{
 let mut key:HKEY=null_mut();if RegOpenKeyExW(HKEY_CURRENT_USER,wide(APPROVED_KEY).as_ptr(),0,KEY_QUERY_VALUE,&mut key)!=0{return false}
 let name=wide(RUN_VALUE);let mut kind:u32=0;let mut data=[0u8;clear_mic::startup::APPROVED_BYTES];let mut size=data.len() as u32;
 let rc=RegQueryValueExW(key,name.as_ptr(),null(),&mut kind,data.as_mut_ptr(),&mut size);RegCloseKey(key);
 rc==0&&clear_mic::startup::approved_disabled(&data[..(size as usize).min(data.len())])
}
unsafe fn clear_startup_disabled(){
 let mut key:HKEY=null_mut();if RegOpenKeyExW(HKEY_CURRENT_USER,wide(APPROVED_KEY).as_ptr(),0,KEY_SET_VALUE,&mut key)!=0{return}
 RegDeleteValueW(key,wide(RUN_VALUE).as_ptr());RegCloseKey(key);
}
unsafe fn autostart_enabled()->bool{
 let mut key:HKEY=null_mut();if RegOpenKeyExW(HKEY_CURRENT_USER,wide(RUN_KEY).as_ptr(),0,KEY_QUERY_VALUE,&mut key)!=0{return false}
 let name=wide(RUN_VALUE);let mut kind:u32=0;let mut buf=vec![0u16;2048];let mut size=(buf.len()*2) as u32;
 let rc=RegQueryValueExW(key,name.as_ptr(),null(),&mut kind,buf.as_mut_ptr() as *mut u8,&mut size);RegCloseKey(key);
 if rc!=0||kind!=REG_SZ{return false}
 let len=(size as usize/2).min(buf.len());let stored=String::from_utf16_lossy(&buf[..len]);
 clear_mic::startup::run_value_matches(&stored,&autostart_exe())&&!startup_disabled_by_user()
}
unsafe fn autostart_set(on:bool)->bool{
 let mut key:HKEY=null_mut();if RegOpenKeyExW(HKEY_CURRENT_USER,wide(RUN_KEY).as_ptr(),0,KEY_SET_VALUE,&mut key)!=0{return false}
 let name=wide(RUN_VALUE);
 let rc=if on{let v=wide(&autostart_command());RegSetValueExW(key,name.as_ptr(),0,REG_SZ,v.as_ptr() as *const u8,(v.len()*2) as u32)}else{let r=RegDeleteValueW(key,name.as_ptr());if r==ERROR_FILE_NOT_FOUND{0}else{r}};
 RegCloseKey(key);if on&&rc==0{clear_startup_disabled();}rc==0
}
unsafe fn autostart_toggle(hwnd:HWND){
 let h=GetDlgItem(hwnd,AUTOSTART);let want=SendMessageW(h,BM_GETCHECK,0,0)==BST_CHECKED as isize;
 let message:&str=if autostart_set(want){if want{"Start with Windows is ON. After you sign in, Clear Mic starts minimized in the system tray. Open it from the tray and press Start."}else{"Start with Windows is OFF."}}
 else{SendMessageW(h,BM_SETCHECK,(if want{BST_UNCHECKED}else{BST_CHECKED}) as usize,0);windows_sys::Win32::System::Diagnostics::Debug::MessageBeep(MB_ICONERROR);"Could not change the Windows startup setting. Nothing was changed."};
 if !STATE.is_null(){*state().status.lock().unwrap()=message.into();}
}
unsafe extern "system" fn proc(hwnd:HWND,msg:u32,w:WPARAM,l:LPARAM)->LRESULT{match msg{
 WM_CREATE=>{
 child(hwnd,"STATIC","&Microphone input:",0,16,16,580,22,0);child(hwnd,"COMBOBOX","",INPUT,16,42,580,220,WS_TABSTOP|CBS_DROPDOWNLIST as u32|WS_VSCROLL);
 child(hwnd,"STATIC","Already-installed virtual &route (no automatic/default choice):",0,16,78,580,22,0);child(hwnd,"COMBOBOX","",ROUTE,16,104,580,180,WS_TABSTOP|CBS_DROPDOWNLIST as u32|WS_VSCROLL);
 child(hwnd,"STATIC","Gain &boost (extra; original is 0 dB):",0,16,206,360,22,0);child(hwnd,"EDIT","0 dB extra, original +3 dB",GAIN,16,230,238,24,WS_TABSTOP|WS_BORDER|ES_READONLY as u32);child(hwnd,"BUTTON","&Increase",UP,262,230,104,28,WS_TABSTOP);child(hwnd,"BUTTON","&Lower",DOWN,374,230,100,28,WS_TABSTOP);child(hwnd,"BUTTON","&Zero (original)",RESET,482,230,116,28,WS_TABSTOP);
 child(hwnd,"STATIC","Extra gain: 0 to +9 dB. Peaks stay limited; raising gain can raise residual noise.",0,16,268,580,22,0);
 child(hwnd,"BUTTON","&Start",START,16,302,100,32,WS_TABSTOP|BS_DEFPUSHBUTTON as u32);child(hwnd,"BUTTON","S&top",STOP,128,302,100,32,WS_TABSTOP);child(hwnd,"BUTTON","Refresh de&vices",REFRESH,240,302,160,32,WS_TABSTOP);child(hwnd,"BUTTON","&Delete logs",DELETELOG,412,302,160,32,WS_TABSTOP);
 child(hwnd,"BUTTON","&Export diagnostics",EXPORT,16,550,200,30,WS_TABSTOP);
 child(hwnd,"BUTTON","Start with &Windows (minimized to the system tray)",AUTOSTART,228,552,386,26,WS_TABSTOP|BS_AUTOCHECKBOX as u32);SendMessageW(GetDlgItem(hwnd,AUTOSTART),BM_SETCHECK,(if autostart_enabled(){BST_CHECKED}else{BST_UNCHECKED}) as usize,0);
 child(hwnd,"BUTTON","Play &music into the call route (optional, off by default)",MUSIC_ON,16,586,580,26,WS_TABSTOP|BS_AUTOCHECKBOX as u32);
 child(hwnd,"STATIC","Music &cable (the route the call hears music from):",0,16,618,580,20,0);child(hwnd,"COMBOBOX","",MUSIC_RENDER,16,640,580,180,WS_TABSTOP|CBS_DROPDOWNLIST as u32|WS_VSCROLL);
 child(hwnd,"STATIC","Head&phone monitor for music (optional):",0,16,676,580,20,0);child(hwnd,"COMBOBOX","",MUSIC_PHONES,16,698,580,180,WS_TABSTOP|CBS_DROPDOWNLIST as u32|WS_VSCROLL);
 child(hwnd,"STATIC","Music level into &call (dB, -30 to +30):",0,16,734,280,20,0);child(hwnd,"COMBOBOX","",CALL_LEVEL,16,756,200,160,WS_TABSTOP|CBS_DROPDOWNLIST as u32|WS_VSCROLL);
 child(hwnd,"STATIC","&Headphone music level (dB, -30 to +30):",0,320,734,276,20,0);child(hwnd,"COMBOBOX","",PHONE_LEVEL,320,756,200,160,WS_TABSTOP|CBS_DROPDOWNLIST as u32|WS_VSCROLL);
 child(hwnd,"BUTTON","Duc&k music while I speak (off by default)",DUCK,16,798,580,26,WS_TABSTOP|BS_AUTOCHECKBOX as u32);
 child(hwnd,"BUTTON","Chan&ge my voice pitch (separate page; default Off) مغيّر درجة الصوت",SHIFT,16,914,580,32,WS_TABSTOP);
 child(hwnd,"BUTTON","&Self-monitor: hear my processed voice in headphones (off by default) اسمع صوتك المعالج",MONITOR_ON,16,956,580,26,WS_TABSTOP|BS_AUTOCHECKBOX as u32);
 child(hwnd,"STATIC","Self-monitor &headphones device (your headphones, never a cable or the call route):",0,16,988,580,20,0);child(hwnd,"COMBOBOX","",MONITOR_DEV,16,1010,580,180,WS_TABSTOP|CBS_DROPDOWNLIST as u32|WS_VSCROLL);
 child(hwnd,"STATIC","Self-monitor &volume (applies at once):",0,16,1042,160,20,0);child(hwnd,"EDIT","50%",MON_VOL,16,1064,120,24,WS_TABSTOP|WS_BORDER|ES_READONLY as u32);child(hwnd,"BUTTON","&Lower",MON_VOL_DOWN,144,1064,100,28,WS_TABSTOP);child(hwnd,"BUTTON","&Increase",MON_VOL_UP,252,1064,110,28,WS_TABSTOP);
 child(hwnd,"STATIC","Use headphones. Sound from speakers can be picked up by the microphone and sent twice.",0,372,1042,224,60,0);
 child(hwnd,"BUTTON","Check for &updates",UPDATE_CHECK,16,876,170,32,WS_TABSTOP);child(hwnd,"BUTTON","Insta&ll update",UPDATE_INSTALL,196,876,130,32,WS_TABSTOP);child(hwnd,"BUTTON","Not now",UPDATE_LATER,336,876,90,32,WS_TABSTOP);child(hwnd,"BUTTON","Restore previous version",UPDATE_RESTORE,436,876,160,32,WS_TABSTOP);
 child(hwnd,"BUTTON","&Noise reduction (on by default; cleans the voice before it is sent) إزالة الضجيج",NOISE,16,834,580,32,WS_TABSTOP|BS_AUTOCHECKBOX as u32);
 child(hwnd,"BUTTON","&Bypass the filter: my voice goes to the cable unfiltered, with the app's level matching and limiter still in the path (works while running) تجاوز الفلتر: صوتي من غير فلترة، مع موازنة المستوى والليمتر",BYPASS,16,1144,580,32,WS_TABSTOP|BS_AUTOCHECKBOX as u32);
 fill_levels(hwnd);
 child(hwnd,"STATIC","Noise reduction + 3 dB + peak limiter. No automatic quality fallback.\r\nPreinstalled supported route required. No installer/default/NVDA setter. Logs exclude audio.",0,16,350,580,44,0);
 child(hwnd,"STATIC","Stat&us (read-only):",0,16,404,580,20,0);child(hwnd,"EDIT","Stopped",STATUS,16,428,580,110,WS_TABSTOP|WS_BORDER|ES_MULTILINE as u32|ES_READONLY as u32|ES_AUTOVSCROLL as u32|WS_VSCROLL);
 refresh(hwnd);set_running(hwnd,false);
 if let Some(n)=updater::startup_notice(){let s=state();let t=format!("{n} {}",s.status.lock().unwrap());*s.status.lock().unwrap()=t;}
 if !announce::speech_ready(){let s=state();*s.status.lock().unwrap()=format!("{} Speech helper not found: place nvdaControllerClient64.dll (NVDA project, LGPL-2.1) next to this exe for spoken status. The Status box shows everything regardless.",s.status.lock().unwrap());}
 SetTimer(hwnd,1,500,None);0},
 WM_COMMAND=>{match (w&0xffff) as i32{UP|DOWN|RESET=>{let s=state();let old=s.gain.load(Ordering::Relaxed);let value=match (w&0xffff) as i32{UP=>(old+1).min(clear_mic::gain::MAX_EXTRA_DB),DOWN=>old.saturating_sub(1),_=>0};s.gain.store(value,Ordering::Relaxed);let line=format!("{value} dB extra, total {} dB before limiter",value+3);SetWindowTextW(GetDlgItem(hwnd,GAIN),wide(&line).as_ptr());announce::speak(&line);},AUTOSTART=>autostart_toggle(hwnd),BYPASS=>{let s=state();let on=SendMessageW(GetDlgItem(hwnd,BYPASS),BM_GETCHECK,0,0)==BST_CHECKED as isize;s.bypass.store(on,Ordering::Relaxed);let old=s.status.lock().unwrap().clone();let line=if on{if s.worker.is_some(){"Bypass is ON, now, mid-session: your voice goes to the selected route unfiltered, with the app's level matching and limiter still in the path. Noise reduction and the pitch changer are skipped until you uncheck it. The microphone stays open."}else{"Bypass is ON: from the next Start your voice goes to the selected route unfiltered, with no noise reduction and no pitch, and the app's level matching and limiter still apply."}}else if s.worker.is_some(){"Bypass is off, now, mid-session: the filter is running again."}else{"Bypass is off: the filter runs from the next Start."};announce::speak(line);*s.status.lock().unwrap()=format!("{line}\r\n{old}");},MONITOR_ON=>{let on=SendMessageW(GetDlgItem(hwnd,MONITOR_ON),BM_GETCHECK,0,0)==BST_CHECKED as isize;let s=state();if s.worker.is_some(){if on{if s.monitor.arm().is_err(){SendMessageW(GetDlgItem(hwnd,MONITOR_ON),BM_SETCHECK,BST_UNCHECKED as usize,0);announce::speak("Self-monitor did not start. Choose the headphones device and press Start again.");}else{announce::speak("Self-monitor on. You hear your processed voice in your headphones. Use headphones only.");}}else{s.monitor.disable();announce::speak("Self-monitor off. The microphone keeps running.");}}else{announce::speak(if on{"Self-monitor will start with the session. Choose the headphones device. Use headphones only."}else{"Self-monitor off."});}settings_save(&settings_from_ui(hwnd));},
MONITOR_DEV if ((w>>16)&0xffff)==1=>{let s=state();settings_save(&settings_from_ui(hwnd));announce::speak(if s.worker.is_some(){"Self-monitor device saved. It applies at the next Start."}else{"Self-monitor device saved."});},
MON_VOL_UP|MON_VOL_DOWN=>{let s=state();let now=(s.monitor.gain()*100.0).round() as i32;let up=(w&0xffff) as i32==MON_VOL_UP;let next=(now+if up{10}else{-10}).clamp(0,100) as u32;set_monitor_volume(hwnd,next);settings_save(&settings_from_ui(hwnd));announce::speak(&format!("Self-monitor volume {next} percent"));},
NOISE=>{let on=SendMessageW(GetDlgItem(hwnd,NOISE),BM_GETCHECK,0,0)==BST_CHECKED as isize;settings_save(&settings_from_ui(hwnd));announce::speak(if on{"Noise reduction on."}else{"Noise reduction off. Your voice is sent without the filter."});},SHIFT=>shift_page::open(hwnd),UPDATE_CHECK=>updater::check(hwnd),UPDATE_INSTALL=>updater::install_update(hwnd),UPDATE_LATER=>updater::dismiss(hwnd),UPDATE_RESTORE=>updater::restore_previous(hwnd),START=>start(hwnd),STOP=>{let s=state();s.log.event(Event::Stop);s.life.request_stop();s.stop.store(true,Ordering::Release);*s.status.lock().unwrap()="Stopping and releasing devices...".into();announce::cue(announce::Cue::Stop,announce::cue_device(hwnd));},REFRESH=>refresh(hwnd),EXPORT=>{let s=state();match s.log.export(){Ok(path)=>{let bundle=std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from).map(|p|p.join("ClearMic")).ok_or_else(||std::io::Error::other("Local timing directory unavailable")).and_then(|root|clear_mic::diagnostic_bundle::create_current_with_sessions(&path,&root,s.session,&root.join("sessions")));*s.status.lock().unwrap()=match bundle{Ok(p)=>format!("Audio-free diagnostic ZIP saved locally: {}. Contains unchanged original log, SUMMARY.md with the newest structured session, and available bounded schema-1 stage/CPU reports. Nothing uploaded.",p.display()),Err(_)=>format!("Original audio-free log saved: {}. Supplemental timing ZIP unavailable; no complete timing export claimed. Nothing uploaded.",path.display())};},Err(e)=>*s.status.lock().unwrap()=format!("Diagnostic export failed: {e}")}},DELETELOG=>{let s=state();if s.worker.is_none(){let yes=MessageBoxW(hwnd,wide("Delete the diagnostic logs? They are the only record of past sessions and are deleted only here, on your request.").as_ptr(),wide("Clear Mic - delete logs").as_ptr(),MB_YESNO|MB_ICONQUESTION)==IDYES;if yes{s.log.delete();*s.status.lock().unwrap()="Diagnostic log deletion requested. Logs may restart as new events arrive.".into();}else{*s.status.lock().unwrap()="Log deletion cancelled. Nothing was deleted.".into();}}},DUCK=>{let s=state();let on=SendMessageW(GetDlgItem(hwnd,DUCK),BM_GETCHECK,0,0)==BST_CHECKED as isize;if let Some(sh)=&s.music_shared{sh.set_ducking(on)}settings_save(&settings_from_ui(hwnd));},CALL_LEVEL|PHONE_LEVEL if ((w>>16)&0xffff)==1=>{let s=state();let id=(w&0xffff) as i32;let db=level_db(GetDlgItem(hwnd,id));if let Some(sh)=&s.music_shared{if id==CALL_LEVEL{sh.set_call_db(db)}else{sh.set_phones_db(db)}}settings_save(&settings_from_ui(hwnd));if db>12{announce::speak("High level, music will be heavily compressed")}},_=>{}}0},
 WM_TIMER=>{let s=state();let finished=s.worker.as_ref().is_some_and(|h|h.is_finished());if finished{if let Some(h)=s.worker.take(){let failed=h.join().unwrap_or(true);s.life.worker_finished(failed);let previous=GetFocus();set_running(hwnd,false);if previous==GetDlgItem(hwnd,STOP)||previous.is_null(){SetFocus(GetDlgItem(hwnd,START));}if failed{announce::cue(announce::Cue::Error,announce::cue_device(hwnd));}}}
 let (dropped,failed)=s.log.counts();let message=format!("{}\r\nDiagnostic records dropped {dropped}; log I/O errors {failed}.",s.status.lock().unwrap());if message!=s.last{let spoken=s.status.lock().unwrap().clone();SetWindowTextW(GetDlgItem(hwnd,STATUS),wide(&message).as_ptr());s.last=message;announce::speak(&spoken);}
  tray_state(hwnd,s.worker.is_some());0},

 updater::WM_UPDATE_STATE=>{update_buttons(hwnd,state().worker.is_some());0},
 WM_SIZE=>{if w as u32==SIZE_MINIMIZED{tray_hide_window(hwnd);}0},
 WM_TRAY_SHOW=>{tray_restore(hwnd);0},
 WM_TRAY=>{match (l as u32)&0xffff{WM_LBUTTONUP|WM_LBUTTONDBLCLK=>tray_restore(hwnd),WM_RBUTTONUP|WM_CONTEXTMENU=>tray_menu(hwnd),_=>{}}0},
 WM_CLOSE=>{let s=state();s.log.event(Event::AppClose);s.life.request_stop();s.stop.store(true,Ordering::Release);if let Some(h)=s.worker.take(){*s.status.lock().unwrap()="Stopping...".into();let failed=h.join().unwrap_or(true);s.life.worker_finished(failed);}DestroyWindow(hwnd);0},
 WM_DESTROY=>{KillTimer(hwnd,1);if TRAY_SHOWN.load(Ordering::Relaxed){tray_remove(hwnd);}PostQuitMessage(0);0},
 _=>{if msg!=0&&msg==TASKBAR_CREATED.load(Ordering::Relaxed)&&TRAY_SHOWN.load(Ordering::Relaxed)&&!STATE.is_null(){tray_add(hwnd,state().worker.is_some());}DefWindowProcW(hwnd,msg,w,l)}}}
pub fn main(){
 // A0: scheduling switches (--no-timer-resolution, --no-power-throttle-optout). Held until the program exits.
 let _timing=timing::apply(clear_mic::policy::TimingSwitches::from_args(std::env::args().skip(1)));
 // Non-audio internal native verification of the very same stop watchdog.
 if std::env::args_os().any(|a|a=="--internal-watchdog-test"){
  let directory=std::env::temp_dir().join("ClearMicInternalWatchdogTest");
  let Ok(log)=Log::new(directory)else{std::process::exit(125)};
  if launch_watchdog(Arc::new(AtomicBool::new(true)),Arc::new(AtomicBool::new(false)),log,clear_mic::session::Mode::Manual).is_err(){std::process::exit(126)}
  loop{std::thread::sleep(Duration::from_millis(100));}
 }
 unsafe{
 // v33: single instance. A second launch (e.g. Windows startup plus a manual start) must not fight over the microphone/cable;
 // it asks the already-running copy to show itself, then exits. The mutex handle intentionally lives for the whole process.
 let single=windows_sys::Win32::System::Threading::CreateMutexW(null(),0,wide("Local\\ClearMicNativeSingleInstance").as_ptr());
 if !single.is_null()&&GetLastError()==ERROR_ALREADY_EXISTS{let existing=FindWindowW(wide("ClearMicNativeWindow").as_ptr(),null());if !existing.is_null(){AllowSetForegroundWindow(u32::MAX);PostMessageW(existing,WM_TRAY_SHOW,0,0);}return}
 // Only the eventual install helper may elevate. No log/audio/UI under admin.
 if identity::is_elevated()!=Ok(false){MessageBoxW(null_mut(),wide("Run the audio app normally, not as administrator. Only a separately reviewed installer may elevate. No logs or microphone opened.").as_ptr(),wide("Clear Mic - ordinary user required").as_ptr(),MB_OK|MB_ICONERROR);return}

 let Some(local)=std::env::var_os("LOCALAPPDATA") else{MessageBoxW(null_mut(),wide("No local application data directory; diagnostics could not start.").as_ptr(),wide("Clear Mic").as_ptr(),MB_OK|MB_ICONERROR);return};
 let log=match Log::new(std::path::PathBuf::from(local).join("ClearMic").join("diagnostics")){Ok(l)=>l,Err(e)=>{let code=e.raw_os_error().map(|c|format!(" Windows error {c}.")).unwrap_or_default();MessageBoxW(null_mut(),wide(&format!("Cannot start diagnostics.{code} Audio still runs; the Status box shows everything.")).as_ptr(),wide("Clear Mic").as_ptr(),MB_OK|MB_ICONERROR);Log::failed_stub(&e)}};log.event(Event::AppOpen);
 let state=Box::new(State{pitch_live:Arc::new(std::sync::atomic::AtomicI32::new(0)),bypass:Arc::new(AtomicBool::new(false)),monitor:Arc::new(clear_mic::self_monitor::SelfMonitor::default()),monitor_note:None,life:clear_mic::lifecycle::Lifecycle::default(),gain:Arc::new(AtomicU32::new(0)),session:0,inputs:Vec::new(),outputs:Vec::new(),log,stop:Arc::new(AtomicBool::new(false)),status:Arc::new(Mutex::new(String::new())),worker:None,last:String::new(),music_shared:None});STATE=Box::into_raw(state);UI_THREAD.store(windows_sys::Win32::System::Threading::GetCurrentThreadId(),Ordering::Relaxed);
 let inst=GetModuleHandleW(null());let class=wide("ClearMicNativeWindow");let wc=WNDCLASSW{lpfnWndProc:Some(proc),hInstance:inst,lpszClassName:class.as_ptr(),hCursor:LoadCursorW(null_mut(),IDC_ARROW),hbrBackground:(COLOR_WINDOW+1) as HBRUSH,..zeroed()};RegisterClassW(&wc);
 let hwnd=CreateWindowExW(WS_EX_CONTROLPARENT,class.as_ptr(),wide("Clear Mic - SELECTABLE SESSION beta, NOT CERTIFIED").as_ptr(),WS_OVERLAPPED|WS_CAPTION|WS_SYSMENU|WS_MINIMIZEBOX, CW_USEDEFAULT,CW_USEDEFAULT,630,1190,null_mut(),null_mut(),inst,null());
 if hwnd.is_null(){drop(Box::from_raw(STATE));return}TASKBAR_CREATED.store(RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()),Ordering::Relaxed);let resume=restore_last(hwnd);first_run_defaults(hwnd);if std::env::args_os().any(|a|a=="--tray"){TRAY_HIDDEN_START.store(true,Ordering::Relaxed);tray_add(hwnd,false);if resume{start_auto(hwnd);}}else{ShowWindow(hwnd,SW_SHOW);SetFocus(GetDlgItem(hwnd,INPUT));}let mut m:MSG=zeroed();while GetMessageW(&mut m,null_mut(),0,0)>0{if keyboard(hwnd,&m){continue}if IsDialogMessageW(hwnd,&m)==0{TranslateMessage(&m);DispatchMessageW(&m);}}drop(Box::from_raw(STATE));STATE=null_mut();}}

// WinMM owns only the sample buffers/headers registered here; all allocations
// stay at stable addresses until reset, unprepare and close complete.
struct Block{data:Box<[i16]>,header:Box<WAVEHDR>}
impl Block{fn flags(&self)->u32{unsafe{std::ptr::addr_of!(self.header.dwFlags).read_volatile()}}fn recorded(&self)->u32{unsafe{std::ptr::addr_of!(self.header.dwBytesRecorded).read_volatile()}}}
impl Block{fn new(samples:usize)->Self{let mut data=vec![0i16;samples].into_boxed_slice();let mut header:Box<WAVEHDR>=Box::new(unsafe{zeroed()});header.lpData=data.as_mut_ptr() as *mut u8;header.dwBufferLength=(samples*2) as u32;Self{data,header}}}
/// Closes the capture wake-up event. Event capture only replaces the 1 ms poll; samples and DSP are unchanged.
struct EventGuard(HANDLE);
impl Drop for EventGuard{fn drop(&mut self){if !self.0.is_null(){unsafe{CloseHandle(self.0);}}}}
struct Devices{input:HWAVEIN,ins:Vec<Block>,cleanup:Arc<AtomicBool>}
impl Drop for Devices{fn drop(&mut self){unsafe{
 // Reset returns pending buffers. If an OS/driver refuses unprepare, retain
 // registered storage rather than risk freeing memory the driver still owns.
 if !self.input.is_null(){let mut failed=waveInStop(self.input)!=0;failed|=waveInReset(self.input)!=0;for b in &mut self.ins{if b.flags()&WHDR_PREPARED!=0 && waveInUnprepareHeader(self.input,&mut*b.header,size_of::<WAVEHDR>() as u32)!=0{failed=true;}}failed|=waveInClose(self.input)!=0;if failed{self.cleanup.store(false,Ordering::Release);std::mem::forget(std::mem::take(&mut self.ins));}}
}}}
fn check(code:u32,what:&str)->Result<(),String>{if code==0{Ok(())}else{Err(format!("{what} failed (Windows audio code {code})"))}}
fn audio(input:&Device,route:Route,stop:&AtomicBool,status:&Mutex<String>,log:&Log,session:u64,mode:clear_mic::session::Mode,gain:Arc<AtomicU32>,music_cfg:Option<(music_run::Config,Arc<music_run::Shared>)>,noise_reduction:bool,pitch_live:Arc<std::sync::atomic::AtomicI32>,bypass:Arc<AtomicBool>,monitor_cfg:Option<(String,Arc<clear_mic::self_monitor::SelfMonitor>)>)->Result<(),String>{
 // v3.0.0.5: the v33 release gate is removed. The shipped build must open the
 // selected microphone on a normal launch (Enter on clear-mic.exe), as every
 // build since v28 did; nothing in packaging ever passed the trial flags.
 let report=std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from).map(|p|p.join("ClearMic").join("performance-latest.json"));
 let mut performance=clear_mic::performance::Performance::default();performance.session(session);performance.mode(mode);
 if let Some(ref p)=report{performance.save(p,clear_mic::performance::Outcome::Incomplete).map_err(|_|"Current-session diagnostic initialization failed; no audio opened".to_string())?;}else{return Err("Current-session diagnostic path unavailable; no audio opened".into())}
 if let Some(ref p)=report{let mut empty_cpu=clear_mic::cpu_metrics::History::default();empty_cpu.session(session);clear_mic::report_store::replace(&p.with_file_name("cpu-latest.json"),empty_cpu.json().as_bytes(),262144).map_err(|_|"Current-session CPU report initialization failed; no audio opened".to_string())?;}
 let mut cpu_started=false;
 // Explicit catch/finalization boundary: all filter/device/monitor ownership is
 // inside the closure and is dropped before final outcome write, even on ?/panic.
 let operation=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||->Result<(),String>{
 let _arm_before_final_report=clear_mic::shutdown::StopOnExit::new(stop);
 let factory=clear_mic::Factory::new().map_err(|e|e.to_string())?;log.event(Event::ModelReady);
 if stop.load(Ordering::Acquire){return Ok(())}
 let cleanup=Arc::new(AtomicBool::new(true));
 let mut cable=cable::Cable::open(route,cleanup.clone()).map_err(|e|format!("Explicitly selected preinstalled route required ({e}). No installation or fallback was attempted"))?;
 let _arm_stop_before_cable_close=clear_mic::shutdown::StopOnExit::new(stop);
 // v34: music is optional. A refusal or start failure leaves the voice path exactly as before and says why in the status.
 let (mut music,music_note)=match &music_cfg{Some((c,sh))=>match music_run::Pipeline::start(c,sh.clone()){Ok(p)=>(Some(p),String::new()),Err(e)=>(None,format!("Music not started: {e}. Voice runs unchanged."))},None=>(None,String::new())};
 let cpu_path=std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from).map(|p|p.join("ClearMic").join("cpu-latest.json"));
 let monitor=cpu_path.map(|p|cpu_monitor::Monitor::start(p,session)).transpose();
 cpu_started=matches!(&monitor,Ok(Some(_)));

 let mut scheduling=clear_mic::scheduling::Registration::new(thread_metrics::AudioScheduling);
 match &scheduling{Ok(_)=>performance.scheduling(1,0),Err(e)=>performance.scheduling(2,*e)}
 if let Some(ref p)=report{performance.save(p,clear_mic::performance::Outcome::Incomplete).map_err(|_|"Current-session scheduling report could not be saved; no capture opened".to_string())?;}
 let mut jl=jsonlog::JsonLog::open(session,&clear_mic::policy::TimingSwitches::from_args(std::env::args().skip(1)).describe(),&format!("{mode:?}"));
 // The self-monitor owns its own device and thread, started here and joined below so a restart never finds the
 // old device still open. It can only lose monitor audio; capture and the call never wait for it.
 let mon_stop=Arc::new(AtomicBool::new(false));let mon_note=Arc::new(Mutex::new(String::new()));
 let mon_thread=match monitor_cfg.as_ref(){Some((dev,mon))=>match monitor_run::spawn(mon.clone(),dev.clone(),mon_stop.clone(),mon_note.clone()){Ok(h)=>Some(h),Err(_)=>{*mon_note.lock().unwrap()="not started: the monitor thread could not be created; the microphone and the call are unaffected".into();None}},None=>None};
 let mut result=audio_session(input,stop,status,log,&mut cable,&factory,cleanup.clone(),&mut performance,mode,gain,&mut music,&music_note,&mut jl,noise_reduction,pitch_live,bypass,monitor_cfg.as_ref(),&mon_note);
 mon_stop.store(true,Ordering::Release);if let Some(h)=mon_thread{h.join();}
 jl.finish(&result);
 if let Ok(ref mut guard)=scheduling{let reverted=guard.finish().is_ok();performance.reverted(reverted);if !reverted{result=Err("Windows MMCSS revert failed; successful scheduling cleanup is not claimed".into());}}
 drop(scheduling);
 drop(music);
 drop(cable);
 drop(monitor);
 if !cleanup.load(Ordering::Acquire){log.event(Event::CleanupUnconfirmed);result=Err("Windows reported a device cleanup failure. Close the app, do not restart this session; no successful release is claimed".into());}
 result
 }));
 let result=match operation{Ok(result)=>result,Err(_)=>{log.event(Event::Panic);Err("Audio operation panicked; owned resources were unwound, successful release is not claimed".into())}};
 let outcome=match &result{Ok(_)=>clear_mic::performance::Outcome::Stopped,Err(e) if e.starts_with("Processing overload")=>clear_mic::performance::Outcome::Overload,_=>clear_mic::performance::Outcome::OtherError};
 let saved=report.as_ref().is_some_and(|p|performance.save(p,outcome).is_ok());
 let result=result.map_err(|e|format!("{e}. {} Timing report {}. CPU 1 Hz sampling started={cpu_started}; separate cpu-latest.json retains up to 100 samples / 128 logical processors. Empty core arrays mean unavailable. Export diagnostics bundles available timing files with the unchanged original log",performance.summary(),if saved{report.as_ref().unwrap().display().to_string()}else{"could not be saved".into()}));
 if result.is_ok(){*status.lock().unwrap()=format!("{} Timing report {}. Session: {}. Stop-stall 5 seconds remains. Export diagnostics now; window stays open.",performance.summary(),if saved{"saved for this session"}else{"could not be saved"},mode.label());}
 result
}
fn audio_session(input:&Device,stop:&AtomicBool,status:&Mutex<String>,log:&Log,driver:&mut cable::Cable,factory:&clear_mic::Factory,cleanup:Arc<AtomicBool>,performance:&mut clear_mic::performance::Performance,mode:clear_mic::session::Mode,gain:Arc<AtomicU32>,music:&mut Option<music_run::Pipeline>,music_note:&str,jl:&mut jsonlog::JsonLog,noise_reduction:bool,pitch_live:Arc<std::sync::atomic::AtomicI32>,bypass:Arc<AtomicBool>,monitor:Option<&(String,Arc<clear_mic::self_monitor::SelfMonitor>)>,monitor_note:&Arc<Mutex<String>>)->Result<(),String>{unsafe{
 let check=|code,what|{if code!=0{log.event(Event::WindowsError(code));}check(code,what)};
 let init=Instant::now();let mut processor=factory.fresh();let mut voice_path=clear_mic::voice_path::VoicePath::default();let mut clock=clock::Clock::controlled(gain.clone(),true)?; // smart boost ON: Hicham approved headroom-aware makeup (Dec 9); OFF keeps the frozen v2.1 path
 // Built-in pitch changer (Light and Full). Off builds nothing, so the path stays bit-identical.
 let ui=shift_page::current();
 if ui.on{
  let cfg=clear_mic::dsp_voice::VoiceConfig{shift_on:true,pitch_semitones:ui.pitch_semitones,formant_pct:0};
  let conv=clear_mic::dsp_voice::build_live(&cfg,pitch_live).ok_or("The pitch changer could not start.")?;
  voice_path.stage_mut().enable_builtin(conv)?;
  // The shifter holds about 34 ms of its own; 100 ms is the smallest jitter target this path allows.
  voice_path.prepare(DSP_BUFFER_MS)?;
 }
 if stop.load(Ordering::Acquire){return Ok(())}
 validate_input(input)?;
 let event_capture=clear_mic::policy::TimingSwitches::from_args(std::env::args().skip(1)).event_capture;
 // Event handle outlives `d` (declared first, dropped last), so waveIn is closed before the event is.
 let capture_event=EventGuard(if event_capture{windows_sys::Win32::System::Threading::CreateEventW(null(),0,0,null())}else{null_mut()});
 let use_event=!capture_event.0.is_null();
 let mut d=Devices{input:null_mut(),ins:Vec::with_capacity(clear_mic::policy::CAPTURE_RING),cleanup};
 let _arm_stop_before_capture_close=clear_mic::shutdown::StopOnExit::new(stop);
 let fmt=WAVEFORMATEX{wFormatTag:WAVE_FORMAT_PCM as u16,nChannels:1,nSamplesPerSec:48000,nAvgBytesPerSec:96000,nBlockAlign:2,wBitsPerSample:16,cbSize:0};
 check(if use_event{waveInOpen(&mut d.input,input.id,&fmt,capture_event.0 as usize,0,CALLBACK_EVENT)}else{waveInOpen(&mut d.input,input.id,&fmt,0,0,CALLBACK_NULL)},"Open 48kHz mono capture")?;log.event(Event::MicOpen);
 let mut actual:WAVEINCAPSW=zeroed();check(waveInGetDevCapsW(d.input as usize,&mut actual,size_of::<WAVEINCAPSW>() as u32),"Verify opened physical capture")?;
 let name_array=actual.szPname;let (mid,pid,version,formats,channels)=(actual.wMid,actual.wPid,actual.vDriverVersion,actual.dwFormats,actual.wChannels);
 if text(&name_array)!=input.name||format!("{mid}:{pid}:{version}:{formats}:{channels}")!=input.caps{return Err("Opened input differs from chosen input. Refresh and reselect".into())}
 let opened=identity::opened(d.input).map_err(|e|format!("Opened microphone identity lookup failed ({e:?}); capture not started"))?;
 if opened!=input.identity{return Err("Opened microphone interface/devnode differs from selection; capture not started".into())}
 validate_input(input)?;
 for _ in 0..clear_mic::policy::CAPTURE_RING{d.ins.push(Block::new(FRAME));let b=d.ins.last_mut().unwrap();check(waveInPrepareHeader(d.input,&mut*b.header,size_of::<WAVEHDR>() as u32),"Prepare capture")?;check(waveInAddBuffer(d.input,&mut*b.header,size_of::<WAVEHDR>() as u32),"Queue capture")?;}
 driver.begin().map_err(|e|e.to_string())?;log.event(Event::DriverArmed);
 check(waveInStart(d.input),"Start capture")?;log.event(Event::MicStarted);
 let startup=init.elapsed().as_secs_f64();let mut ii=0usize;let mut count=0u64;let mut max=0f64;let mut sum=0f64;let mut report=Instant::now();let began=Instant::now();let mut last_input=Instant::now();let mut accepted=0u64;let mut last_reset:Option<Instant>=None;let mut resets_in_window=0u32;let mut safe_resets=0u64;let mut skipped_logged=0u64;let mut skips=clear_mic::policy::RenderSkips::default();let mut debt=clear_mic::policy::Debt::default();let mut input_frame=[0f32;FRAME];let mut out_frame=[0f32;FRAME];let mut chain_frame=[0f32;FRAME];let mut chain_out=[0f32;FRAME];let mut bypass_mix=clear_mic::bypass_mix::BypassMix::new(0);let(mut v_raw_ss,mut v_raw_pk,mut v_den_ss,mut v_den_pk,mut v_out_ss,mut v_out_pk,mut v_samp)=(0f64,0f32,0f64,0f32,0f64,0f32,0u64);let mut last_note=String::new();let mut diag_note=String::new();
 while !stop.load(Ordering::Acquire){
  // Diagnostics are best-effort: a writer failure must never stop audio (3005o reviewer
  // finding). Surface the first OS error code once in the status line and keep processing.
  if diag_note.is_empty()&&log.counts().1>0{
   if let Some(code)=log.first_error_code(){log.event(Event::WindowsError(code as u32));}
   diag_note=format!(" Diagnostics unavailable{}; audio is unaffected and keeps running. Export diagnostics will be incomplete.",log.first_error_code().map(|c|format!(", Windows error {c}")).unwrap_or_default());
  }
  if d.ins[ii].flags()&WHDR_DONE==0{if last_input.elapsed()>Duration::from_secs(3){return Err(match clear_mic::policy::decide_device_event(true){Some(r)=>format!("Physical microphone supplied no full frame for three seconds. {}",r.status()),None=>"Physical microphone supplied no full frame for three seconds".into()})}if use_event{windows_sys::Win32::System::Threading::WaitForSingleObject(capture_event.0,5);}else{thread::sleep(Duration::from_millis(1));}continue}
  last_input=Instant::now();let capture_done=d.ins.iter().filter(|b|b.flags()&WHDR_DONE!=0).count();performance.queues(capture_done,0);
  // v33 safe reset: a stall longer than 40 ms leaves stale capture backlog. Discard the old frames (never raw audio)
  // and continue with the newest; stop only if the backlog keeps refilling (more than 3 resets inside 30 s).
  if last_reset.is_some_and(|t|t.elapsed()>Duration::from_secs(30)){resets_in_window=0}
  let capture_done=match clear_mic::policy::decide_capture_action(capture_done,resets_in_window){
   clear_mic::policy::CaptureAction::Proceed=>capture_done,
   clear_mic::policy::CaptureAction::Stop(r)=>return Err(r.status()),
   clear_mic::policy::CaptureAction::SafeReset{discard}=>{
    resets_in_window+=1;last_reset=Some(Instant::now());let mut left=discard;
    while left>0&&d.ins[ii].flags()&WHDR_DONE!=0{check(waveInAddBuffer(d.input,&mut*d.ins[ii].header,size_of::<WAVEHDR>() as u32),"Requeue capture during safe reset")?;ii=(ii+1)%d.ins.len();left-=1;}
    safe_resets+=1;log.event(Event::SafeReset((discard-left) as u32));
    d.ins.iter().filter(|b|b.flags()&WHDR_DONE!=0).count()
   }
  };
  clear_mic::policy::queues(capture_done,false).map_err(|r|r.status())?;
  if d.ins[ii].recorded()!=(FRAME*2) as u32{return Err("Partial capture frame".into())}
  for (x,&v) in input_frame.iter_mut().zip(d.ins[ii].data.iter()){*x=v as f32/32768.;}
  let rq=Instant::now();check(waveInAddBuffer(d.input,&mut*d.ins[ii].header,size_of::<WAVEHDR>() as u32),"Requeue capture")?;ii=(ii+1)%d.ins.len();let requeue_time=rq.elapsed();
  let cpu_before=thread_metrics::cpu_ticks();let t=Instant::now();let bypassed=bypass.load(Ordering::Relaxed);
  // Both sides of the bypass crossfade stay live every frame: the chain keeps running while the bypass is on,
  // because its output is the side the fade comes back to, and the microphone keeps filling the delay line
  // while it is off, so the fade never has to start from a cold buffer.
  if noise_reduction||voice_path.is_off(){processor.process(&input_frame,&mut chain_frame,false).map_err(|e|e.to_string())?;}else{chain_frame.copy_from_slice(&input_frame);}
  if voice_path.is_off(){chain_out.copy_from_slice(&chain_frame);}else{voice_path.process(&chain_frame,&mut chain_out).map_err(|e|e.to_string())?;}
  // The chain answers late, by its own delay; the raw side is held back by the same amount so the fade joins one
  // instant of speech to itself instead of cutting that time out of the stream. The delay may only move while the
  // filter is fully in, which is exactly when the raw side is unused.
  bypass_mix.set_delay(voice_path.delay_samples());
  bypass_mix.mix(&input_frame,&chain_out,bypassed,&mut out_frame);
  if !voice_path.is_off()&&!bypassed{for i in 0..FRAME{let(r,d,o)=(input_frame[i],chain_frame[i],out_frame[i]);v_raw_ss+=(r as f64)*(r as f64);v_raw_pk=v_raw_pk.max(r.abs());v_den_ss+=(d as f64)*(d as f64);v_den_pk=v_den_pk.max(d.abs());v_out_ss+=(o as f64)*(o as f64);v_out_pk=v_out_pk.max(o.abs());}v_samp+=FRAME as u64;}
  let model_time=t.elapsed();let stage=Instant::now();
  let ds=driver.status().map_err(|e|e.to_string())?;performance.queues(capture_done,ds.queued_bytes as usize/4);
  if let Some((_,m))=monitor{m.push(&out_frame);}
 clock.push(&out_frame,ds.queued_bytes as usize/4)?;performance.gain(clock.extra_db());
  let clock_time=stage.elapsed();let stage=Instant::now();
  // Music off (None) takes exactly the previous mono send path; music on mixes and sends the stereo block.
  while clock.pop(&mut out_frame){let sent=match music.as_mut(){None=>driver.send(&out_frame),Some(m)=>{let mixed=m.mix(&out_frame);driver.send_stereo(&mixed)}}.map_err(|e|e.to_string())?;
   if sent{accepted+=1;if let Some(run)=skips.close_run(){log.event(Event::SkipRun(run));}}
   else{let queued=driver.status().map_err(|e|e.to_string())?.queued_bytes;let now_ms=began.elapsed().as_millis() as u64;
    if let Err(r)=skips.skipped(now_ms,queued){if let Some(run)=skips.close_run(){log.event(Event::SkipRun(run));}return Err(r.status())}}}
  let render_time=stage.elapsed();let total_time=t.elapsed();let cpu_after=thread_metrics::cpu_ticks();performance.frame(model_time,clock_time,render_time,requeue_time,total_time);jl.frames=count+1;jl.resets=safe_resets;if total_time>Duration::from_millis(20){jl.stall(total_time,model_time,clock_time,render_time,requeue_time,capture_done as u64);}performance.cpu(cpu_before,cpu_after,total_time);let ms=total_time.as_secs_f64()*1000.;count+=1;sum+=ms;max=max.max(ms);if debt.frame(ms).is_err(){*status.lock().unwrap()="Processing overload. Stopping, never raw mic. No quality fallback.".into();log.event(Event::WorkerError);thread::sleep(Duration::from_millis(50));return Err("Processing overload: stopped without raw fallback".into())}
  if report.elapsed()>Duration::from_secs(1){let ds=driver.status().map_err(|e|e.to_string())?;
   let monitor_line=match monitor{Some((_,m))=>{let note=monitor_note.lock().unwrap().clone();let base=if m.is_on(){format!(" Self-monitor: {}, volume {:.0}%.",if note.is_empty(){"starting"}else{note.as_str()},m.gain()*100.)}else{" Self-monitor is off; the microphone and the call are unaffected.".to_string()};let drop=m.dropped();if drop>0{format!("{base} Monitor audio dropped {drop} samples; the call was not affected.")}else{base}},None=>String::new()};
   let music_line=match music.as_ref(){Some(m)=>format!(" {}",m.status()),None=>if music_note.is_empty(){String::new()}else{format!(" {music_note}")}};
   let stage_line=if !voice_path.is_off()&&!noise_reduction{"noise reduction off -> pitch changer -> sinc clock matching -> approved +3dB/0.89 limiter"}else{"noise reduction -> sinc clock matching -> approved +3dB/0.89 limiter"};
   log.event(Event::RenderQueue{queued:ds.queued_bytes,packets:ds.packets.min(u32::MAX as u64) as u32});jl.skips=ds.skipped;jl.heartbeat(capture_done as u64,ds.queued_bytes as u64,ds.packets as u64,clock.ppm() as i64);if ds.skipped!=skipped_logged{skipped_logged=ds.skipped;log.event(Event::RenderSkipped(ds.skipped.min(u32::MAX as u64) as u32));}
   log.event(Event::Processed);log.event(Event::ClockCorrection(clock.ppm()));*status.lock().unwrap()=format!("Processed packets submitted to selected vendor virtual endpoint {accepted}/{count}. Telegram receipt is NOT verified.\r\n{stage_line}. Frame mean {:.2}ms; max {max:.2}ms.\r\nProcessing wall time {:.1}% one core-equivalent, not process CPU. Startup {startup:.2}s. Clock correction {}ppm. Queued render bytes {}. Native underrun counters unavailable. Safe capture resets {safe_resets}. Skipped render packets {skipped_logged} (longest run {}).\r\nMicrophone remains open until Stop. No recording is saved. Audio-free 1 Hz CPU sampling and stage timing active; Export diagnostics after Stop. Mode: {}; capture elapsed {} seconds. Extra gain +{} dB before approved limiter.{music_line}{monitor_line}{diag_note}",sum/count as f64,sum/1000./began.elapsed().as_secs_f64()*100.,clock.ppm(),ds.queued_bytes,skips.longest,mode.label(),began.elapsed().as_secs(),gain.load(Ordering::Relaxed));if !voice_path.is_off(){let vs=voice_path.stats();let sec=voice_path.take_second();let n=v_samp.max(1)as f64;let e6=|ss:f64|((ss/n).sqrt()*1e6)as u64;let pk=|p:f32|(p*1e6)as u64;jl.voice(&jsonlog::VoiceRec{frames:count,gate_permille:(vs.gate_gain*1000.)as u64,gate_open:vs.gate_gain>0.5,gate_floor_e6:pk(vs.gate_floor),gate_rms_e6:pk(vs.gate_rms),raw_rms_e6:e6(v_raw_ss),raw_peak_e6:pk(v_raw_pk),den_rms_e6:e6(v_den_ss),den_peak_e6:pk(v_den_pk),cin_rms_e6:sec.cin_rms_e6,cin_peak_e6:sec.cin_peak_e6,cout_rms_e6:sec.cout_rms_e6,cout_peak_e6:sec.cout_peak_e6,out_rms_e6:e6(v_out_ss),out_peak_e6:pk(v_out_pk),chunks:vs.chunks,late:vs.late_chunks,starves:vs.starves,alive:vs.worker_alive,warming:voice_path.is_warming(),in_drop:vs.input_dropped,out_drop:vs.output_dropped,vq_samples:voice_path.queue_samples()as u64,inq_samples:sec.inq_samples,outq_samples:sec.outq_samples});(v_raw_ss,v_raw_pk,v_den_ss,v_den_pk,v_out_ss,v_out_pk,v_samp)=(0.,0.,0.,0.,0.,0.,0);let note=if !vs.worker_alive{format!(" The pitch changer stopped after {} chunks. Output stays silent; the raw microphone is never substituted. Stop and Start to retry - more latency will not fix this.",vs.chunks)}else if vs.late_chunks>0||vs.starves>0||vs.output_dropped>0{format!(" The pitch changer is behind real time: {} late chunks, {} silent gaps, {} dropped samples. Turn the pitch changer off if this continues. The raw microphone is never substituted.",vs.late_chunks,vs.starves,vs.output_dropped)}else{format!(" Pitch changer on, {} ms buffer, keeping up.",DSP_BUFFER_MS)};let note=format!("{note} Gate {:.0}% open, input RMS {:.4}, noise floor {:.4}.",vs.gate_gain*100.,vs.gate_rms,vs.gate_floor);status.lock().unwrap().push_str(&note);if note!=last_note{jl.status_note(&note);last_note=note;}}report=Instant::now();}
 }
 Ok(())
}}

#[cfg(test)]mod tests{
 /// Every control in the shared main-window order is reachable forward and backward.
 #[test]fn main_tab_order_is_reversible(){
  let enabled=[true;super::MAIN_TAB_ORDER.len()];
  for &id in super::MAIN_TAB_ORDER{
   let next=clear_mic::navigation::next_id(super::MAIN_TAB_ORDER,&enabled,Some(id),false);
   assert!(next.is_some());
   assert_eq!(clear_mic::navigation::next_id(super::MAIN_TAB_ORDER,&enabled,next,true),Some(id));
  }
  // The voice page order has the same property.
  for &id in super::shift_page::PAGE_ORDER{
   let e=[true;super::shift_page::PAGE_ORDER.len()];
   let next=clear_mic::navigation::next_id(super::shift_page::PAGE_ORDER,&e,Some(id),false);
   assert!(next.is_some());
   assert_eq!(clear_mic::navigation::next_id(super::shift_page::PAGE_ORDER,&e,next,true),Some(id));
  }
 }
 /// Idle (all enabled) and running (config controls locked) both keep Tab and Shift+Tab
 /// cyclic: every step lands on an enabled control and the walk closes back on the start.
 #[test]fn keyboard_order_stays_cyclic_with_running_and_idle_controls(){
  for order in [super::MAIN_TAB_ORDER,super::shift_page::PAGE_ORDER]{
   // idle: everything enabled; running: a repeating locked pattern, mirroring how a
   // running session disables config controls while navigation must keep working.
   for enabled in [vec![true;order.len()],order.iter().enumerate().map(|(i,_)|i%3!=1).collect::<Vec<_>>()]{
    let reachable=enabled.iter().filter(|&&e|e).count();
    let first=order[enabled.iter().position(|&e|e).unwrap()];
    for reverse in [false,true]{
     let mut cur=Some(first);
     for _ in 0..reachable{
      cur=clear_mic::navigation::next_id(order,&enabled,cur,reverse);
      let id=cur.expect("an enabled control is always reachable");
      assert!(enabled[order.iter().position(|&x|x==id).unwrap()],"locked control focused");
     }
     assert_eq!(cur,Some(first),"visiting every enabled control must close the cycle");
    }
   }
  }
 }
}
