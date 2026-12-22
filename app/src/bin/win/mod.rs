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
mod resmon;
mod announce;
mod updater;
mod shift_page;
mod quality_page;
mod settings_page;
use diagnostics::{Log,Event};
use std::{ptr::*,mem::*,sync::{Arc,Mutex,atomic::{AtomicBool,AtomicU32,Ordering}},thread,time::{Duration,Instant}};
use windows_sys::Win32::UI::Controls::{BST_CHECKED,BST_UNCHECKED};
use windows_sys::Win32::System::Registry::{HKEY,HKEY_CURRENT_USER,KEY_QUERY_VALUE,KEY_SET_VALUE,REG_SZ,RegCloseKey,RegDeleteValueW,RegOpenKeyExW,RegQueryValueExW,RegSetValueExW};
use windows_sys::Win32::UI::Shell::{Shell_NotifyIconW,NOTIFYICONDATAW,NIM_ADD,NIM_MODIFY,NIM_DELETE,NIF_ICON,NIF_MESSAGE,NIF_TIP,NIF_INFO,NIIF_WARNING};
use windows_sys::Win32::{Foundation::*,Graphics::Gdi::*,Media::Audio::*,System::LibraryLoader::*,UI::{Input::KeyboardAndMouse::*,WindowsAndMessaging::*}};
use clear_mic::{FRAME,transport::Route};
/// Startup trace, written before anything else can fail: %LOCALAPPDATA%\ClearMic\bootstrap.log.
/// A start that dies before the session log opens still leaves a line saying how far it got.
fn boot(msg:&str){
 let Some(dir)=std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from).map(|p|p.join("ClearMic"))else{return};
 let _=std::fs::create_dir_all(&dir);
 let path=dir.join("bootstrap.log");
 if std::fs::metadata(&path).map(|m|m.len()>65536).unwrap_or(false){let _=std::fs::rename(&path,dir.join("bootstrap.log.1"));}
 let ms=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d|d.as_millis()).unwrap_or(0);
 use std::io::Write;
 if let Ok(mut f)=std::fs::OpenOptions::new().create(true).append(true).open(&path){let _=writeln!(f,"{ms} {msg}");}
}
fn wide(s:&str)->Vec<u16>{s.encode_utf16().chain(Some(0)).collect()}
fn text(v:&[u16])->String{String::from_utf16_lossy(&v[..v.iter().position(|&c|c==0).unwrap_or(v.len())])}
// Internal opt-in retains actual DSP/transport in the binary; not a release flag.

const GAIN:i32=112;const UP:i32=113;const DOWN:i32=114;const RESET:i32=115;const ROUTE:i32=109;const INPUT:i32=101;const DELETELOG:i32=107;const START:i32=103;const STOP:i32=104;const STATUS:i32=105;const REFRESH:i32=106;const EXPORT:i32=108;
// v34: optional music mixer controls (off by default; read only when Start is pressed).
const MUSIC_ON:i32=120;const MUSIC_RENDER:i32=121;const MUSIC_PHONES:i32=122;const CALL_LEVEL:i32=123;const PHONE_LEVEL:i32=124;const DUCK:i32=125;
// Noise reduction on/off (the filter that ships inside the app; there is nothing to download).
const NOISE:i32=132;const SHIFT:i32=131;
// Noise-reduction model choice (applies at the next Start) and how much the model may cut from the voice.
const MODEL:i32=144;const ATT_VALUE:i32=145;const ATT_DOWN:i32=146;const ATT_UP:i32=147;
// Self-monitor: the user hears the processed voice in their own headphones. Off by default; the device is fixed at
// Start, the volume is live, and turning it off never stops the microphone.
const MONITOR_ON:i32=133;const MONITOR_DEV:i32=134;const MON_VOL_DOWN:i32=135;const MON_VOL_UP:i32=136;const MON_VOL:i32=137;const BYPASS:i32=138;
/// Jitter target for the built-in shifter: its own delay is ~34 ms, so the buffer stays at the minimum.
const DSP_BUFFER_MS:u32=100;
/// Windows resets an audio endpoint when the power state changes, and the charger going in is the common
/// case: the driver then stops delivering frames for a moment. That is a device event, not a fault.
const DEVICE_EVENT_GRACE_MS:u64=10_000;
/// With no device event pending, a microphone that stops delivering is believed after this long.
const CAPTURE_SILENCE_MS:u64=3_000;
/// After the grace the worker pauses instead of failing: it says so and gives the endpoint this long to
/// come back. The app never exits, and never substitutes the raw microphone, for a device event.
const DEVICE_PAUSE_LIMIT_MS:u64=30_000;
/// Self-monitor ring: the most monitor audio that may wait. Older audio is dropped; the call path is never touched.
const MONITOR_BUFFER_MS:u32=80;
/// One heartbeat per 100 processed frames, i.e. per second of audio. A wall-clock deadline alone made the
/// heartbeat land every 1008 ms, because the processing of the frame it fired on was added to the interval.
const HEARTBEAT_MS:u64=1000;
// Audio quality page button. The page's own controls use ids 190-207.
const QUALITY:i32=139;
// Settings view: one button on the main page, three tabs and a close button inside it. These ids live in the
// same window as the model picker, so they must not reuse 144-147: two controls with one id make GetDlgItem
// answer for the wrong one, and a click on the attenuation buttons would switch tabs instead.
const SETTINGS:i32=150;const TAB_DEVICES:i32=151;const TAB_MUSIC:i32=152;const TAB_VOICE:i32=153;const CLOSE_SETTINGS:i32=154;
// Labels are controls too: a label whose control is hidden must hide with it, or the page reads nonsense.
const LBL_MIC:i32=160;const LBL_ROUTE:i32=161;const LBL_GAIN:i32=162;const LBL_GAINNOTE:i32=163;
const LBL_MUSIC_RENDER:i32=164;const LBL_MUSIC_PHONES:i32=165;const LBL_CALL:i32=166;const LBL_PHONES:i32=167;
const LBL_MONDEV:i32=168;const LBL_MONVOL:i32=169;const LBL_MONNOTE:i32=170;const LBL_INFO:i32=171;
// Updater (docs/UPDATER-SPEC.md). Ids 140-143 are unused elsewhere.
const UPDATE_CHECK:i32=140;const UPDATE_INSTALL:i32=141;const UPDATE_LATER:i32=142;const UPDATE_RESTORE:i32=143;
/// One shared Tab order for the main window, in visual order. Used by keyboard() and by the tab-order test below.
/// The main page holds four controls. Everything else is inside the settings view.
const MAIN_TAB_ORDER:&[i32]=&[SETTINGS,START,STOP,STATUS];
/// Which page is showing: the main one (Start, Stop, Settings, status) or the settings view with one of
/// its three tabs. One window, one set of controls: nothing is created twice and nothing is reparented,
/// so every existing handler keeps reading the same control ids it always read.
#[derive(Clone,Copy,PartialEq,Eq,Debug)]enum Mode{Main,Devices,Music,Voice}
static MODE:AtomicU32=AtomicU32::new(0);
fn mode()->Mode{match MODE.load(Ordering::Relaxed){1=>Mode::Devices,2=>Mode::Music,3=>Mode::Voice,_=>Mode::Main}}
fn set_mode(m:Mode){MODE.store(match m{Mode::Main=>0,Mode::Devices=>1,Mode::Music=>2,Mode::Voice=>3},Ordering::Relaxed);}
/// The Tab walk for the page that is showing. `navigation::next_id` already skips hidden and disabled
/// controls, so a hidden group is unreachable without a second list to keep in step.
fn tab_order(m:Mode)->Vec<i32>{
 match m{
  Mode::Main=>vec![SETTINGS,START,STOP,STATUS],
  Mode::Devices=>vec![TAB_DEVICES,TAB_MUSIC,TAB_VOICE,INPUT,ROUTE,REFRESH,GAIN,UP,DOWN,RESET,AUTOSTART,EXPORT,DELETELOG,UPDATE_CHECK,UPDATE_INSTALL,UPDATE_LATER,UPDATE_RESTORE,CLOSE_SETTINGS,STATUS],
  Mode::Music=>vec![TAB_DEVICES,TAB_MUSIC,TAB_VOICE,CLOSE_SETTINGS,STATUS],
  Mode::Voice=>vec![TAB_DEVICES,TAB_MUSIC,TAB_VOICE,CLOSE_SETTINGS,STATUS],
 }
}
unsafe fn show_if(hwnd:HWND,id:i32,on:bool){let h=GetDlgItem(hwnd,id);if !h.is_null(){ShowWindow(h,if on{SW_SHOW}else{SW_HIDE});}}
/// Show exactly the controls of the page that is showing. The status box stays: it is what a screen
/// reader reads, and it is as useful while choosing a device as while running.
unsafe fn apply_mode(hwnd:HWND){
 let m=mode();let settings=m!=Mode::Main;
 for id in [START,STOP,SETTINGS]{show_if(hwnd,id,!settings);}
 for id in [TAB_DEVICES,TAB_MUSIC,TAB_VOICE,CLOSE_SETTINGS]{show_if(hwnd,id,settings);}
 let (devices,music,voice)=(m==Mode::Devices,m==Mode::Music,m==Mode::Voice);
 for id in [INPUT,ROUTE,REFRESH,GAIN,UP,DOWN,RESET,AUTOSTART,EXPORT,DELETELOG,UPDATE_CHECK,UPDATE_INSTALL,UPDATE_LATER,UPDATE_RESTORE,LBL_MIC,LBL_ROUTE,LBL_GAIN,LBL_GAINNOTE]{show_if(hwnd,id,devices);}
 for id in [LBL_MUSIC_RENDER,LBL_MUSIC_PHONES,LBL_CALL,LBL_PHONES]{show_if(hwnd,id,music);}
 for id in [LBL_INFO]{show_if(hwnd,id,voice);}
 for id in [TAB_DEVICES,TAB_MUSIC,TAB_VOICE]{let h=GetDlgItem(hwnd,id);if !h.is_null(){let on=id==match m{Mode::Devices=>TAB_DEVICES,Mode::Music=>TAB_MUSIC,_=>TAB_VOICE};SendMessageW(h,BM_SETCHECK,(if on&&settings{BST_CHECKED}else{BST_UNCHECKED}) as usize,0);}}
 // A hidden control can still hold the focus; a screen reader then reads a control nobody can see.
 let focus=GetFocus();if !focus.is_null()&&IsWindowVisible(focus)==0{SetFocus(GetDlgItem(hwnd,match m{Mode::Main=>SETTINGS,_=>TAB_DEVICES}));}
}
#[derive(Clone,PartialEq,Eq)]struct Device{id:u32,name:String,caps:String,identity:identity::Identity}
unsafe fn input_device(id:u32)->Option<Device>{let mut c:WAVEINCAPSW=zeroed();if waveInGetDevCapsW(id as usize,&mut c,size_of::<WAVEINCAPSW>() as u32)!=0{return None}let identity=identity::index(id)?;if identity.own || identity.cable || identity.vac_lite{return None}let name_array=c.szPname;let (mid,pid,version,formats,channels)=(c.wMid,c.wPid,c.vDriverVersion,c.dwFormats,c.wChannels);Some(Device{id,name:text(&name_array),caps:format!("{mid}:{pid}:{version}:{formats}:{channels}"),identity})}
/// The same physical microphone as `want`, even when Windows gave it a new index after a re-plug.
/// The index is not identity: a 3.5 mm or USB microphone usually comes back as a different device
/// number, and matching on the number alone would call it a different device.
unsafe fn find_same_device(want:&Device)->Option<Device>{
 let exact=|d:&Device|d.identity==want.identity&&clear_mic::settings::same_name(&d.name,&want.name)&&d.caps==want.caps;
 let named=|d:&Device|clear_mic::settings::same_name(&d.name,&want.name)&&d.caps==want.caps;
 let same_caps=|d:&Device|d.caps==want.caps;
 let mut present:Vec<Device>=Vec::new();
 for id in 0..waveInGetNumDevs(){if let Some(d)=input_device(id){present.push(d);}}
 // 1. the same device: same identity, name and capabilities.
 if let Some(d)=present.iter().find(|d|exact(d)){return Some(d.clone())}
 // 2. the same microphone after Windows gave it a new devnode (a re-plug can do that).
 if let Some(d)=present.iter().find(|d|named(d)){return Some(d.clone())}
 // 3. only when exactly one device has the same capabilities, so an ambiguous list never picks one.
 let matching:Vec<&Device>=present.iter().filter(|d|same_caps(d)).collect();
 if matching.len()==1{return Some(matching[0].clone())}
 None
}
/// True when the selected virtual route is installed right now. The saved route is only resumed when
/// its endpoint exists, so a missing cable cannot make the automatic start fail on every attempt.
unsafe fn route_present(route:Route)->bool{music_run::output_names().iter().any(|n|route.accepts_render_label(n))}
/// The microphones that are connected right now, for a message that has to say what the member can choose.
unsafe fn available_microphones(limit:usize)->String{
 let names:Vec<String>=(0..waveInGetNumDevs()).filter_map(|id|input_device(id)).map(|d|d.name).collect();
 if names.is_empty(){return "no microphone is connected".to_string()}
 let shown:Vec<String>=names.iter().take(limit).cloned().collect();
 if names.len()>limit{format!("{} and {} more",shown.join(", "),names.len()-limit)}else{shown.join(", ")}
}
unsafe fn validate_input(input:&Device)->Result<(),String>{
 if find_same_device(input).is_none(){return Err("The selected microphone is not connected any more. Plug it in, press Refresh devices, and choose it again".into())}Ok(())
}
struct State{pitch_live:Arc<std::sync::atomic::AtomicI32>,bypass:Arc<AtomicBool>,monitor:Arc<clear_mic::self_monitor::SelfMonitor>,monitor_note:Option<Arc<Mutex<String>>>,life:clear_mic::lifecycle::Lifecycle,gain:Arc<AtomicU32>,session:u64,inputs:Vec<Device>,outputs:Vec<String>,log:Log,stop:Arc<AtomicBool>,status:Arc<Mutex<String>>,worker:Option<thread::JoinHandle<bool>>,last:String,music_shared:Option<Arc<music_run::Shared>>,
 /// Audio-quality switches shared with the running session: the page writes, the audio thread reads.
 quality:Option<Arc<clear_mic::quality::Live>>,
 /// Automatic start: the saved choices are retried until their devices are there.
 auto_pending:bool,auto_next:Instant,auto_logged:Instant,auto_tries:u64,started_at:Instant,
 /// Sessions that failed in a row inside a minute, and whether automatic starting has been stopped.
 fail_streak:u32,fail_last:Option<Instant>,auto_blocked:bool}
static mut STATE:*mut State=null_mut();
/// Set only when the member asked for the session to end (Stop, the window close, or Windows ending it).
/// The engine's own arming guard sets the stop flag on every error path; without this separate flag a
/// fault at startup read as a member stop and the real reason was thrown away.
static MEMBER_STOP:AtomicBool=AtomicBool::new(false);
/// Set when the window is closing, so the session log can say the close path stopped the session.
static CLOSING:AtomicBool=AtomicBool::new(false);
/// Set when a session ended because a device went away, so the window refreshes its device lists.
static DEVICE_FAULT_END:AtomicBool=AtomicBool::new(false);
/// Set by WM_DEVICECHANGE: Windows says a device came or went. The audio wait and the automatic start
/// look once when it happens, instead of asking the device list on a timer.
static DEVICE_CHANGED:AtomicBool=AtomicBool::new(false);
/// One-shot retry timer for the automatic start. It is armed with a growing delay, never repeated.
const TIMER_RETRY:usize=2;
/// Restarts counted for the whole process, not per session: a microphone that fails again and again
/// used to start a fresh session with a fresh allowance, which is a hot loop (a session every second,
/// with the model re-read every time). Three restarts in five minutes is the ceiling for the process.
static RESTARTS:Mutex<Option<(clear_mic::restart::Guard,Instant)>>=Mutex::new(None);
/// Asks the process-wide guard. `None` means refused.
fn ask_restart()->Option<usize>{
 let mut slot=RESTARTS.lock().unwrap();
 let (guard,began)=slot.get_or_insert_with(||(clear_mic::restart::Guard::default(),Instant::now()));
 let now=began.elapsed().as_millis().min(u64::MAX as u128) as u64;
 match guard.request(now){clear_mic::restart::Restart::Allowed{count}=>Some(count),clear_mic::restart::Restart::Refused{..}=>None}
}
fn restarts_recent()->usize{RESTARTS.lock().unwrap().as_ref().map(|(g,_)|g.recent()).unwrap_or(0)}
unsafe fn arm_retry(hwnd:HWND,tries:u64){
 // 1 s, 2 s, 4 s, 8 s, 16 s, then 30 s: a retry, not a poll.
 let delay=1000u32.saturating_mul(1<<tries.min(5)).min(30000);
 SetTimer(hwnd,TIMER_RETRY,delay,None);
}
/// Thread that created STATE (the UI thread). Checked by state() in every build, release included.
static UI_THREAD:AtomicU32=AtomicU32::new(0);
/// The single UI state, as a reference. Invariants: STATE is set once in main before the window is shown,
/// it is freed only after the message loop ends, and only the UI thread touches it. Every caller runs inside
/// the window procedure or the message loop, so no two references are used at the same time.
/// TODO(technical debt, decided Dec 20): returning `&'static mut` would be aliasing-unsound if a caller ever
/// held one reference across another state() call. It is left as it is on purpose: every access is on the one
/// UI thread and the null and thread checks are assertions in every build, release included. The clean fix
/// (interior mutability for every State field, or a lock) touches the whole UI module and risks a deadlock on
/// nested calls, so it waits for a quiet round after the release is stable.
/// SAFETY: the invariants above hold for every caller; the debug assertions check the non-null and thread rules.
/// The running session reads this once per audio chunk: a pitch change lands at the next hop, no restart.
unsafe fn pitch_changed(v:i32){state().pitch_live.store(v,Ordering::Relaxed);}
unsafe fn state()->&'static mut State{
 assert!(!STATE.is_null(),"UI state used before it was created or after it was freed");
 assert!(windows_sys::Win32::System::Threading::GetCurrentThreadId()==UI_THREAD.load(Ordering::Relaxed),"UI state used from another thread");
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
 *s.status.lock().unwrap()=format!("{}, stamp {}. Stopped. Choose physical headset microphone AND already-installed virtual route. No automatic route/default selection. No driver installation. Processed audio never goes to physical speakers.",jsonlog::identity(),clear_mic::update::STAMP);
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
unsafe fn adjust_call_level(hwnd:HWND,delta:i32){
 // The music level lives in the settings file now; Ctrl+Up/Down changes the saved value and the running session.
 let mut c=settings_load().unwrap_or_default();
 c.call_db=clear_mic::music::clamp_level_db(c.call_db+delta);
 settings_save(&c);
 let s=state();if let Some(sh)=&s.music_shared{sh.set_call_db(c.call_db)}
 announce::speak(&format!("Call music level {} dB. مستوى موسيقى المكالمة {} dB.",c.call_db,c.call_db));
 let _=hwnd;}
unsafe fn ui_model(hwnd:HWND)->clear_mic::denoise::Model{let i=SendMessageW(GetDlgItem(hwnd,MODEL),CB_GETCURSEL,0,0);if i<0{return clear_mic::denoise::Model::default()}clear_mic::denoise::Model::ALL.get(i as usize).copied().unwrap_or_default()}
/// The attenuation limit shown in its read-only box, clamped to what the UI offers.
unsafe fn ui_attn()->u32{ATTN.load(Ordering::Relaxed).min(clear_mic::denoise::MAX_ATTN_LIMIT_DB)}
static ATTN:std::sync::atomic::AtomicU32=std::sync::atomic::AtomicU32::new(clear_mic::denoise::DEFAULT_ATTN_LIMIT_DB);
unsafe fn show_attn(hwnd:HWND){let v=ui_attn();let line=if v==0{"No limit".to_string()}else{format!("{v} dB")};SetWindowTextW(GetDlgItem(hwnd,ATT_VALUE),wide(&line).as_ptr());}
unsafe fn fill_models(hwnd:HWND,chosen:clear_mic::denoise::Model){let c=GetDlgItem(hwnd,MODEL);SendMessageW(c,CB_RESETCONTENT,0,0);for &m in clear_mic::denoise::Model::ALL{let label=if clear_mic::denoise::available(m,None).is_ok(){m.label().to_string()}else{format!("{} - not installed: {} مش موجود",m.label(),clear_mic::denoise::short_name(m))};SendMessageW(c,CB_ADDSTRING,0,wide(&label).as_ptr() as isize);}SendMessageW(c,CB_SETCURSEL,clear_mic::denoise::Model::ALL.iter().position(|m|*m==chosen).unwrap_or(0),0);}
unsafe fn set_running(hwnd:HWND,running:bool){for id in [INPUT,ROUTE,START,REFRESH,DELETELOG]{EnableWindow(GetDlgItem(hwnd,id),(!running) as i32);}EnableWindow(GetDlgItem(hwnd,STOP),running as i32);update_buttons(hwnd,running);}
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
    watchdog_log.event(Event::Exit(3));watchdog_log.event(Event::ForcedExitRequested);std::thread::sleep(Duration::from_millis(100));
    unsafe{windows_sys::Win32::System::Threading::TerminateProcess(windows_sys::Win32::System::Threading::GetCurrentProcess(),124);}
    std::process::abort();
   },trial::Action::Continue=>{} }
   std::thread::sleep(Duration::from_millis(50));
  }
 })

}
/// Which stage of the chain took the voice. Named so the log says where to look instead of "the audio".
#[derive(Clone,Copy,PartialEq,Eq,Debug)]enum Stage{Model,Voice}
// v36: remembered choices and unattended start. Names and numbers only, in %LOCALAPPDATA%\ClearMic\settings.txt.
static AUTO_START:AtomicBool=AtomicBool::new(false);
fn settings_path()->Option<std::path::PathBuf>{std::env::var_os("LOCALAPPDATA").map(|l|std::path::PathBuf::from(l).join("ClearMic").join("settings.txt"))}
/// Reads the remembered choices. Both outcomes are written to the startup trace with the exact path, so a
/// file that was placed somewhere else, or not read at all, is visible instead of being guessed at.
fn settings_load()->Option<clear_mic::settings::Settings>{
 let p=settings_path()?;
 let f=match std::fs::File::open(&p){Ok(f)=>f,Err(e)=>{boot(&format!("settings: not read from {} ({e})",p.display()));return None}};
 let b=match clear_mic::bounded_read::read(f,clear_mic::settings::MAX_FILE as u64){Ok(b)=>b,Err(e)=>{boot(&format!("settings: not read from {} ({e})",p.display()));return None}};
 boot(&format!("settings: read {} bytes from {}",b.len(),p.display()));
 Some(clear_mic::settings::Settings::parse(&String::from_utf8_lossy(&b)))
}
/// The quality switches the running audio thread reads. None before the window exists.
fn quality_live()->Option<Arc<clear_mic::quality::Live>>{unsafe{if STATE.is_null(){None}else{state().quality.clone()}}}
/// Writes the remembered choices. A failure is reported, not swallowed: a member whose settings do not
/// persist should hear it once, not discover it at the next launch.
fn settings_save(c:&clear_mic::settings::Settings){
 let Some(p)=settings_path()else{return};
 let mut problem:Option<String>=None;
 if let Some(d)=p.parent(){if let Err(e)=std::fs::create_dir_all(d){problem=Some(format!("{e}"))}}
 // A copy of the last good file is kept beside it, and the new one lands by rename, so a crash mid-write can
 // never leave half a settings file behind.
 if problem.is_none()&&p.is_file(){let _=std::fs::copy(&p,p.with_extension("bak"));}
 if problem.is_none(){let tmp=p.with_extension("tmp");if let Err(e)=std::fs::write(&tmp,c.to_text()){problem=Some(format!("{e}"))}else if let Err(e)=std::fs::rename(&tmp,&p){problem=Some(format!("{e}"))}}
 if let Some(e)=problem{boot(&format!("settings save failed: {e}"));unsafe{if !STATE.is_null(){let old=state().status.lock().unwrap().clone();*state().status.lock().unwrap()=format!("Settings could not be saved ({e}). This session keeps its settings; the next launch may not.\r\n{old}");}announce::speak("Settings could not be saved.");}}
}
unsafe fn settings_from_ui(hwnd:HWND)->clear_mic::settings::Settings{
 let s=state();let mut c=settings_load().unwrap_or_default();
 let a=SendMessageW(GetDlgItem(hwnd,INPUT),CB_GETCURSEL,0,0);if a>=0{if let Some(d)=s.inputs.get(a as usize){c.input_name=d.name.clone();c.input_interface=d.identity.interface.clone();}}
 let r=SendMessageW(GetDlgItem(hwnd,ROUTE),CB_GETCURSEL,0,0);if (0..=1).contains(&r){c.route=Some(r as u8);}
 c.gain_db=s.gain.load(Ordering::Relaxed);
 // Music and its levels live on the settings page now: nothing here reads those controls.
 // Noise reduction, the model and the attenuation limit live on the settings page now: this reads
 // nothing for them, so a save from here can never overwrite what that page wrote.
 // Self-monitor lives on the settings page now: nothing here reads those controls.
 c
}
/// Puts the remembered choices back into the controls. Returns true when the microphone and route were both found, so a session can resume.
/// Nothing is chosen that was not remembered: a device that is gone stays unselected and the status says so.
unsafe fn restore_last(hwnd:HWND)->bool{
 let Some(c)=settings_load() else{
  // Nothing to restore is worth saying out loud: it is the difference between "my file was ignored" and "the
  // file is not where the app looks", and both used to look the same on screen.
  if let Some(p)=settings_path(){let line=format!("No settings file at {}. The built-in defaults are in use; every change here writes that file.",p.display());boot(&format!("restore: {line}"));unsafe{if !STATE.is_null(){*state().status.lock().unwrap()=line;}}}
  return false};
 let s=state();shift_page::load(c.shift_on,c.pitch_semitones,c.formant_pct);quality_page::load(c.quality);
 let mut notes:Vec<String>=Vec::new();
 if let Some(p)=settings_path(){notes.push(format!("Settings read from {}.",p.display()));}
 // The device interface is the strongest match; the name is the fallback for a saved file from before it
 // was stored, and for a re-plug that gave the same microphone a new devnode.
 let by_interface=||(!c.input_interface.is_empty()).then(||s.inputs.iter().position(|d|d.identity.interface==c.input_interface)).flatten();
 let by_name=||(!c.input_name.is_empty()).then(||s.inputs.iter().position(|d|clear_mic::settings::same_device(&c.input_name,&d.name))).flatten();
 if let Some(i)=by_interface().or_else(by_name){SendMessageW(GetDlgItem(hwnd,INPUT),CB_SETCURSEL,i,0);}else if !c.input_name.is_empty(){notes.push(format!("The microphone used last time (\"{}\") is not connected. Connected now: {}. Press Refresh (F5) after plugging it in.",c.input_name,available_microphones(3)));}
 if let Some(r)=c.route{SendMessageW(GetDlgItem(hwnd,ROUTE),CB_SETCURSEL,r as usize,0);}
 s.gain.store(c.gain_db,Ordering::Relaxed);SetWindowTextW(GetDlgItem(hwnd,GAIN),wide(&format!("{} dB extra, total {} dB before limiter",c.gain_db,c.gain_db+3)).as_ptr());
 SendMessageW(GetDlgItem(hwnd,CALL_LEVEL),CB_SETCURSEL,(c.call_db+30) as usize,0);SendMessageW(GetDlgItem(hwnd,PHONE_LEVEL),CB_SETCURSEL,(c.phones_db+30) as usize,0);
 SendMessageW(GetDlgItem(hwnd,DUCK),BM_SETCHECK,(if c.ducking{BST_CHECKED}else{BST_UNCHECKED}) as usize,0);
 if c.music_on{
  match s.outputs.iter().position(|n|clear_mic::settings::same_device(&c.music_render,n)){
   Some(i)=>{SendMessageW(GetDlgItem(hwnd,MUSIC_RENDER),CB_SETCURSEL,i,0);SendMessageW(GetDlgItem(hwnd,MUSIC_ON),BM_SETCHECK,BST_CHECKED as usize,0);
    if let Some(j)=(!c.music_phones.is_empty()).then(||s.outputs.iter().position(|n|clear_mic::settings::same_device(&c.music_phones,n))).flatten(){SendMessageW(GetDlgItem(hwnd,MUSIC_PHONES),CB_SETCURSEL,j+1,0);}}
   None=>notes.push("The music cable used last time is not available, so music stays off.".to_string()),
  }
 }
 SendMessageW(GetDlgItem(hwnd,NOISE),BM_SETCHECK,if c.noise_reduction{BST_CHECKED as usize}else{BST_UNCHECKED as usize},0);
 set_monitor_volume(hwnd,c.monitor_volume);
 SendMessageW(GetDlgItem(hwnd,MONITOR_ON),BM_SETCHECK,if c.monitor_on{BST_CHECKED as usize}else{BST_UNCHECKED as usize},0);
 fill_models(hwnd,c.denoise_model);ATTN.store(c.attn_limit_db.min(clear_mic::denoise::MAX_ATTN_LIMIT_DB),Ordering::Relaxed);show_attn(hwnd);
 if let Some(j)=(!c.monitor_device.is_empty()).then(||s.outputs.iter().position(|n|clear_mic::settings::same_device(&c.monitor_device,n))).flatten(){SendMessageW(GetDlgItem(hwnd,MONITOR_DEV),CB_SETCURSEL,j+1,0);}else if !c.monitor_device.is_empty(){notes.push("The self-monitor device used last time is not connected, so monitoring stays off.".to_string());}
 if !notes.is_empty(){let line=notes.join(" ");boot(&format!("restore: {line}"));*s.status.lock().unwrap()=line;}
 // A saved route that is not installed cannot resume: starting would fail on every attempt.
 let route_ok=match c.route{Some(r)=>Route::from_selection(r as isize).is_some_and(|rt|route_present(rt)),None=>false};
 if !route_ok&&c.route.is_some(){notes.push("The virtual route used last time is not installed, so the session will not start by itself.".to_string());}
 SendMessageW(GetDlgItem(hwnd,INPUT),CB_GETCURSEL,0,0)>=0&&SendMessageW(GetDlgItem(hwnd,ROUTE),CB_GETCURSEL,0,0)>=0&&c.can_resume()&&route_ok
}
/// Once per launch: a settings file that is wrong in any way is repaired in place and the repairs are named.
/// Nothing is used in secret: the status line and the startup trace carry the list.
unsafe fn settings_repair_once(){
 static DONE:AtomicBool=AtomicBool::new(false);
 if DONE.swap(true,Ordering::Relaxed){return}
 let Some(p)=settings_path() else{return};
 let Ok(bytes)=std::fs::read(&p) else{return};
 let text=String::from_utf8_lossy(&bytes);
 let repairs=clear_mic::settings::Settings::repairs(&text);
 if repairs.is_empty(){boot("settings: nothing to repair");return}
 let fixed=clear_mic::settings::Settings::parse(&text);
 settings_save(&fixed);
 let line=format!("Settings repaired and written back: {} item(s). {}",repairs.len(),repairs.join("; "));
 boot(&line);
 if !STATE.is_null(){let old=state().status.lock().unwrap().clone();*state().status.lock().unwrap()=format!("{line}\r\n{old}");}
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
 // Three sessions in a row failed inside a minute: stop starting by itself and say why, instead of
 // eight starts in twenty seconds that the member never asked for and could not see.
 if s.auto_blocked{
  boot("automatic start refused: three sessions in a row failed inside a minute");
  let old=s.status.lock().unwrap().clone();
  *s.status.lock().unwrap()=format!("{old}\r\nلم أعد أبدأ الجلسة تلقائيًا: ثلاث جلسات متتالية فشلت خلال دقيقة. أصلح السبب في السطر السابق ثم اضغط Start. Automatic starting stopped after three failures in a row.");
  return}

 AUTO_START.store(true,Ordering::Relaxed);start(hwnd);AUTO_START.store(false,Ordering::Relaxed);
}
unsafe fn start(hwnd:HWND){let s=state();let auto=AUTO_START.load(Ordering::Relaxed);if s.worker.is_some(){return}
 // A member pressing Start is a decision, so it clears the block and the streak behind it.
 if !auto{s.auto_blocked=false;s.fail_streak=0;s.fail_last=None;}
 boot(if auto{"session start (automatic)"}else{"session start (Start button)"});
 s.log.event(Event::Start);s.log.event(Event::Timing(timing::bits()));
 // Settings are the source of truth, and they are READ here before anything is written: a settings.txt
 // placed while the window was open is honoured at Start instead of being overwritten by the empty controls.
 // The window writes the file on every change, and again once the session is about to start.
 // No file at all is a first run, not a failure: the defaults below are what the app starts with.
 let mut cfg=settings_load().unwrap_or_default();
 // The status line answers the two questions a person asks first: was my file read, and what is running.
 let source_note=match settings_path(){Some(p)=>format!("Settings read from {}. Quality: {}",p.display(),cfg.quality.summary()),None=>format!("No settings folder is available, so the built-in defaults are in use. Quality: {}",cfg.quality.summary())};
 // Start is one press. With nothing remembered, the one installed supported route is chosen and so is the
 // one connected microphone, and the status line says so. Two of either is a real choice: it is asked for,
 // and the route list names VB-CABLE first as the default.
 let mut auto_note=String::new();
 let installed:Vec<Route>=[Route::VbCable,Route::Vac471Lite].into_iter().filter(|r|route_present(*r)).collect();
 if cfg.route.is_none()&&installed.len()==1{cfg.route=Some(installed[0].selection());auto_note.push_str(&format!("Route chosen for you: {} is the only supported virtual route installed.",installed[0].label()));}
 let Some(route)=cfg.route.and_then(|r|Route::from_selection(r as isize))else{
  let what=if installed.is_empty(){"No supported virtual route is installed, so there is nothing to send the voice to.".to_string()}else{format!("Two are installed: {}. Choose one in Settings, Devices tab; the first is the default.",installed.iter().map(|r|r.label()).collect::<Vec<_>>().join("; "))};
  MessageBoxW(hwnd,wide(&format!("{what} This app cannot create Line 1 or CABLE devices, and will not install a driver.")).as_ptr(),wide("Clear Mic - choose route").as_ptr(),MB_OK|MB_ICONINFORMATION);s.log.event(Event::Cancel);
  // The answer is one click away: open the page that holds the route list and put the focus on it.
  set_mode(Mode::Devices);apply_mode(hwnd);SetFocus(GetDlgItem(hwnd,ROUTE));return};
 if cfg.input_name.is_empty()&&s.inputs.len()==1{if let Some(d)=s.inputs.first(){cfg.input_name=d.name.clone();cfg.input_interface=d.identity.interface.clone();auto_note.push_str(&format!(" Microphone chosen for you: \"{}\" is the only one connected.",d.name));}}
 // The saved microphone is found by its interface first, then by name: a re-plug gives it a new number.
 let by_interface=(!cfg.input_interface.is_empty()).then(||s.inputs.iter().position(|d|d.identity.interface==cfg.input_interface)).flatten();
 let by_name=(!cfg.input_name.is_empty()).then(||s.inputs.iter().position(|d|clear_mic::settings::same_device(&cfg.input_name,&d.name))).flatten();
 if let Some(r)=cfg.route{SendMessageW(GetDlgItem(hwnd,ROUTE),CB_SETCURSEL,r as usize,0);}
 if let Some(i)=by_interface.or(by_name){SendMessageW(GetDlgItem(hwnd,INPUT),CB_SETCURSEL,i,0);}
 // The choice is remembered, so the next Start needs no thought and no file.
 if !auto_note.is_empty(){settings_save(&cfg);}
 if cfg.input_name.is_empty()||cfg.route.is_none(){
  s.log.event(Event::Cancel);
  *s.status.lock().unwrap()=format!("No microphone is remembered yet. Choose the physical microphone on the Devices tab, then press Start. Connected microphones: {}.",available_microphones(3));
  MessageBoxW(hwnd,wide("Choose the microphone first. The route is already remembered.").as_ptr(),wide("Clear Mic - settings").as_ptr(),MB_OK|MB_ICONINFORMATION);
  set_mode(Mode::Devices);apply_mode(hwnd);SetFocus(GetDlgItem(hwnd,INPUT));
  return}
 let Some(chosen)=by_interface.or(by_name).and_then(|i|s.inputs.get(i).cloned()) else{
  let name=cfg.input_name.clone();
  s.log.event(Event::Cancel);
  *s.status.lock().unwrap()=format!("The microphone \"{name}\" is not connected right now. Connected now: {}. Plug it in: the session starts by itself when it appears, or press F5 to look again.",available_microphones(3));
  return};
 // A microphone that was re-plugged since the list was built has a new device number; start the one
 // that is really there, matched by its own identity.
 let Some(input)=find_same_device(&chosen) else{
  s.log.event(Event::WorkerError);
  boot(&format!("start refused: microphone \"{}\" is not connected",chosen.name));
  *s.status.lock().unwrap()=format!("The microphone \"{}\" is not connected right now. Connected now: {}. Plug it in: the session starts by itself when it appears, or press F5 to look again.",chosen.name,available_microphones(3));
  s.auto_pending=true;s.auto_next=Instant::now();s.auto_tries=0;arm_retry(hwnd,0);return};
 let mode=clear_mic::session::Mode::Manual;
 let find_output=|saved:&str|(!saved.is_empty()).then(||s.outputs.iter().find(|n|clear_mic::settings::same_device(saved,n)).cloned()).flatten();
 // A model that cannot run is refused here, with the file it needs named, instead of failing after the
 // session has announced it loaded the model.
 if let Err(why)=clear_mic::denoise::runnable(ui_model(hwnd),None){
  let line=format!("Not started: {why}. Choose DeepFilterNet3 on the Voice tab, or put that file next to the app. مش هبدأ: {why}");
  *s.status.lock().unwrap()=line.clone();s.log.event(Event::Cancel);
  MessageBoxW(hwnd,wide(&line).as_ptr(),wide("Clear Mic - noise reduction model").as_ptr(),MB_OK|MB_ICONINFORMATION);
  set_mode(Mode::Voice);apply_mode(hwnd);SetFocus(GetDlgItem(hwnd,MODEL));return}
 let music_cfg=if cfg.music_on{
  let Some(render)=find_output(&cfg.music_render) else{MessageBoxW(hwnd,wide("Choose the music cable first, or turn music off.").as_ptr(),wide("Clear Mic - music").as_ptr(),MB_OK|MB_ICONINFORMATION);s.log.event(Event::Cancel);return};
  let headphones=find_output(&cfg.music_phones);
  Some(music_run::Config{route,music_render:render,headphones,call_db:cfg.call_db,phones_db:cfg.phones_db,ducking:cfg.ducking})
 }else{
  // Say it in the log too: a session with no music line at all used to be unexplainable, and this is the
  // only exit before the music path that leaves no other trace.
  boot("music: off at Start (the Music checkbox is not checked)");
  None};
 let music_warning=match &music_cfg{Some(c)=>format!("\r\n\r\nMusic is ON: music from \"{}\" is mixed into the processed voice sent to {}. Headphone monitor: {}. Call music level {} dB; headphone level {} dB. Music is never recorded or saved.",c.music_render,route.label(),c.headphones.as_deref().unwrap_or("off"),c.call_db,c.phones_db),None=>String::new()};
 let monitor_device=if cfg.monitor_on{let Some(dev)=find_output(&cfg.monitor_device) else{MessageBoxW(hwnd,wide("Choose the self-monitor headphones device, or turn the self-monitor off. No audio was opened.").as_ptr(),wide("Clear Mic - self-monitor").as_ptr(),MB_OK|MB_ICONINFORMATION);s.log.event(Event::Cancel);return};Some(dev)}else{None};
 if let Some(dev)=&monitor_device{if s.monitor.enable(dev,route.label(),48000,MONITOR_BUFFER_MS).is_err(){MessageBoxW(hwnd,wide("The self-monitor device cannot be the call route. Choose your headphones, or turn the self-monitor off. No audio was opened.").as_ptr(),wide("Clear Mic - self-monitor").as_ptr(),MB_OK|MB_ICONINFORMATION);s.log.event(Event::Cancel);return}}
 let bypass_warning=if s.bypass.load(Ordering::Relaxed){"\r\n\r\nBypass is ON: your voice goes to the selected route unfiltered, with no noise reduction and no pitch, and the app's level matching and limiter still apply. It is not a quality setting, and you can switch it off again while the session runs."}else{""};let monitor_warning=match &monitor_device{Some(d)=>format!("\r\n\r\nSelf-monitor is ON: you will hear your processed voice on \"{d}\". Use headphones. Sound from speakers can be picked up by the microphone again and sent twice."),None=>String::new()};
 let warning=format!("Session mode: {}\r\nExtra gain: +{} dB above original +3 dB; peak ceiling remains 0.89. More gain also raises residual noise and limiting.\r\nPhysical input: {} [device {}]\r\nSelected route: {}\r\nSelect {} as MICROPHONE only inside Telegram if you want Telegram to receive the processed audio. Do not change Telegram speaker/output to the cable.\r\n\r\nOnly the selected vendor virtual playback endpoint is opened; never physical speakers. The microphone captures whenever Start is active, even if Telegram has not selected this route. Stop releases capture. Timed modes request ordinary Stop at their selected duration and keep this window open. Manual mode has no timed session cutoff. All modes keep 5-second Stop-stall and overload/queue/clock protections. Long/live operation is not certified. This does not guarantee recovery from an OS/driver failure.\r\n\r\nNo driver or default/NVDA setting is installed or changed by this app. Fresh driver installation is a separate action with a documented Windows default-change risk and is NOT performed here. VAC Lite is for private home/non-income use only. Short timed processing and clean Stop were verified on this laptop; new controls, manual/long sessions, Telegram and NVDA interaction still need acceptance.\r\n\r\nTiming diagnostics: stage durations and 1 Hz logical-processor/process CPU counters are saved locally in bounded files; no audio or extra device identity is saved by timing reports. Export diagnostics includes available timing files. No automatic upload.{music_warning}{monitor_warning}{bypass_warning}

Start?",mode.label(),s.gain.load(Ordering::Relaxed),input.name,input.id,route.label(),route.recording_label());
 if !auto&&MessageBoxW(hwnd,wide(&warning).as_ptr(),wide("Clear Mic - confirm physical input").as_ptr(),MB_OKCANCEL|MB_ICONWARNING|MB_DEFBUTTON2)!=IDOK{s.log.event(Event::Cancel);return}
 settings_save(&settings_from_ui(hwnd));
 let gain=s.gain.clone();
 let log=s.log.clone();
 s.session=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d|d.as_millis().min(u64::MAX as u128) as u64).unwrap_or(0);let session=s.session;
 s.stop.store(false,Ordering::Release);MEMBER_STOP.store(false,Ordering::Release);s.started_at=Instant::now();let start_cfg=settings_load().unwrap_or_default();let (denoise_model,model_fallback)=clear_mic::denoise::resolve(start_cfg.denoise_model,None);let attn_limit_db=start_cfg.attn_limit_db.min(clear_mic::denoise::MAX_ATTN_LIMIT_DB);if let Some(m)=&model_fallback{announce::speak(m);}*s.status.lock().unwrap()=format!("{}. Loading the noise reduction filter. No microphone stream open yet. Audio worker requests standard Windows MMCSS Audio scheduling only for its lifetime, with no process priority/default change. Registration failures are explicit in report. Audio-free stage timings plus 1 Hz per-logical-core/process CPU counters active. Fixed-size performance-latest.json and cpu-latest.json replace prior reports; no samples/device IDs/names saved. Export diagnostics bundles the original log with available schema-1 timing files.",jsonlog::identity());s.status.lock().unwrap().push_str(&format!("\r\n{source_note}"));if !auto_note.is_empty(){s.status.lock().unwrap().push_str(&format!("\r\n{auto_note}"));}let stop=s.stop.clone();let status=s.status.clone();let music_shared=music_cfg.as_ref().map(music_run::Shared::new);s.music_shared=music_shared.clone();let music_for_worker=music_cfg.zip(music_shared);let noise_reduction=SendMessageW(GetDlgItem(hwnd,NOISE),BM_GETCHECK,0,0)==BST_CHECKED as isize;let pitch_live=s.pitch_live.clone();let bypass_for_worker=s.bypass.clone();let monitor_for_worker=monitor_device.clone().map(|d|(d,s.monitor.clone()));let quality_for_worker=quality_live();
 let worker_ended=Arc::new(AtomicBool::new(false));
 let watchdog=launch_watchdog(stop.clone(),worker_ended.clone(),log.clone(),mode);
 if watchdog.is_err(){s.stop.store(true,Ordering::Release);*s.status.lock().unwrap()="Stopped: trial watchdog unavailable. No audio opened.".into();return;}
 let ended_on_spawn_failure=worker_ended.clone();let spawned=thread::Builder::new().name("clear-mic-audio".into()).spawn(move||{let outcome=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||audio(&input,route,&stop,&status,&log,session,mode,gain,music_for_worker,noise_reduction,denoise_model,attn_limit_db,pitch_live,bypass_for_worker,monitor_for_worker,quality_for_worker)));stop.store(true,Ordering::Release);let failed=!matches!(&outcome,Ok(Ok(())));if failed{log.event(Event::WorkerError);
   // A worker failure must leave a trace with a number in it: the Windows audio code the message carries
   // goes into the raw trace next to the event, so a failed session is readable without the JSON log.
   let code=match &outcome{Ok(Err(e))=>e.split("Windows audio code ").nth(1).and_then(|t|t.chars().take_while(|c|c.is_ascii_digit()).collect::<String>().parse::<u32>().ok()),_=>None};
   if let Some(c)=code{log.event(Event::WindowsError(c));}}if outcome.is_err(){log.event(Event::Panic);}worker_ended.store(true,Ordering::Release);log.event(Event::WorkerEnded);log.event(Event::Exit(if failed{1}else{0}));
 let err_text=match &outcome{Ok(Err(e))=>e.clone(),_=>"internal error".to_string()};
 // The status line is what a screen reader says out loud: it names the failing call and the Windows
 // code, never only "stopped on an error", and the marker the engine uses internally is stripped.
 let shown=clear_mic::policy::device_fault_reason(&err_text).to_string();
 let line=match outcome{Ok(Ok(()))=>format!("Audio worker ended. Windows capture/render close calls completed without reported error. No system defaults were set by this app. {}",status.lock().unwrap().clone()),Ok(Err(_))=>format!("Stopped: {shown}. The raw microphone was not substituted."),Err(_)=>"Stopped safely after an internal error. The raw microphone was not substituted.".into()};*status.lock().unwrap()=line;if failed{boot(&format!("session ended with an error: {shown}"))}failed});match spawned{Ok(worker)=>{s.worker=Some(worker);s.life.start();set_running(hwnd,true);SetFocus(GetDlgItem(hwnd,STOP));announce::cue(announce::Cue::Start,announce::cue_device(hwnd));},Err(_)=>{clear_mic::shutdown::launch_failed(&s.stop,&ended_on_spawn_failure);s.log.event(Event::WorkerError);*s.status.lock().unwrap()="Stopped: Windows audio worker thread could not be created. No audio device opened; session watchdog retired. No raw-microphone fallback.".into();set_running(hwnd,false);}}
}
// Explicitly leave read-onlyEDITs on Tab before IsDialogMessage can consume the key.
unsafe fn keyboard(hwnd:HWND,m:&MSG)->bool{if m.message==WM_KEYDOWN&&GetKeyState(VK_CONTROL as i32)<0&&(m.wParam==VK_UP as usize||m.wParam==VK_DOWN as usize){adjust_call_level(hwnd,if m.wParam==VK_UP as usize{1}else{-1});return true}
 // A push button is activated when Enter or Space is released. The release that follows a Start must not
 // reach the button that now has focus, or one key press starts and stops the session.
 if m.message==WM_KEYUP&&(m.wParam==VK_RETURN as usize||m.wParam==VK_SPACE as usize){return true}
 if m.message!=WM_KEYDOWN||(m.hwnd!=hwnd&&IsChild(hwnd,m.hwnd)==0)||GetKeyState(VK_CONTROL as i32)<0||GetKeyState(VK_MENU as i32)<0{return false}
 // F5: look for devices again without closing anything. A microphone that was re-plugged is listed
 // again, with the device number Windows gave it this time.
 // Escape closes the settings view. On a tab button, Left and Right walk the three tabs.
 if m.wParam==VK_ESCAPE as usize&&mode()!=Mode::Main{if shift_page::is_open()||quality_page::is_open(){return false}set_mode(Mode::Main);apply_mode(hwnd);SetFocus(GetDlgItem(hwnd,SETTINGS));announce::speak("Settings closed.");return true}
 if (m.wParam==VK_LEFT as usize||m.wParam==VK_RIGHT as usize)&&mode()!=Mode::Main{
  let f=GetDlgCtrlID(GetFocus());
  if [TAB_DEVICES,TAB_MUSIC,TAB_VOICE].contains(&f){
   let next=match (f,m.wParam==VK_RIGHT as usize){(TAB_DEVICES,true)=>(TAB_MUSIC,Mode::Music),(TAB_DEVICES,false)=>(TAB_VOICE,Mode::Voice),(TAB_MUSIC,true)=>(TAB_VOICE,Mode::Voice),(TAB_MUSIC,false)=>(TAB_DEVICES,Mode::Devices),(_,true)=>(TAB_DEVICES,Mode::Devices),(_,false)=>(TAB_MUSIC,Mode::Music)};
   set_mode(next.1);apply_mode(hwnd);SetFocus(GetDlgItem(hwnd,next.0));announce::speak(match next.1{Mode::Devices=>"Devices tab.",Mode::Music=>"Music tab.",_=>"Voice and quality tab."});return true}
 }
 if m.wParam==VK_F5 as usize{if state().worker.is_none(){refresh(hwnd);boot("F5: device list refreshed");announce::speak("Device list refreshed.");}return true}if settings_page::is_open(){if settings_page::keyboard(hwnd,m){return true}}if shift_page::is_open(){return shift_page::keyboard(hwnd,m)}if quality_page::is_open(){return quality_page::keyboard(hwnd,m)}let focus=GetFocus();if focus.is_null(){return false}if m.wParam==VK_TAB as usize{let order=tab_order(mode());let enabled:Vec<bool>=order.iter().map(|&id|{let h=GetDlgItem(hwnd,id);!h.is_null()&&IsWindowEnabled(h)!=0&&IsWindowVisible(h)!=0}).collect();if let Some(id)=clear_mic::navigation::next_id(&order,&enabled,Some(GetDlgCtrlID(focus)),GetKeyState(VK_SHIFT as i32)<0){SendMessageW(GetDlgItem(hwnd,INPUT),CB_SHOWDROPDOWN,0,0);SetFocus(GetDlgItem(hwnd,id));SendMessageW(hwnd,WM_UPDATEUISTATE,(1usize<<16)|2,0);}return true}if m.wParam==VK_RETURN as usize{if m.lParam&(1isize<<30)!=0{return true}let mut class=[0u16;32];GetClassNameW(focus,class.as_mut_ptr(),32);if text(&class)=="Button"&&IsWindowEnabled(focus)!=0{SendMessageW(focus,BM_CLICK,0,0);}else if text(&class)=="ComboBox"{SendMessageW(focus,CB_SHOWDROPDOWN,0,0);}return true}false}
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
 child(hwnd,"STATIC","&Microphone input:",LBL_MIC,16,16,580,22,0);child(hwnd,"COMBOBOX","",INPUT,16,42,580,220,WS_TABSTOP|CBS_DROPDOWNLIST as u32|WS_VSCROLL);
 child(hwnd,"STATIC","Already-installed virtual &route (no automatic/default choice):",LBL_ROUTE,16,78,580,22,0);child(hwnd,"COMBOBOX","",ROUTE,16,104,580,180,WS_TABSTOP|CBS_DROPDOWNLIST as u32|WS_VSCROLL);
 child(hwnd,"STATIC","Gain &boost (extra; original is 0 dB):",LBL_GAIN,16,206,360,22,0);child(hwnd,"EDIT","0 dB extra, original +3 dB",GAIN,16,230,238,24,WS_TABSTOP|WS_BORDER|ES_READONLY as u32);child(hwnd,"BUTTON","&Increase",UP,262,230,104,28,WS_TABSTOP);child(hwnd,"BUTTON","&Lower",DOWN,374,230,100,28,WS_TABSTOP);child(hwnd,"BUTTON","&Zero (original)",RESET,482,230,116,28,WS_TABSTOP);
 child(hwnd,"STATIC","Extra gain: 0 to +9 dB. Peaks stay limited; raising gain can raise residual noise.",LBL_GAINNOTE,16,268,580,22,0);
 child(hwnd,"BUTTON","&Settings: microphone, route, music, voice, audio quality (three tabs) الإعدادات",SETTINGS,240,302,336,32,WS_TABSTOP);
 child(hwnd,"BUTTON","&1 Devices: microphone, route, gain, logs الأجهزة",TAB_DEVICES,16,302,180,30,WS_TABSTOP|WS_GROUP as u32|BS_AUTORADIOBUTTON as u32);
 child(hwnd,"BUTTON","&2 Music الموسيقى",TAB_MUSIC,200,302,150,30,WS_TABSTOP|BS_AUTORADIOBUTTON as u32);
 child(hwnd,"BUTTON","&3 Voice and quality الصوت والجودة",TAB_VOICE,354,302,222,30,WS_TABSTOP|BS_AUTORADIOBUTTON as u32);
 child(hwnd,"BUTTON","&Close settings الإغلاق",CLOSE_SETTINGS,376,340,200,30,WS_TABSTOP);
 child(hwnd,"BUTTON","&Start",START,16,302,100,32,WS_TABSTOP|BS_DEFPUSHBUTTON as u32);child(hwnd,"BUTTON","S&top",STOP,128,302,100,32,WS_TABSTOP);child(hwnd,"BUTTON","Refresh de&vices",REFRESH,16,340,160,32,WS_TABSTOP);child(hwnd,"BUTTON","&Delete logs",DELETELOG,196,340,160,32,WS_TABSTOP);
 child(hwnd,"BUTTON","&Export diagnostics",EXPORT,16,550,200,30,WS_TABSTOP);
 child(hwnd,"BUTTON","Start with &Windows (minimized to the system tray)",AUTOSTART,228,552,386,26,WS_TABSTOP|BS_AUTOCHECKBOX as u32);SendMessageW(GetDlgItem(hwnd,AUTOSTART),BM_SETCHECK,(if autostart_enabled(){BST_CHECKED}else{BST_UNCHECKED}) as usize,0);
 child(hwnd,"BUTTON","Check for &updates",UPDATE_CHECK,16,876,170,32,WS_TABSTOP);child(hwnd,"BUTTON","Insta&ll update",UPDATE_INSTALL,196,876,130,32,WS_TABSTOP);child(hwnd,"BUTTON","Not now",UPDATE_LATER,336,876,90,32,WS_TABSTOP);child(hwnd,"BUTTON","Restore previous version",UPDATE_RESTORE,436,876,160,32,WS_TABSTOP);
 fill_levels(hwnd);
 child(hwnd,"STATIC","Noise reduction + 3 dB + peak limiter. No automatic quality fallback.\r\nPreinstalled supported route required. No installer/default/NVDA setter. Logs exclude audio.",LBL_INFO,16,350,580,44,0);
 child(hwnd,"STATIC","Stat&us (read-only):",0,16,404,580,20,0);child(hwnd,"EDIT","Stopped",STATUS,16,428,580,110,WS_TABSTOP|WS_BORDER|ES_MULTILINE as u32|ES_READONLY as u32|ES_AUTOVSCROLL as u32|WS_VSCROLL);
 refresh(hwnd);set_running(hwnd,false);
 if let Some(n)=updater::startup_notice(){let s=state();let t=format!("{n} {}",s.status.lock().unwrap());*s.status.lock().unwrap()=t;}
 if !announce::speech_ready(){let s=state();*s.status.lock().unwrap()=format!("{} Speech helper not found: place nvdaControllerClient64.dll (NVDA project, LGPL-2.1) next to this exe for spoken status. The Status box shows everything regardless.",s.status.lock().unwrap());}
 apply_mode(hwnd);
 SetTimer(hwnd,1,500,None);0},
 WM_COMMAND=>{match (w&0xffff) as i32{UP|DOWN|RESET=>{let s=state();let old=s.gain.load(Ordering::Relaxed);let value=match (w&0xffff) as i32{UP=>(old+1).min(clear_mic::gain::MAX_EXTRA_DB),DOWN=>old.saturating_sub(1),_=>0};s.gain.store(value,Ordering::Relaxed);let line=format!("{value} dB extra, total {} dB before limiter",value+3);SetWindowTextW(GetDlgItem(hwnd,GAIN),wide(&line).as_ptr());announce::speak(&line);},AUTOSTART=>autostart_toggle(hwnd),BYPASS=>{let s=state();let on=SendMessageW(GetDlgItem(hwnd,BYPASS),BM_GETCHECK,0,0)==BST_CHECKED as isize;s.bypass.store(on,Ordering::Relaxed);let old=s.status.lock().unwrap().clone();let line=if on{if s.worker.is_some(){"Bypass is ON, now, mid-session: your voice goes to the selected route unfiltered, with the app's level matching and limiter still in the path. Noise reduction and the pitch changer are skipped until you uncheck it. The microphone stays open."}else{"Bypass is ON: from the next Start your voice goes to the selected route unfiltered, with no noise reduction and no pitch, and the app's level matching and limiter still apply."}}else if s.worker.is_some(){"Bypass is off, now, mid-session: the filter is running again."}else{"Bypass is off: the filter runs from the next Start."};announce::speak(line);*s.status.lock().unwrap()=format!("{line}\r\n{old}");},MONITOR_ON=>{let on=SendMessageW(GetDlgItem(hwnd,MONITOR_ON),BM_GETCHECK,0,0)==BST_CHECKED as isize;let s=state();if s.worker.is_some(){if on{if s.monitor.arm().is_err(){SendMessageW(GetDlgItem(hwnd,MONITOR_ON),BM_SETCHECK,BST_UNCHECKED as usize,0);announce::speak("Self-monitor did not start. Choose the headphones device and press Start again.");}else{announce::speak("Self-monitor on. You hear your processed voice in your headphones. Use headphones only.");}}else{s.monitor.disable();announce::speak("Self-monitor off. The microphone keeps running.");}}else{announce::speak(if on{"Self-monitor will start with the session. Choose the headphones device. Use headphones only."}else{"Self-monitor off."});}settings_save(&settings_from_ui(hwnd));},
MONITOR_DEV if ((w>>16)&0xffff)==1=>{let s=state();settings_save(&settings_from_ui(hwnd));announce::speak(if s.worker.is_some(){"Self-monitor device saved. It applies at the next Start."}else{"Self-monitor device saved."});},
MON_VOL_UP|MON_VOL_DOWN=>{let s=state();let now=(s.monitor.gain()*100.0).round() as i32;let up=(w&0xffff) as i32==MON_VOL_UP;let next=(now+if up{10}else{-10}).clamp(0,100) as u32;set_monitor_volume(hwnd,next);settings_save(&settings_from_ui(hwnd));announce::speak(&format!("Self-monitor volume {next} percent"));},
ATT_DOWN|ATT_UP=>{let v=ui_attn();let v=if (w&0xffff) as i32==ATT_UP{(v+1).min(clear_mic::denoise::MAX_ATTN_LIMIT_DB)}else{v.saturating_sub(1)};ATTN.store(v,Ordering::Relaxed);show_attn(hwnd);settings_save(&settings_from_ui(hwnd));announce::speak(&format!("Largest cut from the voice: {}",if v==0{"no limit".to_string()}else{format!("{v} dB")}));},MODEL=>{settings_save(&settings_from_ui(hwnd));let m=ui_model(hwnd);announce::speak(&format!("Noise reduction model: {}. It is applied at the next Start.",m.label()));},NOISE=>{let on=SendMessageW(GetDlgItem(hwnd,NOISE),BM_GETCHECK,0,0)==BST_CHECKED as isize;settings_save(&settings_from_ui(hwnd));announce::speak(if on{"Noise reduction on."}else{"Noise reduction off. Your voice is sent without the filter."});},SETTINGS=>settings_page::open(hwnd),
TAB_DEVICES=>{set_mode(Mode::Devices);apply_mode(hwnd);announce::speak("Devices tab. Microphone, route, gain, logs.");},
TAB_MUSIC=>{set_mode(Mode::Music);apply_mode(hwnd);announce::speak("Music tab.");},
TAB_VOICE=>{set_mode(Mode::Voice);apply_mode(hwnd);announce::speak("Voice and quality tab.");},
CLOSE_SETTINGS=>{set_mode(Mode::Main);apply_mode(hwnd);SetFocus(GetDlgItem(hwnd,SETTINGS));announce::speak("Settings closed.");},
SHIFT=>shift_page::open(hwnd),QUALITY=>quality_page::open(hwnd),UPDATE_CHECK=>updater::check(hwnd),UPDATE_INSTALL=>updater::install_update(hwnd),UPDATE_LATER=>updater::dismiss(hwnd),UPDATE_RESTORE=>updater::restore_previous(hwnd),START=>start(hwnd),STOP=>{let s=state();
  // The key that started the session can activate the button that then has focus: Space and Enter
  // activate a push button when the key is released, and focus moves to Stop at Start. That made one
  // key press start and stop the session before the first frame, so a stop this soon is that key, not
  // the member. It is ignored and said so; a real second press stops normally.
  if s.worker.is_some()&&s.started_at.elapsed()<Duration::from_millis(800){
   let ms=s.started_at.elapsed().as_millis();
   boot(&format!("stop ignored: {ms} ms after Start (the key that started the session)"));
   *s.status.lock().unwrap()=format!("Ignored a Stop that arrived {ms} ms after Start: that is the same key press that started the session. Press Stop again to stop.");
  }else{MEMBER_STOP.store(true,Ordering::Release);s.log.event(Event::Stop);s.life.request_stop();s.stop.store(true,Ordering::Release);*s.status.lock().unwrap()="Stopping and releasing devices...".into();announce::cue(announce::Cue::Stop,announce::cue_device(hwnd));}},REFRESH=>refresh(hwnd),EXPORT=>{let s=state();match s.log.export(){Ok(path)=>{let bundle=std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from).map(|p|p.join("ClearMic")).ok_or_else(||std::io::Error::other("Local timing directory unavailable")).and_then(|root|clear_mic::diagnostic_bundle::create_current_with_sessions(&path,&root,s.session,&root.join("sessions")));*s.status.lock().unwrap()=match bundle{Ok(p)=>format!("Audio-free diagnostic ZIP saved locally: {}. Contains unchanged original log, SUMMARY.md with the newest structured session, and available bounded schema-1 stage/CPU reports. Nothing uploaded.",p.display()),Err(_)=>format!("Original audio-free log saved: {}. Supplemental timing ZIP unavailable; no complete timing export claimed. Nothing uploaded.",path.display())};},Err(e)=>*s.status.lock().unwrap()=format!("Diagnostic export failed: {e}")}},DELETELOG=>{let s=state();if s.worker.is_none(){let yes=MessageBoxW(hwnd,wide("Delete the diagnostic logs? They are the only record of past sessions and are deleted only here, on your request.").as_ptr(),wide("Clear Mic - delete logs").as_ptr(),MB_YESNO|MB_ICONQUESTION)==IDYES;if yes{s.log.delete();jsonlog::delete_sessions();boot("delete logs: diagnostics and session store cleared (errors kept)");*s.status.lock().unwrap()="Logs deleted: diagnostics and the session store. The error copies in errors/ are kept. New events start a new file.".into();}else{*s.status.lock().unwrap()="Log deletion cancelled. Nothing was deleted.".into();}}},DUCK=>{let s=state();let on=SendMessageW(GetDlgItem(hwnd,DUCK),BM_GETCHECK,0,0)==BST_CHECKED as isize;if let Some(sh)=&s.music_shared{sh.set_ducking(on)}settings_save(&settings_from_ui(hwnd));},CALL_LEVEL|PHONE_LEVEL if ((w>>16)&0xffff)==1=>{let s=state();let id=(w&0xffff) as i32;let db=level_db(GetDlgItem(hwnd,id));if let Some(sh)=&s.music_shared{if id==CALL_LEVEL{sh.set_call_db(db)}else{sh.set_phones_db(db)}}settings_save(&settings_from_ui(hwnd));if db>12{announce::speak("High level, music will be heavily compressed")}},_=>{}}0},
 WM_TIMER=>{let s=state();let finished=s.worker.as_ref().is_some_and(|h|h.is_finished());if finished{if let Some(h)=s.worker.take(){let failed=h.join().unwrap_or(true);s.life.worker_finished(failed);let _=clear_mic::voice_path::reap_abandoned();let previous=GetFocus();set_running(hwnd,false);if previous==GetDlgItem(hwnd,STOP)||previous.is_null(){SetFocus(GetDlgItem(hwnd,START));}if failed{announce::cue(announce::Cue::Error,announce::cue_device(hwnd));}
  // A device that went away and did not come back leaves a stale list: rebuild it and put the same
  // microphone back in the box, so Start works as soon as it is plugged in again.
  if failed{
   let since=s.fail_last.map(|t|t.elapsed().as_millis() as u64);
   s.fail_streak=clear_mic::policy::next_failure_streak(s.fail_streak,since);
   s.fail_last=Some(Instant::now());
   if clear_mic::policy::auto_start_stopped(s.fail_streak)&&!s.auto_blocked{
    s.auto_blocked=true;s.auto_pending=false;KillTimer(hwnd,TIMER_RETRY);
    s.log.event(Event::AutoStop(s.fail_streak));
    boot(&format!("automatic start stopped: {} sessions in a row failed inside a minute",s.fail_streak));
    let old=s.status.lock().unwrap().clone();
    *s.status.lock().unwrap()=format!("{old}\r\nتوقفت المحاولات التلقائية: ثلاث جلسات متتالية فشلت خلال دقيقة. أصلح السبب ثم اضغط Start. Automatic starting stopped after three failures in a row.");
   }
  }
  if DEVICE_FAULT_END.swap(false,Ordering::Acquire){refresh(hwnd);restore_last(hwnd);
   // The session ended because a device went away: wait for it and start again without the member
   // having to press anything. The delay grows with each failure in a row and the app stops trying
   // after three, so a device that keeps failing cannot turn into an endless restart loop.
   if s.auto_blocked{s.auto_pending=false;KillTimer(hwnd,TIMER_RETRY);}else{
   s.auto_tries=s.auto_tries.saturating_add(1);
   match clear_mic::policy::auto_retry_delay_ms(s.auto_tries.min(u32::MAX as u64) as u32){
    Some(ms)=>{s.auto_pending=true;s.auto_next=Instant::now();arm_retry(hwnd,s.auto_tries);boot(&format!("auto-start retry {} in {} ms",s.auto_tries,ms));}
    None=>{s.auto_pending=false;KillTimer(hwnd,TIMER_RETRY);boot("auto-start stopped: three sessions in a row failed before any audio");
     let old=s.status.lock().unwrap().clone();
     *s.status.lock().unwrap()=format!("{old}\r\nNot starting again by itself: three sessions in a row failed before any audio was captured. Fix the device or the route above, then press Start.");}
   }}}}}
 // Automatic start retry: armed as a one-shot timer with a growing delay by WM_DEVICECHANGE, the
 // retry itself and the tray restore. Nothing here polls the device list.
 if w as usize==TIMER_RETRY{KillTimer(hwnd,TIMER_RETRY);}
 if s.worker.is_none()&&s.auto_pending&&w as usize==TIMER_RETRY{
  if restarts_recent()>=clear_mic::restart::MAX_IN_WINDOW{
   s.auto_pending=false;
   boot("auto-start stopped: the process already used its restarts in five minutes");
   *s.status.lock().unwrap()=format!("Not starting again by itself: the audio engine restarted {} times in five minutes. Check the microphone and the cable, then press Start. {}",restarts_recent(),clear_mic::restart::REFUSED_TEXT);
   return 0;
  }
  s.auto_tries+=1;s.auto_next=Instant::now()+Duration::from_secs(30);
  refresh(hwnd);
  if restore_last(hwnd){s.auto_pending=false;boot(&format!("auto-start: devices found after {} tries",s.auto_tries));s.auto_tries=0;start_auto(hwnd);}
  else{
   if s.auto_logged.elapsed()>=Duration::from_secs(60){s.auto_logged=Instant::now();boot(&format!("auto-start waiting: saved microphone not present (try {})",s.auto_tries));}
   let name=settings_load().map(|c|c.input_name).unwrap_or_default();
   let line=format!("Waiting for the microphone \"{name}\". The session starts by itself when it is connected. Press F5 to look again now.");
   if *s.status.lock().unwrap()!=line{*s.status.lock().unwrap()=line;}
   arm_retry(hwnd,s.auto_tries);
  }
 }
 let (dropped,failed)=s.log.counts();let message=format!("{}\r\nDiagnostic records dropped {dropped}; log I/O errors {failed}.",s.status.lock().unwrap());if message!=s.last{let spoken=s.status.lock().unwrap().clone();SetWindowTextW(GetDlgItem(hwnd,STATUS),wide(&message).as_ptr());s.last=message;announce::speak(&spoken);}
  tray_state(hwnd,s.worker.is_some());0},

 WM_DEVICECHANGE=>{DEVICE_CHANGED.store(true,Ordering::Release);
  // One look per event: nothing here runs on a timer.
  if !STATE.is_null(){let s=state();if s.worker.is_none()&&s.auto_pending{arm_retry(hwnd,0);}}
  0},
 updater::WM_UPDATE_STATE=>{update_buttons(hwnd,state().worker.is_some());0},
 WM_SIZE=>{if w as u32==SIZE_MINIMIZED{tray_hide_window(hwnd);}0},
 WM_TRAY_SHOW=>{tray_restore(hwnd);0},
 WM_TRAY=>{match (l as u32)&0xffff{WM_LBUTTONUP|WM_LBUTTONDBLCLK=>tray_restore(hwnd),WM_RBUTTONUP|WM_CONTEXTMENU=>tray_menu(hwnd),_=>{}}0},
 WM_QUERYENDSESSION=>{
  // Windows is ending the session: stop the audio and let the log write its end line before the
  // process is killed. Closing is the same path as the window's Close button.
  CLOSING.store(true,Ordering::Release);
  if !STATE.is_null(){let s=state();MEMBER_STOP.store(true,Ordering::Release);s.log.event(Event::Exit(2));s.life.request_stop();s.stop.store(true,Ordering::Release);}
  1},
 WM_ENDSESSION=>{if w!=0&&!STATE.is_null(){MEMBER_STOP.store(true,Ordering::Release);let s=state();s.stop.store(true,Ordering::Release);}0},
 WM_CLOSE=>{let s=state();MEMBER_STOP.store(true,Ordering::Release);CLOSING.store(true,Ordering::Release);s.log.event(Event::Exit(2));s.log.event(Event::AppClose);s.life.request_stop();s.stop.store(true,Ordering::Release);
  if let Some(h)=s.worker.take(){*s.status.lock().unwrap()="Stopping...".into();
   let deadline=Instant::now()+Duration::from_secs(3);
   while !h.is_finished()&&Instant::now()<deadline{thread::sleep(Duration::from_millis(50));}
   if h.is_finished(){let failed=h.join().unwrap_or(true);s.life.worker_finished(failed);let _=clear_mic::voice_path::reap_abandoned();}
   else{
    // The worker is stuck in a driver call. Leaving the process alive would keep the microphone busy
    // for the whole machine, so the process ends here and Windows releases every handle.
    boot("close: the audio worker did not stop in three seconds; ending the process so Windows releases the devices");
    s.log.event(Event::Exit(3));
    if TRAY_SHOWN.load(Ordering::Relaxed){tray_remove(hwnd);}
    windows_sys::Win32::System::Threading::TerminateProcess(windows_sys::Win32::System::Threading::GetCurrentProcess(),125);
    std::process::abort();
   }}
  DestroyWindow(hwnd);0},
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
 boot("main: starting diagnostics writer");
 let log=match Log::new(std::path::PathBuf::from(local).join("ClearMic").join("diagnostics")){Ok(l)=>l,Err(e)=>{
  boot(&format!("diagnostics writer failed: {}",e.raw_os_error().map(|c|c.to_string()).unwrap_or_default()));let code=e.raw_os_error().map(|c|format!(" Windows error {c}.")).unwrap_or_default();MessageBoxW(null_mut(),wide(&format!("Cannot start diagnostics.{code} Audio still runs; the Status box shows everything.")).as_ptr(),wide("Clear Mic").as_ptr(),MB_OK|MB_ICONERROR);Log::failed_stub(&e)}};log.event(Event::AppOpen);
 let state=Box::new(State{pitch_live:Arc::new(std::sync::atomic::AtomicI32::new(0)),bypass:Arc::new(AtomicBool::new(false)),monitor:Arc::new(clear_mic::self_monitor::SelfMonitor::default()),monitor_note:None,life:clear_mic::lifecycle::Lifecycle::default(),gain:Arc::new(AtomicU32::new(0)),session:0,inputs:Vec::new(),outputs:Vec::new(),log,stop:Arc::new(AtomicBool::new(false)),status:Arc::new(Mutex::new(String::new())),worker:None,last:String::new(),music_shared:None,quality:Some(Arc::new(clear_mic::quality::Live::new(&clear_mic::quality::Quality::default()))),auto_pending:false,auto_next:Instant::now(),auto_logged:Instant::now(),auto_tries:0,started_at:Instant::now(),fail_streak:0,fail_last:None,auto_blocked:false});STATE=Box::into_raw(state);UI_THREAD.store(windows_sys::Win32::System::Threading::GetCurrentThreadId(),Ordering::Relaxed);
 let inst=GetModuleHandleW(null());let class=wide("ClearMicNativeWindow");let wc=WNDCLASSW{lpfnWndProc:Some(proc),hInstance:inst,lpszClassName:class.as_ptr(),hCursor:LoadCursorW(null_mut(),IDC_ARROW),hbrBackground:(COLOR_WINDOW+1) as HBRUSH,..zeroed()};RegisterClassW(&wc);
 let hwnd=CreateWindowExW(WS_EX_CONTROLPARENT,class.as_ptr(),wide("Clear Mic - SELECTABLE SESSION beta, NOT CERTIFIED").as_ptr(),WS_OVERLAPPED|WS_CAPTION|WS_SYSMENU|WS_MINIMIZEBOX, CW_USEDEFAULT,CW_USEDEFAULT,630,1345,null_mut(),null_mut(),inst,null());
 if hwnd.is_null(){drop(Box::from_raw(STATE));return}TASKBAR_CREATED.store(RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()),Ordering::Relaxed);settings_repair_once();let resume=restore_last(hwnd);first_run_defaults(hwnd);let tray=std::env::args_os().any(|a|a=="--tray");
 if tray{TRAY_HIDDEN_START.store(true,Ordering::Relaxed);tray_add(hwnd,false);}else{ShowWindow(hwnd,SW_SHOW);SetFocus(GetDlgItem(hwnd,INPUT));}
 // Saved choices start the session by themselves, tray or window: the member should not have to pick
 // the microphone and the music cable again on every launch. A saved device that is not there yet is
 // waited for, and the session starts the moment it appears.
 let saved=settings_load();
 boot(&format!("startup: resume={resume} saved={} mic=\"{}\" route={:?} music_on={}",saved.is_some(),saved.as_ref().map(|c|c.input_name.clone()).unwrap_or_default(),saved.as_ref().and_then(|c|c.route),saved.as_ref().is_some_and(|c|c.music_on)));
 if resume{start_auto(hwnd)}
 else if saved.as_ref().is_some_and(|c|c.can_resume()){
  let name=saved.as_ref().map(|c|c.input_name.clone()).unwrap_or_default();
  // `state` here is the Box that was moved into STATE, so the pointer is used directly.
  let st=&mut *STATE;
  st.auto_pending=true;st.auto_next=Instant::now();st.auto_tries=0;st.started_at=Instant::now();arm_retry(hwnd,0);
  *st.status.lock().unwrap()=format!("Waiting for the saved microphone \"{name}\" to appear. The session starts by itself when it is connected.");
 }let mut m:MSG=zeroed();while GetMessageW(&mut m,null_mut(),0,0)>0{if keyboard(hwnd,&m){continue}if IsDialogMessageW(hwnd,&m)==0{TranslateMessage(&m);DispatchMessageW(&m);}}drop(Box::from_raw(STATE));STATE=null_mut();}}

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
 if !self.input.is_null(){let mut failed=waveInStop(self.input)!=0;failed|=waveInReset(self.input)!=0;for b in &mut self.ins{if b.flags()&WHDR_PREPARED!=0 && waveInUnprepareHeader(self.input,&mut*b.header,size_of::<WAVEHDR>() as u32)!=0{failed=true;}}
  // A device that was unplugged can refuse the first close. A leaked capture handle keeps the
  // microphone busy for the whole machine, so the close is retried before it is given up on.
  let mut closed=waveInClose(self.input)==0;
  for _ in 0..2{if closed{break}thread::sleep(Duration::from_millis(20));closed=waveInClose(self.input)==0;}
  if !closed{failed=true}
  if failed{self.cleanup.store(false,Ordering::Release);std::mem::forget(std::mem::take(&mut self.ins));}}
}}}
fn check(code:u32,what:&str)->Result<(),String>{if code==0{Ok(())}else{Err(format!("{what} failed (Windows audio code {code})"))}}
fn audio(input:&Device,route:Route,stop:&AtomicBool,status:&Mutex<String>,log:&Log,session:u64,mode:clear_mic::session::Mode,gain:Arc<AtomicU32>,music_cfg:Option<(music_run::Config,Arc<music_run::Shared>)>,noise_reduction:bool,denoise_model:clear_mic::denoise::Model,attn_limit_db:u32,pitch_live:Arc<std::sync::atomic::AtomicI32>,bypass:Arc<AtomicBool>,monitor_cfg:Option<(String,Arc<clear_mic::self_monitor::SelfMonitor>)>,quality:Option<Arc<clear_mic::quality::Live>>)->Result<(),String>{
 // v3.0.0.5: the v33 release gate is removed. The shipped build must open the
 // selected microphone on a normal launch (Enter on clear-mic.exe), as every
 // build since v28 did; nothing in packaging ever passed the trial flags.
 // One log file per session, opened before anything that can return, so every exit path writes an end line.
 let mut jl=jsonlog::JsonLog::open(session,&clear_mic::policy::TimingSwitches::from_args(std::env::args().skip(1)).describe(),&format!("{mode:?}"));
 let report=std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from).map(|p|p.join("ClearMic").join("performance-latest.json"));
 let mut performance=clear_mic::performance::Performance::default();performance.session(session);performance.mode(mode);
 if let Some(ref p)=report{performance.save(p,clear_mic::performance::Outcome::Incomplete).map_err(|_|"Current-session diagnostic initialization failed; no audio opened".to_string())?;}else{return Err("Current-session diagnostic path unavailable; no audio opened".into())}
 if let Some(ref p)=report{let mut empty_cpu=clear_mic::cpu_metrics::History::default();empty_cpu.session(session);clear_mic::report_store::replace(&p.with_file_name("cpu-latest.json"),empty_cpu.json().as_bytes(),262144).map_err(|_|"Current-session CPU report initialization failed; no audio opened".to_string())?;}
 let mut cpu_started=false;
 // Explicit catch/finalization boundary: all filter/device/monitor ownership is
 // inside the closure and is dropped before final outcome write, even on ?/panic.
 let operation=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||->Result<(),String>{
 // A device fault re-opens the engine inside this process instead of ending the session, twice at most
 // in five minutes; after that the session stops with a message instead of looping.
 let session_began=Instant::now();
 // The device the session runs on. It is replaced when the same microphone comes back under a new
 // device number after a re-plug.
 let mut current=input.clone();
 let mut waiting_since:Option<Instant>=None;
 // When the model became ready in the current attempt: a failure is reported as milliseconds after it,
 // which is the number that told us the session died at the same step every time.
 let mut model_ready_at:Option<Instant>=None;
 loop{
 let attempt=(||->Result<(),String>{
 // The device the engine opens: the same microphone, under whatever device number it has now.
 let input=&current;
 let _arm_before_final_report=clear_mic::shutdown::StopOnExit::new(stop);
 let live_quality=quality.as_ref().cloned().unwrap_or_else(||Arc::new(clear_mic::quality::Live::new(&clear_mic::quality::Quality::default())));
 let started_quality=live_quality.get();boot(&format!("quality: {}",started_quality.summary()));
 // The chosen model decides how the denoiser is built: DFN3 keeps the quality page's switches, an ONNX
 // model carries its own weights and attenuation limit.
 let factory=if denoise_model.is_dfn3(){clear_mic::Factory::with(&started_quality)}else{clear_mic::Factory::for_model(denoise_model,attn_limit_db)}.map_err(|e|e.to_string())?;model_ready_at=Some(Instant::now());
 if stop.load(Ordering::Acquire){return Ok(())}
 let cleanup=Arc::new(AtomicBool::new(true));
 let mut cable=cable::Cable::open(route,cleanup.clone()).map_err(|e|clear_mic::policy::device_fault(&format!("Explicitly selected preinstalled route required ({e}). No installation or fallback was attempted")))?;
 let _arm_stop_before_cable_close=clear_mic::shutdown::StopOnExit::new(stop);
 // v34: music is optional. A refusal or start failure leaves the voice path exactly as before and says why in the status.
 // What the music path will do, written to the log before it is attempted: the chosen render, the capture
 // ends it pairs with, and every candidate name found.
 if let Some((c,_))=&music_cfg{jl.status_note(&format!("music: {}",music_run::describe_start(c)));}
 let (mut music,music_note)=match &music_cfg{Some((c,sh))=>match music_run::Pipeline::start(c,sh.clone()){Ok(p)=>(Some(p),String::new()),Err(e)=>(None,format!("Music not started: {e}. Voice runs unchanged."))},None=>(None,String::new())};
 // A refusal or a stop on the music side is recorded the moment it is known: the status line is
 // overwritten by whatever ends the session next, and then the reason is gone for good.
 if !music_note.is_empty(){jl.status_note(&format!("music: {music_note}"));}
 let cpu_path=std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from).map(|p|p.join("ClearMic").join("cpu-latest.json"));
 let monitor=cpu_path.map(|p|cpu_monitor::Monitor::start(p,session)).transpose();
 cpu_started=matches!(&monitor,Ok(Some(_)));

 let mut scheduling=clear_mic::scheduling::Registration::new(thread_metrics::AudioScheduling);
 match &scheduling{Ok(_)=>performance.scheduling(1,0),Err(e)=>performance.scheduling(2,*e)}
 if let Some(ref p)=report{performance.save(p,clear_mic::performance::Outcome::Incomplete).map_err(|_|"Current-session scheduling report could not be saved; no capture opened".to_string())?;}
 // The self-monitor owns its own device and thread, started here and joined below so a restart never finds the
 // old device still open. It can only lose monitor audio; capture and the call never wait for it.
 let mon_stop=Arc::new(AtomicBool::new(false));let mon_note=Arc::new(Mutex::new(String::new()));
 let mon_thread=match monitor_cfg.as_ref(){Some((dev,mon))=>match monitor_run::spawn(mon.clone(),dev.clone(),mon_stop.clone(),mon_note.clone()){Ok(h)=>Some(h),Err(_)=>{*mon_note.lock().unwrap()="not started: the monitor thread could not be created; the microphone and the call are unaffected".into();None}},None=>None};
 let mut result=audio_session(input,stop,status,log,&mut cable,&factory,cleanup.clone(),&mut performance,mode,gain.clone(),&mut music,&music_note,&mut jl,noise_reduction,pitch_live.clone(),bypass.clone(),monitor_cfg.as_ref(),&mon_note,live_quality);
 mon_stop.store(true,Ordering::Release);
 // No unbounded join on any thread: the monitor is asked to stop, waited for briefly, and left to the
 // process exit if a driver call keeps it. The microphone and the call never depend on it.
 if let Some(h)=mon_thread{
  let deadline=Instant::now()+Duration::from_secs(2);
  while !h.is_finished()&&Instant::now()<deadline{thread::sleep(Duration::from_millis(20));}
  if h.is_finished(){let _=h.join();}else{boot("monitor thread did not stop in two seconds; the process exit releases it");std::mem::forget(h);}
 }
 if let Ok(ref mut guard)=scheduling{let reverted=guard.finish().is_ok();performance.reverted(reverted);if !reverted{result=Err("Windows MMCSS revert failed; successful scheduling cleanup is not claimed".into());}}
 drop(scheduling);
 drop(music);
 drop(cable);
 drop(monitor);
 if !cleanup.load(Ordering::Acquire){log.event(Event::CleanupUnconfirmed);
  // A device that was unplugged cannot be closed cleanly. That is expected here, and telling the member
  // to quit the whole app would hide the real reason, so only a clean session treats it as fatal.
  if !matches!(&result,Err(e) if clear_mic::policy::is_device_fault(e)){result=Err("Windows reported a device cleanup failure. Close the app, do not restart this session; no successful release is claimed".into());}}
 result
 })();
 match attempt{
  Ok(())=>return Ok(()),
  Err(e) if clear_mic::policy::is_device_fault(&e)=>{
   // Nothing was captured yet: this is a startup failure. Waiting for a re-plug would only hide it and
   // report a member stop for a session that never opened a device, so the real reason goes out now.
   if jl.frames==0{
    jl.status_note(&format!("session failed {} ms after ModelReady: {}. Microphone \"{}\", route {}.",model_ready_at.map(|t|t.elapsed().as_millis()).unwrap_or(0),clear_mic::policy::device_fault_reason(&e),current.name,route.label()));
    return Err(e)
   }
   let reason=clear_mic::policy::device_fault_reason(&e).to_string();
   let mut wait_ms:u64=100;
   // The silence alone is not proof that the cable or the device is gone, and a re-plug gives the same
   // microphone a new device number. Wait for it to come back, follow it, then re-open.
   loop{
    // Stop, close and quit must never wait for a device that may never come back. Only the member's own
    // request counts here: the arming guard sets the stop flag on every error path, and reading that as a
    // member stop is what turned a device fault into a silent code 0.
    if MEMBER_STOP.load(Ordering::Acquire){return Ok(())}
    if let Some(found)=unsafe{find_same_device(&current)}{
     if found!=current{current=found;}
     waiting_since=None;
     break;
    }
    let waited=waiting_since.get_or_insert_with(Instant::now).elapsed();
    *status.lock().unwrap()=format!("{reason}\r\nThe microphone is not connected right now. Plug it back in: the session resumes by itself (waiting {} seconds). Press F5 if it is already plugged in.",waited.as_secs());
    // Event-driven with backoff: a device-change event wakes this at once, otherwise the sleep grows to
    // two seconds. Nothing is polled and the thread costs no measurable CPU while it waits.
    if DEVICE_CHANGED.swap(false,Ordering::Acquire){wait_ms=100;}
    thread::sleep(Duration::from_millis(wait_ms));
    wait_ms=(wait_ms*2).min(2000);
   }
   let _=session_began;
   match ask_restart(){
    Some(count)=>{
     jl.restarted(count as u64,&reason);log.event(Event::Restart(count as u32));
     *status.lock().unwrap()=format!("Audio engine restarting in place ({count}/{} in five minutes) after: {reason}. The window stays open and the session continues.",clear_mic::restart::MAX_IN_WINDOW);
     // Growing delay between attempts: 1 s, 2 s, 4 s.
     thread::sleep(Duration::from_millis(250u64<<count.min(3)));
     continue;
    }
    None=>return Err(clear_mic::policy::device_fault(&format!("{reason}. {}",clear_mic::restart::REFUSED_TEXT))),
   }
  }
  Err(e)=>{
   jl.status_note(&format!("session failed {} ms after ModelReady: {}. Microphone \"{}\", route {}.",model_ready_at.map(|t|t.elapsed().as_millis()).unwrap_or(0),clear_mic::policy::device_fault_reason(&e),current.name,route.label()));
   return Err(e)
  }
 }
 }
 }));
 let result=match operation{Ok(result)=>result,Err(_)=>{log.event(Event::Panic);Err("Audio operation panicked; owned resources were unwound, successful release is not claimed".into())}};
 // A failure before the first frame is a startup failure and gets its own code, so a report never says
 // "stopped on an error" for a session that never opened the microphone.
 let result=if result.as_ref().err().is_some_and(|e|!clear_mic::policy::is_device_fault(e))&&jl.frames==0{
  result.map_err(|e|format!("No audio came in at all (0 frames). مفيش صوت داخل. {e}. The selected microphone was \"{}\" and the route was {}. {}",input.name,route.label(),clear_mic::policy::StopReason::StartupOpen.status()))
 }else{result};
 // Every path out of the session writes its end line here, with the reason it ended.
 if result.as_ref().err().is_some_and(|e|clear_mic::policy::is_device_fault(e)){DEVICE_FAULT_END.store(true,Ordering::Release);}
 let exit=if result.is_err(){jsonlog::Exit::Error}else if CLOSING.load(Ordering::Acquire){jsonlog::Exit::Closed}else if MEMBER_STOP.load(Ordering::Acquire){jsonlog::Exit::Stopped}else{jsonlog::Exit::Ended};
 jl.finish(&result,exit);
 let outcome=match &result{Ok(_)=>clear_mic::performance::Outcome::Stopped,Err(e) if e.starts_with("Processing overload")=>clear_mic::performance::Outcome::Overload,Err(_) if performance.frames()==0=>clear_mic::performance::Outcome::Startup,_=>clear_mic::performance::Outcome::OtherError};
 let saved=report.as_ref().is_some_and(|p|performance.save(p,outcome).is_ok());
 let result=result.map_err(|e|format!("{e}. {} Timing report {}. CPU 1 Hz sampling started={cpu_started}; separate cpu-latest.json retains up to 100 samples / 128 logical processors. Empty core arrays mean unavailable. Export diagnostics bundles available timing files with the unchanged original log",performance.summary(),if saved{report.as_ref().unwrap().display().to_string()}else{"could not be saved".into()}));
 if result.is_ok(){*status.lock().unwrap()=format!("{} Timing report {}. Session: {}. Stop-stall 5 seconds remains. Export diagnostics now; window stays open.",performance.summary(),if saved{"saved for this session"}else{"could not be saved"},mode.label());}
 result
}
fn audio_session(input:&Device,stop:&AtomicBool,status:&Mutex<String>,log:&Log,driver:&mut cable::Cable,factory:&clear_mic::Factory,cleanup:Arc<AtomicBool>,performance:&mut clear_mic::performance::Performance,mode:clear_mic::session::Mode,gain:Arc<AtomicU32>,music:&mut Option<music_run::Pipeline>,music_note:&str,jl:&mut jsonlog::JsonLog,noise_reduction:bool,pitch_live:Arc<std::sync::atomic::AtomicI32>,bypass:Arc<AtomicBool>,monitor:Option<&(String,Arc<clear_mic::self_monitor::SelfMonitor>)>,monitor_note:&Arc<Mutex<String>>,quality:Arc<clear_mic::quality::Live>)->Result<(),String>{unsafe{
 let check=|code,what|{if code!=0{log.event(Event::WindowsError(code));}check(code,what)};
 let init=Instant::now();let mut processor=match factory.denoiser(){Ok(p)=>p,Err(e)=>{jl.event(30,0,&format!("the model could not be started: {e}"));return Err(e)}};
 // Written here, not where the factory is built: the session is what loads the weights and the ONNX runtime,
 // and a log that says "model ready" before that has happened lies about where a failure came from. The line
 // carries a fingerprint of the bytes that were loaded and whether the model is really in the audio path, so
 // "the filter is running" is a fact in the log and on the first line of the status, not an assumption.
 log.event(Event::ModelReady);
 let model_line=format!("Model {} loaded in {} ms, fingerprint {}, {}.",processor.model().label(),init.elapsed().as_millis(),clear_mic::denoise::fingerprint(processor.model(),None),if noise_reduction{"running on every frame"}else{"NOT in the audio path: noise reduction is off"});
 jl.status_note(&model_line);boot(&model_line);{let mut st=status.lock().unwrap();st.insert_str(0,&format!("{model_line}\r\n"));}
 // The model is measured before the microphone opens, on a fresh engine so the test never touches the state the
 // real audio will use: a loaded model that leaves the hum exactly where it was is the failure this catches.
 let self_line=match factory.denoiser(){
  Ok(mut probe)=>match clear_mic::selftest::hum_selftest(|i,o|probe.process(i,o,false).map_err(|e|e.to_string()),1.6){
   Ok(t)=>{if !t.passed(){jl.note_trouble();}format!("{} {} {}",t.line(),if t.passed(){"The model is filtering."}else{"THE MODEL IS NOT FILTERING: the hum was not cut, so the audio is going out without it."},if noise_reduction{"Offline check on a separate copy of the model; the live path runs the same model."}else{"Offline check on a separate copy of the model ONLY: noise reduction is off, so the live path has no model at all."})},
   Err(e)=>format!("Self-test could not run: {e}")},
  Err(e)=>format!("Self-test could not open a second engine: {e}")};
 boot(&self_line);jl.status_note(&self_line);{let mut st=status.lock().unwrap();st.insert_str(0,&format!("{self_line}\r\n"));}let mut quality_chain=clear_mic::quality::Chain::new(&quality.get(),processor.lookahead_frames());
 // The FastEnhancer family leaves the bottom of the room in, so a 4th-order high-pass follows it.
 // Any other model gets none: a high-pass on DeepFilterNet3 would change a sound he already likes.
 {let hp=quality.get().hp_hz;quality_chain.set_high_pass(if processor.model().is_fastenhancer(){hp}else{0});}let mut voice_path=clear_mic::voice_path::VoicePath::default();let mut clock=clock::Clock::controlled(gain.clone(),true)?; // smart boost ON: the author approved headroom-aware makeup (Dec 9); OFF keeps the frozen v2.1 path
 // Built-in pitch changer (Light and Full). Off builds nothing, so the path stays bit-identical.
 let ui=shift_page::current();
 if ui.on{
  let cfg=clear_mic::dsp_voice::VoiceConfig{shift_on:true,pitch_semitones:ui.pitch_semitones,formant_pct:ui.formant_pct};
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
 if let Err(e)=check(if use_event{waveInOpen(&mut d.input,input.id,&fmt,capture_event.0 as usize,0,CALLBACK_EVENT)}else{waveInOpen(&mut d.input,input.id,&fmt,0,0,CALLBACK_NULL)},"Open 48kHz mono capture"){return Err(clear_mic::policy::device_fault(&e))}log.event(Event::MicOpen);
 let mut actual:WAVEINCAPSW=zeroed();if let Err(e)=check(waveInGetDevCapsW(d.input as usize,&mut actual,size_of::<WAVEINCAPSW>() as u32),"Verify opened physical capture"){return Err(clear_mic::policy::device_fault(&e))}
 let name_array=actual.szPname;let (mid,pid,version,formats,channels)=(actual.wMid,actual.wPid,actual.vDriverVersion,actual.dwFormats,actual.wChannels);
 if text(&name_array)!=input.name||format!("{mid}:{pid}:{version}:{formats}:{channels}")!=input.caps{return Err("Opened input differs from chosen input. Refresh and reselect".into())}
 let opened=identity::opened(d.input).map_err(|e|format!("Opened microphone identity lookup failed ({e:?}); capture not started"))?;
 if opened!=input.identity{return Err("Opened microphone interface/devnode differs from selection; capture not started".into())}
 validate_input(input)?;
 for _ in 0..clear_mic::policy::CAPTURE_RING{d.ins.push(Block::new(FRAME));let b=d.ins.last_mut().unwrap();check(waveInPrepareHeader(d.input,&mut*b.header,size_of::<WAVEHDR>() as u32),"Prepare capture")?;check(waveInAddBuffer(d.input,&mut*b.header,size_of::<WAVEHDR>() as u32),"Queue capture")?;}
 driver.begin().map_err(|e|e.to_string())?;log.event(Event::DriverArmed);
 if let Err(e)=check(waveInStart(d.input),"Start capture"){return Err(clear_mic::policy::device_fault(&e))}log.event(Event::MicStarted);
 let startup=init.elapsed().as_secs_f64();let mut ii=0usize;let mut count=0u64;let mut max=0f64;let mut sum=0f64;let mut report=Instant::now();let began=Instant::now();let mut last_input=Instant::now();let mut capture_paused=false;let mut accepted=0u64;let mut last_reset:Option<Instant>=None;let mut resets_in_window=0u32;let mut safe_resets=0u64;let mut skipped_logged=0u64;let mut skips=clear_mic::policy::RenderSkips::default();let mut debt=clear_mic::policy::Debt::default();let mut input_frame=[0f32;FRAME];let mut pre_frame=[0f32;FRAME];let mut out_frame=[0f32;FRAME];let mut chain_frame=[0f32;FRAME];let mut chain_out=[0f32;FRAME];let mut bypass_mix=clear_mic::bypass_mix::BypassMix::new(0);let(mut v_raw_ss,mut v_raw_pk,mut v_den_ss,mut v_den_pk,mut v_out_ss,mut v_out_pk,mut v_samp)=(0f64,0f32,0f64,0f32,0f64,0f32,0u64);let mut last_note=String::new();let mut diag_note=String::new();
 // Level watchdog: what comes in, what goes out, and whether anything swallowed the voice. A session that
 // runs perfectly and sends silence is the one failure a timing report cannot show.
 let(mut in_ss,mut out_ss,mut sig_frames,mut frames_second,mut swallow_run)=(0f64,0f64,0u64,0u64,0u32);
 let mut swallow_reported=false;let mut last_level=String::new();let mut last_hum=String::new();let mut bypass_runs=0u32;let mut bypass_ms_total=0u64;let mut bypass_on_at:Option<Instant>=None;let mut last_bypassed=false;let mut swallow_stage:Option<Stage>=None;
 // Two seconds of the input level, so a swallow is only believed when the input was speech and not a fan.
 let mut pre_hist:std::collections::VecDeque<f64>=std::collections::VecDeque::with_capacity(200);
 let mut swallow_restarts=0u32;let mut swallow_gave_up=false;
 // Set for a short window when the model stage is taken out of the path because the voice is not arriving:
 // the microphone still goes out through the hum filter, never raw and never as silence, and the stage comes
 // back by itself after the window instead of staying out for the session.
 let mut model_bypassed=false;let mut bypass_until:Option<Instant>=None;
 // Input gain staging: a quiet microphone is lifted to the level the model works at, and the same gain is taken
 // back out after the chain so the level that leaves is the level that came in.
 let mut input_gain=clear_mic::agc::InputGain::new();
 // One second of the pre-model signal, so the log can say what the hum removal left behind at 50, 100, 200 and 300 Hz.
 let mut hum_ring:Vec<f32>=Vec::with_capacity(48_000);
 // With no model behind the gain, a large lift only raises the room noise: the owner heard exactly that at
 // 04:40Z, where the gain climbed to +11.9 dB while he was quiet. The lift is capped there instead.
 if !noise_reduction{input_gain.set_ceiling_db(12.0);}
 let(mut gain_warned,mut cap_warned)=(false,false);
 let db=|ss:f64,n:f64|if ss>0.{(10.*(ss/n).log10()).max(-120.)}else{-120.};
 // The queue limits come from this machine, not from a fixed number: the guard learns the standing
 // depth of the route and warns above it; the capture ring is trimmed a reserve below its edge.
 let mut capture_guard=clear_mic::queue::QueueGuard::new(clear_mic::policy::CAPTURE_RING*clear_mic::drift::NOMINAL_FRAME_MS as usize);
 let mut render_guard=clear_mic::queue::QueueGuard::warning_only(clear_mic::policy::RENDER_BLOCKS*clear_mic::drift::NOMINAL_FRAME_MS as usize);
 let mut drift=clear_mic::drift::Drift::default();let mut beats_logged=0u64;let mut drift_warned=false;let mut queue_note=String::new();let mut trim_reported=false;
 // The capture queue is the only queue that ever discards audio, so it gets its own running count:
 // how often it was cut, and how many of the oldest frames went back to the driver.
 let mut cap_trims=0u64;let mut cap_dropped=0u64;
 // Which clock the loop follows: the render device's own position when WinMM reports one (mode A), the
 // slope of the queue depth when it does not (mode B). Decided once from what the device answers, then
 // written to the log and the status line so a session can be explained afterwards.
 const BLOCK_NOISE_PPM:f64=150.;
 const WIDE_NOISE_PPM:f64=300.;
 let mut consumer=clear_mic::drift::ConsumerRate::default();
 let mut rate_fit=clear_mic::drift::QueueRate::default();
 let mut mode_set=false;let mut mode_a=false;let mut mode_note=String::new();let mut applied_rate=0f64;
 let mut learned=false;let mut saturated_since:Option<Instant>=None;
 let sampler=resmon::Sampler::spawn();
 // The first lines of a session name the binary that wrote them: the printed "Build 3.0.0.5" is a constant
 // in the source, so a log could not be matched to a build without this.
 boot(&format!("session identity: {}",jsonlog::identity()));
 // Where the model credits are, so a user can find them from the log alone.
 boot("model credits: licenses/NOTICE-fastenhancer.md (FastEnhancer students) and licenses/NOTICE-dpdfnet.md (DPDFNet) beside the app");
 let probe_line=match driver.played_samples(){Ok(v)=>format!("render position at start: {v} samples"),Err(c)=>format!("render position at start: WinMM error {c}")};
 jl.status_note(&probe_line);boot(&probe_line);
 while !stop.load(Ordering::Acquire){
  // Diagnostics are best-effort: a writer failure must never stop audio (3005o reviewer
  // finding). Surface the first OS error code once in the status line and keep processing.
  if diag_note.is_empty()&&log.counts().1>0{
   if let Some(code)=log.first_error_code(){log.event(Event::WindowsError(code as u32));}
   diag_note=format!(" Diagnostics unavailable{}; audio is unaffected and keeps running. Export diagnostics will be incomplete.",log.first_error_code().map(|c|format!(", Windows error {c}")).unwrap_or_default());
  }
  if d.ins[ii].flags()&WHDR_DONE==0{
   // A device event (the charger going in, a power change, a re-enumerated endpoint) stops the driver for a
   // moment. That is not the microphone being gone, so the wait is longer while one is pending, and after
   // the grace the worker pauses and says so instead of ending the session.
   let since=last_input.elapsed().as_millis().min(u64::MAX as u128) as u64;
   let belief=if DEVICE_CHANGED.load(Ordering::Acquire){DEVICE_EVENT_GRACE_MS}else{CAPTURE_SILENCE_MS};
   if since>belief{
    if since<=belief+DEVICE_PAUSE_LIMIT_MS{
     if !capture_paused{
      capture_paused=true;jl.event(11,since as i64,"microphone delivered no frame while a device event is pending; paused, waiting");
      let old=status.lock().unwrap().clone();
      *status.lock().unwrap()=format!("The microphone stopped for a moment: a Windows device event, for example the charger going in. Paused and waiting for it to come back. Nothing is ended and nothing exits.\r\n{old}");
     }
    }else{
     let reason=clear_mic::policy::decide_device_event(true).unwrap_or(clear_mic::policy::StopReason::DeviceRemoved);
     jl.event(11,since as i64,"microphone delivered no frame for the whole pause window; the session ends here");
     return Err(clear_mic::policy::device_fault(&format!("Physical microphone supplied no full frame for {} seconds. {}",since/1000,reason.status())))
    }
   }
   if use_event{windows_sys::Win32::System::Threading::WaitForSingleObject(capture_event.0,5);}else{thread::sleep(Duration::from_millis(1));}continue}
  if capture_paused{
   capture_paused=false;DEVICE_CHANGED.store(false,Ordering::Release);
   jl.event(11,0,"microphone is delivering frames again; the session resumed on the same handle");
   let old=status.lock().unwrap().clone();
   *status.lock().unwrap()=format!("The microphone is back. The session resumed on the same stream, without a restart.\r\n{old}");
  }
  last_input=Instant::now();let capture_done=d.ins.iter().filter(|b|b.flags()&WHDR_DONE!=0).count();performance.queues(capture_done,0);
  // v33 safe reset: a stall longer than 40 ms leaves stale capture backlog. Discard the old frames (never raw audio)
  // and continue with the newest; stop only if the backlog keeps refilling (more than 3 resets inside 30 s).
  if last_reset.is_some_and(|t|t.elapsed()>Duration::from_secs(30)){resets_in_window=0}
  let mut trimmed=false;let mut cpu_us_second=0u64;let mut clock_at_limit=false;
  let capture_verdict=capture_guard.observe(capture_done*clear_mic::drift::NOMINAL_FRAME_MS as usize);
  match capture_verdict{
   clear_mic::queue::Verdict::Warn{depth_ms,limit_ms}=>{
    queue_note=format!("Capture queue {depth_ms} ms, above the learned safe line {limit_ms} ms.");
    jl.event(13,depth_ms as i64,"capture queue above the learned safe line");
   }
   clear_mic::queue::Verdict::Ok=>{if !queue_note.is_empty(){queue_note.clear();}}
   clear_mic::queue::Verdict::Trim{to_ms}=>{
    // The ring reached its edge: this is the trim the guard asked for. Keep the newest audio, hand the
    // old frames back to the driver, and record it - never drop audio in silence. A ring that keeps
    // refilling inside the window is a capture storm: stop with the same reason the safe-reset path
    // uses, instead of discarding audio forever.
    // A backlog that keeps refilling is flushed again, never a reason to end the session: the old stop
    // code 11 ended a session while the measured clock error was 29 ppm, which the member never chose.
    if resets_in_window>=clear_mic::policy::STORM_RESETS_BEFORE_STOP{
     jl.event(13,resets_in_window as i64,"capture backlog refilled after a reset; flushing again instead of stopping");
     let old=status.lock().unwrap().clone();
     *status.lock().unwrap()=format!("The capture queue refilled right after a reset, so it was flushed again. The session continues; if this repeats the microphone or the cable is delivering audio faster than it is consumed.\r\n{old}");
    }
    resets_in_window+=1;last_reset=Some(Instant::now());trimmed=true;
    let keep=(to_ms/clear_mic::drift::NOMINAL_FRAME_MS as usize).max(1);
    let mut left=capture_done.saturating_sub(keep);let mut dropped=0usize;
    while left>0&&d.ins[ii].flags()&WHDR_DONE!=0{
     if let Err(e)=check(waveInAddBuffer(d.input,&mut*d.ins[ii].header,size_of::<WAVEHDR>() as u32),"Requeue capture during a queue trim"){return Err(clear_mic::policy::device_fault(&e))}
     ii=(ii+1)%d.ins.len();left-=1;dropped+=1;
    }
    safe_resets+=1;cap_trims+=1;cap_dropped+=dropped as u64;jl.note_trouble();
    jl.event(13,dropped as i64,"capture queue reached the ring edge; the oldest frames were discarded");
    queue_note=format!("Capture queue reached the ring edge: {dropped} oldest frames discarded, the newest kept.");
   }
  }
  // A pass the trim already handled has had its edge hit counted once, above: the safe-reset decision
  // must not count the same pass again, so it is skipped and the real depth is read back.
  let capture_done=match clear_mic::policy::capture_step(trimmed,capture_done,resets_in_window){
   clear_mic::policy::CaptureStep::TrimHandled=>d.ins.iter().filter(|b|b.flags()&WHDR_DONE!=0).count(),
   clear_mic::policy::CaptureStep::Decide(clear_mic::policy::CaptureAction::Proceed)=>capture_done,
   clear_mic::policy::CaptureStep::Decide(clear_mic::policy::CaptureAction::Stop(r))=>return Err(r.status()),
   clear_mic::policy::CaptureStep::Decide(clear_mic::policy::CaptureAction::FlushAndContinue)=>{
    // Cut the excess the same way a safe reset does, and count it, but keep the session alive.
    resets_in_window+=1;last_reset=Some(Instant::now());
    let keep=(clear_mic::policy::TARGET_CAPTURE_FRAMES).max(1);let mut left=capture_done.saturating_sub(keep);let mut dropped=0usize;
    while left>0&&d.ins[ii].flags()&WHDR_DONE!=0{if let Err(e)=check(waveInAddBuffer(d.input,&mut*d.ins[ii].header,size_of::<WAVEHDR>() as u32),"Requeue capture during a flush"){return Err(clear_mic::policy::device_fault(&e))}ii=(ii+1)%d.ins.len();left-=1;dropped+=1;}
    safe_resets+=1;cap_trims+=1;cap_dropped+=dropped as u64;jl.note_trouble();jl.event(13,dropped as i64,"capture backlog flushed again; the session continues");
    let old=status.lock().unwrap().clone();
    *status.lock().unwrap()=format!("Capture queue flushed again ({dropped} oldest frames discarded); the session continues.\r\n{old}");
    d.ins.iter().filter(|b|b.flags()&WHDR_DONE!=0).count()
   },
   clear_mic::policy::CaptureStep::Decide(clear_mic::policy::CaptureAction::SafeReset{discard})=>{
    resets_in_window+=1;last_reset=Some(Instant::now());let mut left=discard;
    while left>0&&d.ins[ii].flags()&WHDR_DONE!=0{if let Err(e)=check(waveInAddBuffer(d.input,&mut*d.ins[ii].header,size_of::<WAVEHDR>() as u32),"Requeue capture during safe reset"){return Err(clear_mic::policy::device_fault(&e))}ii=(ii+1)%d.ins.len();left-=1;}
    safe_resets+=1;cap_trims+=1;cap_dropped+=(discard-left) as u64;jl.note_trouble();log.event(Event::SafeReset((discard-left) as u32));
    d.ins.iter().filter(|b|b.flags()&WHDR_DONE!=0).count()
   }
  };
  clear_mic::policy::queues(capture_done,false).map_err(|r|r.status())?;
  if d.ins[ii].recorded()!=(FRAME*2) as u32{return Err(clear_mic::policy::device_fault("Partial capture frame from the microphone"))}
  for (x,&v) in input_frame.iter_mut().zip(d.ins[ii].data.iter()){*x=v as f32/32768.;}
  let rq=Instant::now();if let Err(e)=check(waveInAddBuffer(d.input,&mut*d.ins[ii].header,size_of::<WAVEHDR>() as u32),"Requeue capture"){return Err(clear_mic::policy::device_fault(&e))}ii=(ii+1)%d.ins.len();let requeue_time=rq.elapsed();
  let cpu_before=thread_metrics::cpu_ticks();let t=Instant::now();let bypassed=bypass.load(Ordering::Relaxed);
  // Quality switches first: the page writes, this thread reads. Attenuation limit and post-filter beta
  // go straight into libDF's own setters (next hop, no restart); the stage switches rebuild only their
  // own filter, keeping state, so a toggle never drops audio. The mask choice is read at Start only.
  let q_now=quality.get();
  if quality_chain.stale(&q_now){
   let before=quality_chain.quality();
   if q_now.atten!=before.atten{processor.set_atten_lim(q_now.atten.db());}
   if q_now.post_filter!=before.post_filter{processor.set_post_filter_beta(q_now.beta());}
   quality_chain.update(&q_now);
   quality_chain.set_high_pass(if processor.model().is_fastenhancer(){q_now.hp_hz}else{0});
   boot(&format!("quality change applied: {}",q_now.summary()));
  }
  let gain_now=input_gain.step(&input_frame);
  let mut lifted=[0f32;FRAME];
  if (gain_now-1.0).abs()>1e-9{for i in 0..FRAME{lifted[i]=(input_frame[i] as f64*gain_now) as f32}}else{lifted.copy_from_slice(&input_frame);}
  let pre_start=Instant::now();
  quality_chain.pre(&lifted,&mut pre_frame);
  hum_ring.extend_from_slice(&pre_frame);if hum_ring.len()>48_000{let drop=hum_ring.len()-48_000;hum_ring.drain(0..drop);}
  let pre_time=pre_start.elapsed();
  // Both sides of the bypass crossfade stay live every frame: the chain keeps running while the bypass is on,
  // because its output is the side the fade comes back to, and the microphone keeps filling the delay line
  // while it is off, so the fade never has to start from a cold buffer.
  // The model is the member's choice: DeepFilterNet3, or none at all (the raw microphone with the hum
  // filter and the stages after the model). Choosing none is instant: the built model simply stays idle.
  // The model that runs is the one the session built (`processor`): DeepFilterNet3, DPDFNet-2 or DPDFNet-8.
 // The quality page's own model switch must never veto it: gating here on `q_now.model` turned a chosen
 // DPDFNet-2 into a byte copy of the pre-model audio with no message anywhere.
 let model_on=noise_reduction;
  let model_start=Instant::now();
  // The model's own error text goes into the log, not only the event code: a model that dies on a
  // frame has to name itself in the export, or the next reader is left guessing at a number.
  if model_on{if let Err(e)=processor.process(&pre_frame,&mut chain_frame,false){jl.event(31,0,&format!("the model failed on a frame: {e}"));return Err(e.to_string())}}else{chain_frame.copy_from_slice(&pre_frame);}
  let model_time=model_start.elapsed();
  quality_chain.set_model_active(model_on);
  let post_start=Instant::now();
  quality_chain.post(&pre_frame,&mut chain_frame);
  // The lift comes back out here: the chain works at a level it can filter at, and the call hears the level
  // the microphone really has. Without this the app would be a 40 dB amplifier.
  if (gain_now-1.0).abs()>1e-9{for v in chain_frame.iter_mut(){*v=(*v as f64/gain_now) as f32}}
  let post_time=post_start.elapsed();
  // The pause gate may only close on a level the hum tracker calls a steady line; a held note or a
  // vowel is not room noise.
  voice_path.set_steady_line(quality_chain.steady_line());
  let voice_start=Instant::now();
  if model_bypassed{if (gain_now-1.0).abs()>1e-9{for i in 0..FRAME{chain_out[i]=(pre_frame[i] as f64/gain_now) as f32}}else{chain_out.copy_from_slice(&pre_frame);}}
  else if voice_path.is_off(){chain_out.copy_from_slice(&chain_frame);}else{voice_path.process(&chain_frame,&mut chain_out).map_err(|e|e.to_string())?;}
  let voice_time=voice_start.elapsed();
  // The chain answers late, by its own delay; the raw side is held back by the same amount so the fade joins one
  // instant of speech to itself instead of cutting that time out of the stream. The delay may only move while the
  // filter is fully in, which is exactly when the raw side is unused.
  // The raw side is held back by the chain's own delay: the shifter's, plus how much later this model
// answers than DFN3 (zero for DFN3, so its path is untouched).
 bypass_mix.set_delay(voice_path.delay_samples()+processor.delay_samples().saturating_sub(clear_mic::denoise::DELAY_DFN3));
  bypass_mix.mix(&input_frame,&chain_out,bypassed,&mut out_frame);
  // Per frame, in the linear domain: a frame of microphone signal with a silent output is the one thing that
  // must never pass unmentioned, whatever the stages say they did.
  {let(mut fi,mut fo)=(0f64,0f64);for i in 0..FRAME{let(x,y)=(input_frame[i] as f64,out_frame[i] as f64);fi+=x*x;fo+=y*y;}
   in_ss+=fi;out_ss+=fo;frames_second+=1;if fo/(FRAME as f64)>1e-5{sig_frames+=1;}
   if out_frame.iter().any(|v|v.abs()>1.0){performance.clipped(true);}
   performance.signal(fo/(FRAME as f64)>1e-5);
   // Which stage took the voice, if any. The first stage that is silent while the stage before it carries
   // signal is the one that swallowed it, and only that one is touched: steady room noise over a quiet output
   // is not the same signature as a model that returns nothing.
   let level=|f:&[f32;FRAME]|{let mut ss=0f64;for v in f.iter(){ss+=*v as f64**v as f64}db(ss,FRAME as f64)};
   let(p,m,v)=(level(&pre_frame),level(&chain_frame),level(&chain_out));
   if pre_hist.len()==200{pre_hist.pop_front();}pre_hist.push_back(p);
   let culprit=if p>-40.0&&m< -60.0{Some(Stage::Model)}else if p>-40.0&&m>-40.0&&v< -60.0{Some(Stage::Voice)}else{None};
   match culprit{
    Some(st) if Some(st)==swallow_stage=>swallow_run+=1,
    Some(st)=>{swallow_stage=Some(st);swallow_run=1},
    None=>{swallow_stage=None;swallow_run=0},
   }
   if p>-40.0&&m>-60.0&&swallow_stage==Some(Stage::Model){swallow_stage=None;swallow_run=0}}
  if !voice_path.is_off()&&!bypassed{for i in 0..FRAME{let(r,d,o)=(input_frame[i],chain_frame[i],out_frame[i]);v_raw_ss+=(r as f64)*(r as f64);v_raw_pk=v_raw_pk.max(r.abs());v_den_ss+=(d as f64)*(d as f64);v_den_pk=v_den_pk.max(d.abs());v_out_ss+=(o as f64)*(o as f64);v_out_pk=v_out_pk.max(o.abs());}v_samp+=FRAME as u64;}
  let stage=Instant::now();
  let ds=driver.status().map_err(|e|e.to_string())?;performance.queues(capture_done,ds.queued_bytes as usize/4);
  if let Some((_,m))=monitor{m.push(&out_frame);}
 clock.push(&out_frame,ds.queued_bytes as usize/4)?;performance.gain(clock.extra_db());
  let clock_time=stage.elapsed();let stage=Instant::now();
  // Music off (None) takes exactly the previous mono send path; music on mixes and sends the stereo block.
  while clock.pop(&mut out_frame){let sent=match music.as_mut(){None=>driver.send(&out_frame),Some(m)=>{let mixed=m.mix(&out_frame);driver.send_stereo(&mixed)}}.map_err(|e|e.to_string())?;
   if sent{accepted+=1;if let Some(run)=skips.close_run(){log.event(Event::SkipRun(run));jl.skip_run(run);}}
   else{let queued=driver.status().map_err(|e|e.to_string())?.queued_bytes;let now_ms=began.elapsed().as_millis() as u64;
    if let Err(r)=skips.skipped(now_ms,queued){if let Some(run)=skips.close_run(){log.event(Event::SkipRun(run));jl.skip_run(run);}return Err(r.status())}}}
  let render_time=stage.elapsed();let total_time=t.elapsed();let cpu_after=thread_metrics::cpu_ticks();performance.frame(clear_mic::performance::Stages{pre:pre_time,model:model_time,post:post_time,voice:voice_time,clock:clock_time,render:render_time,requeue:requeue_time,total:total_time});jl.frames=count+1;jl.resets=safe_resets;if total_time>Duration::from_millis(20){jl.stall(total_time,model_time,clock_time,render_time,requeue_time,capture_done as u64);}performance.cpu(cpu_before,cpu_after,total_time);if let (Some(a),Some(b))=(cpu_before,cpu_after){cpu_us_second=cpu_us_second.saturating_add(b.saturating_sub(a)/10);}let ms=total_time.as_secs_f64()*1000.;count+=1;sum+=ms;max=max.max(ms);if debt.frame(ms).is_err(){*status.lock().unwrap()="Processing overload. Stopping, never raw mic. No quality fallback.".into();log.event(Event::WorkerError);thread::sleep(Duration::from_millis(50));return Err("Processing overload: stopped without raw fallback".into())}
  let beat=drift.beats_due(count);
  if beat>beats_logged||report.elapsed()>=Duration::from_millis(HEARTBEAT_MS*2){
   // One beat per 100 frames (one second of audio), so the heartbeat stays on the audio clock and the
   // difference between the two clocks is measured instead of accumulating.
   beats_logged=beat;
   let ppm=drift.observe(count,began.elapsed().as_millis() as u64);
   if drift.over_warn()&&!drift_warned{drift_warned=true;jl.event(14,ppm,"audio clock and app clock differ");}
   // A correction sitting on its limit is a fact the member has to be told once: the number the log used
   // to print in that case was the clamp, so a real mismatch looked like a constant -1000.
   if clock.saturated()&&!clock_at_limit{
    clock_at_limit=true;log.event(Event::ClockCorrection(clock.ppm()));
    jl.event(16,clock.ppm() as i64,"clock correction reached its limit; the audio and the render clocks differ by more than the corrector can follow");
    jl.status_note(&format!("clock correction at its limit ({} ppm): the microphone and the render clocks differ by more than the corrector can follow; audio stays clean, but a long call may drift",clock.ppm()));
   }
   let ds=driver.status().map_err(|e|e.to_string())?;
   // The queue depth the loop steers on, and the frames the device actually accepted: mode A compares the
   // device's position with the packets it accepted, never with the frames produced (a skipped packet is
   // audio the device never got, and counting it would read as a whole block of drift) and never with the
   // wall clock. A skip inside the window throws the window away.
   let queued_samples=ds.queued_bytes as u64/4+clock.queued() as u64;
   let produced_frames=accepted*clear_mic::FRAME as u64;
   if ds.skipped!=skipped_logged{consumer.reset();}
   // The queue fit collects from the first beat in both modes, so a fallback to it is never a cold start.
   rate_fit.push(began.elapsed().as_millis() as u64,queued_samples);
   if !mode_set{
    match driver.played_samples(){
     Ok(position)=>match consumer.observe(position,produced_frames){
      Ok(Some(ppm))=>{mode_set=true;mode_a=true;applied_rate=ppm;clock.feed_forward(ppm);
       mode_note=format!("Render clock: mode A, the device's own position ({position} samples, {ppm:.0} ppm against produced frames).");}
      Ok(None)=>{}
      Err(why)=>{mode_set=true;mode_note=format!("Render clock: mode B, queue fit. The device reported {position} samples but {why}.");jl.note_trouble();}
     },
     Err(code)=>{mode_set=true;mode_note=format!("Render clock: mode B, queue fit. WinMM returned error {code} for the device position.");}
    }
    if mode_set{jl.status_note(&mode_note);boot(&mode_note);}
   }else if mode_a{
    if let Ok(position)=driver.played_samples(){
     match consumer.observe(position,produced_frames){
      Ok(Some(ppm))=>{applied_rate=ppm;clock.feed_forward(ppm);}
      Ok(None)=>{}
      Err(why)=>{mode_a=false;jl.note_trouble();mode_note=format!("Render clock: the device position {why}; falling back to mode B, queue fit.");jl.status_note(&mode_note);}
     }
    }
   }
   if !mode_a{
    if let Some(ppm)=rate_fit.ppm(){
     // The counter moves in whole blocks, so a change smaller than a block over the window is the counter's
     // own noise, not a new rate: it is ignored instead of being applied as a rate change. A short window
     // is noisier (about 170 ppm at fifteen points, about 8 ppm once it is full), so it gets a wider band.
     let band=if rate_fit.settled(){BLOCK_NOISE_PPM}else{WIDE_NOISE_PPM};
     if (ppm-applied_rate).abs()>band{applied_rate=ppm;clock.feed_forward(ppm);}
    }
   }
   // A queue that will not come down while the correction sits on its limit means the device holds a depth
   // of its own. Learn that depth once, bounded, instead of pushing against it for the whole call.
   if clock.saturated(){
    let since=*saturated_since.get_or_insert_with(Instant::now);
    if !learned&&since.elapsed()>Duration::from_secs(30){
     learned=true;clock.learn_target(queued_samples);
     let note=format!("Render queue: the device holds {queued_samples} samples ({:.0} ms) and the correction sat on its limit for thirty seconds, so the loop steers to that depth from now on.",queued_samples as f64/48.);
     jl.status_note(&note);boot(&note);
    }
   }else{saturated_since=None}
   // Under pressure the packet queue drops its oldest audio instead of growing; say so once.
   let (trimmed,trims)=clock.trimmed();
   if trims>0&&!trim_reported{trim_reported=true;jl.note_trouble();jl.event(13,trimmed as i64,"render queue trimmed the oldest audio under pressure");}
   match render_guard.observe((ds.queued_bytes/4/48) as usize){
    clear_mic::queue::Verdict::Warn{depth_ms,limit_ms}=>{queue_note=format!("Render queue {depth_ms} ms, above the learned safe line {limit_ms} ms.");jl.event(13,depth_ms as i64,"render queue above the learned safe line");}
    // The render guard is warning-only: dropping audio on the render ring would be a gap in the call,
    // so it never asks for a trim. The packet queue's own trim is reported above.
    clear_mic::queue::Verdict::Trim{..}=>{}
    clear_mic::queue::Verdict::Ok=>{}
   }
   let monitor_line=match monitor{Some((_,m))=>{let note=monitor_note.lock().unwrap().clone();let base=if m.is_on(){format!(" Self-monitor: {}, volume {:.0}%.",if note.is_empty(){"starting"}else{note.as_str()},m.gain()*100.)}else{" Self-monitor is off; the microphone and the call are unaffected.".to_string()};let drop=m.dropped();if drop>0{format!("{base} Monitor audio dropped {drop} samples; the call was not affected.")}else{base}},None=>String::new()};
   let music_line=match music.as_ref(){Some(m)=>format!(" {}",m.status()),None=>if music_note.is_empty(){String::new()}else{format!(" {music_note}")}};
   let stage_line:String=if model_bypassed{format!("model BYPASSED (hum filter only, {})",if swallow_gave_up{"not retried this session"}else{"retrying"})+&format!(" -> sinc clock matching -> approved +3dB/0.89 limiter")}else if !voice_path.is_off()&&!noise_reduction{format!("NO MODEL IN THE PATH (noise reduction is off) -> pitch changer -> sinc clock matching -> approved +3dB/0.89 limiter").to_string()}else if noise_reduction{format!("{} ({} ms delay) -> sinc clock matching -> approved +3dB/0.89 limiter",processor.model().label(),processor.delay_samples()/48)}else{"noise reduction -> sinc clock matching -> approved +3dB/0.89 limiter".to_string()};
   log.event(Event::RenderQueue{queued:ds.queued_bytes,packets:ds.packets.min(u32::MAX as u64) as u32});jl.skips=ds.skipped;jl.heartbeat(capture_done as u64,ds.queued_bytes as u64,ds.packets as u64,ppm,cpu_us_second,queued_samples,&sampler.cached());cpu_us_second=0;if ds.skipped!=skipped_logged{skipped_logged=ds.skipped;log.event(Event::RenderSkipped(ds.skipped.min(u32::MAX as u64) as u32));}
   log.event(Event::Processed);log.event(Event::ClockCorrection(clock.ppm()));*status.lock().unwrap()=format!("Processed packets submitted to selected vendor virtual endpoint {accepted}/{count}. Telegram receipt is NOT verified.\r\n{stage_line}. Frame mean {:.2}ms; max {max:.2}ms.\r\nProcessing wall time {:.1}% one core-equivalent, not process CPU. Startup {startup:.2}s. Clock correction {}ppm. Queued render bytes {}. Native underrun counters unavailable. Safe capture resets {safe_resets}. Skipped render packets {skipped_logged} (longest run {}).\r\nMicrophone remains open until Stop. No recording is saved. Audio-free 1 Hz CPU sampling and stage timing active; Export diagnostics after Stop. Mode: {}; capture elapsed {} seconds. Extra gain +{} dB before approved limiter.{music_line}{monitor_line}{diag_note}",sum/count as f64,sum/1000./began.elapsed().as_secs_f64()*100.,clock.ppm(),ds.queued_bytes,skips.longest,mode.label(),began.elapsed().as_secs(),gain.load(Ordering::Relaxed));if !queue_note.is_empty(){status.lock().unwrap().push_str(&format!("\r\n{queue_note}"))}
   if !mode_note.is_empty(){status.lock().unwrap().push_str(&format!("\r\n{mode_note}"))}
   if drift.over_warn(){status.lock().unwrap().push_str(&format!("\r\nAudio clock and app clock differ by {} ppm; the heartbeat follows the audio clock.",drift.ppm()))}
   if clock.saturated(){status.lock().unwrap().push_str(&format!("\r\nClock correction is at its limit ({} ppm): the microphone and the render clocks differ by more than the corrector can follow. Audio stays clean; a long call may drift.",clock.ppm()))}
   status.lock().unwrap().push_str(&format!("\r\nQuality: {}",quality_chain.quality().summary()));
   if !voice_path.is_off(){let vs=voice_path.stats();let sec=voice_path.take_second();let n=v_samp.max(1)as f64;let e6=|ss:f64|((ss/n).sqrt()*1e6)as u64;let pk=|p:f32|(p*1e6)as u64;jl.voice(&jsonlog::VoiceRec{frames:count,gate_permille:(vs.gate_gain*1000.)as u64,gate_open:vs.gate_gain>0.5,gate_floor_e6:pk(vs.gate_floor),gate_rms_e6:pk(vs.gate_rms),raw_rms_e6:e6(v_raw_ss),raw_peak_e6:pk(v_raw_pk),den_rms_e6:e6(v_den_ss),den_peak_e6:pk(v_den_pk),cin_rms_e6:sec.cin_rms_e6,cin_peak_e6:sec.cin_peak_e6,cout_rms_e6:sec.cout_rms_e6,cout_peak_e6:sec.cout_peak_e6,out_rms_e6:e6(v_out_ss),out_peak_e6:pk(v_out_pk),chunks:vs.chunks,late:vs.late_chunks,starves:vs.starves,alive:vs.worker_alive,warming:voice_path.is_warming(),in_drop:vs.input_dropped,out_drop:vs.output_dropped,vq_samples:voice_path.queue_samples()as u64,inq_samples:sec.inq_samples,outq_samples:sec.outq_samples});(v_raw_ss,v_raw_pk,v_den_ss,v_den_pk,v_out_ss,v_out_pk,v_samp)=(0.,0.,0.,0.,0.,0.,0);let note=if !vs.worker_alive{format!(" The pitch changer stopped after {} chunks. Output stays silent; the raw microphone is never substituted. Stop and Start to retry - more latency will not fix this.",vs.chunks)}else if vs.late_chunks>0||vs.starves>0||vs.output_dropped>0{format!(" The pitch changer is behind real time: {} late chunks, {} silent gaps, {} dropped samples. Turn the pitch changer off if this continues. The raw microphone is never substituted.",vs.late_chunks,vs.starves,vs.output_dropped)}else{format!(" Pitch changer on, {} ms buffer, keeping up.",DSP_BUFFER_MS)};let note=format!("{note} Gate {:.0}% open, input RMS {:.4}, noise floor {:.4}.",vs.gate_gain*100.,vs.gate_rms,vs.gate_floor);status.lock().unwrap().push_str(&note);if note!=last_note{jl.status_note(&note);last_note=note;}}// Once a second: the two numbers a person can act on, and an alarm if the voice is being swallowed.
   {let n=frames_second.max(1) as f64;let(in_db,out_db)=(db(in_ss,n),db(out_ss,n));
    let pct=if frames_second>0{sig_frames as f64*100./frames_second as f64}else{0.};
    let over=if in_db>0.0||out_db>0.0{" OVER: above full scale" }else{""};
    let level_line=format!("Input {in_db:.0} dBFS, output {out_db:.0} dBFS{over}; {pct:.0}% of frames carried signal. Input gain {:+.1} dB (mic {:.0} dBFS -> {:.0} dBFS).",input_gain.db(),input_gain.input_dbfs(),input_gain.input_dbfs()+input_gain.db());
    status.lock().unwrap().push_str(&format!("\r\n{level_line}"));
    if level_line!=last_level{jl.status_note(&level_line);last_level=level_line;}
    // What the hum removal left, and what the tracker was doing while it left it: the
    // frequency it is locked on, whether this frame was classified speech or hum, and
    // how long the speech hold has run. This is the line a report is judged on.
    // What a future export needs and what does not depend on a metric definition: which model
    // ran, its high-pass, whether it was in the path at all, and how often the render or the
    // engine had to give up on it.
    if model_bypassed!=last_bypassed{
     if model_bypassed{bypass_runs+=1;bypass_on_at=Some(Instant::now());jl.event(32,bypass_runs as i64,"the model left the audio path");}
     else{if let Some(t)=bypass_on_at.take(){bypass_ms_total+=t.elapsed().as_millis() as u64;}jl.event(33,bypass_ms_total as i64,"the model came back into the audio path");}
     last_bypassed=model_bypassed;
    }
    {let path_line=format!("Model {} ({}), high-pass {} Hz, {}, render skips {} (longest run {}), model restarts {}, out of the path {} s in {} runs, capture trims {} ({} oldest frames discarded).",
        processor.model().label(),processor.model().key(),quality.get().hp_hz,
        if model_bypassed||!noise_reduction{"NOT in the audio path"}else{"in the audio path"},
        ds.skipped,skips.longest,swallow_restarts,bypass_ms_total/1000,bypass_runs,cap_trims,cap_dropped);
     status.lock().unwrap().push_str(&format!("\r\n{path_line}"));
     if path_line!=last_hum{jl.status_note(&path_line);last_hum=path_line;}}
    // Said once, when it first matters: a microphone this quiet is a Windows level problem, and the member
    // should know that raising it there gives cleaner sound than any amount of digital gain.
    if !gain_warned&&input_gain.db()>30.0{
     gain_warned=true;
     let w=format!("Input gain {:+.1} dB — the Windows microphone level is very low; raising it there would give cleaner sound than digital gain. مكسب الدخل عالي لأن مستوى المايك في ويندوز واطي جدًا.",input_gain.db());
     boot(&w);jl.status_note(&w);status.lock().unwrap().push_str(&format!("\r\n{w}"));
    }
    if !cap_warned&&input_gain.db()>=clear_mic::agc::MAX_LIFT_DB-0.1&&input_gain.input_dbfs()+input_gain.db()<clear_mic::agc::TARGET_DBFS-1.0{
     cap_warned=true;
     let w=format!("AGC at maximum gain; the input is still below target ({:.0} dBFS after {:+.1} dB, target {:.0} dBFS). الـAGC على أقصى مكسب والدخل لسه تحت الهدف.",input_gain.input_dbfs()+input_gain.db(),input_gain.db(),clear_mic::agc::TARGET_DBFS);
     boot(&w);jl.status_note(&w);status.lock().unwrap().push_str(&format!("\r\n{w}"));
    }
    // Two seconds of a silent model output, and only when the input was speech. A fan, an air conditioner
    // or a street makes the model return silence on noise-only frames: that is the model working, not the
    // voice being swallowed, so flat input raises no alarm and restarts nothing. Speech moves its frame
    // energy by several dB inside a second; stationary noise does not.
    if swallow_run>=200&&!swallow_gave_up{
     let spread=if pre_hist.len()<100{0.0}else{let lo=pre_hist.iter().cloned().fold(f64::INFINITY,f64::min);let hi=pre_hist.iter().cloned().fold(f64::NEG_INFINITY,f64::max);hi-lo};
     if spread<=6.0{
      // Stationary input. No alarm, no restart, and the counter starts again so this cannot repeat each second.
      swallow_run=0;
     }else{
     let stage=|f:&[f32;FRAME]|{let mut ss=0f64;for v in f.iter(){ss+=*v as f64**v as f64}db(ss,FRAME as f64)};
     let levels=format!("pre {:.0}, model {:.0}, post {:.0}, voice {:.0} dBFS, input spread {spread:.1} dB over two seconds",stage(&pre_frame),stage(&chain_frame),stage(&chain_out),stage(&out_frame));
     let action=match swallow_stage{
      // Speech went in and nothing came out of the model: restart it, twice at most in a session.
      Some(Stage::Model) if swallow_restarts<2=>{
       swallow_restarts+=1;
       jl.event(26,swallow_run as i64,"the model stage swallowed speech; restarting it");
       match factory.denoiser(){
        Ok(fresh)=>{processor=fresh;format!("AUDIO WAS NOT ARRIVING: the model returned silence for two seconds while speech was present ({levels}). The engine was restarted in place, restart {swallow_restarts} of 2. الصوت مش واصل، واتعملت إعادة تشغيل للمحرك.")},
        Err(e)=>{swallow_gave_up=true;model_bypassed=true;bypass_until=None;format!("AUDIO WAS NOT ARRIVING: the model returned silence for two seconds ({levels}) and could not be restarted ({e}). The microphone goes out with the hum filter only for the rest of the session. الصوت مش واصل.")}
       }
      }
      Some(Stage::Model)=>{
       // Two restarts already happened. One line, then silence: no retry loop, no repeating alarm.
       swallow_gave_up=true;model_bypassed=true;bypass_until=None;
       format!("AUDIO WAS NOT ARRIVING: the model returned silence again after two restarts ({levels}). The microphone goes out with the hum filter only for the rest of the session, and this line will not repeat. الصوت مش واصل.")
      }
      // A stage after the model took it: the model stays in the path, and the log names the stage instead.
      Some(Stage::Voice)=>format!("AUDIO WAS NOT ARRIVING: the voice stage returned silence while the model was working ({levels}). The model was not touched; turn the pitch changer off if this continues. الصوت مش واصل."),
      None=>format!("AUDIO WAS NOT ARRIVING: the microphone carries {in_db:.0} dBFS and the output was silent at {out_db:.0} dBFS for two seconds ({levels}). الصوت مش واصل."),
     };
     jl.note_trouble();boot(&action);jl.status_note(&action);
     let mut st=status.lock().unwrap();
     if !swallow_reported{swallow_reported=true;*st=format!("{action}\r\n{st}");}
     else if swallow_gave_up{
      // The alarm is already the first line of the status: replace it there instead of adding a second one.
      let rest=st.split_once("\r\n").map(|(_,r)|r.to_string()).unwrap_or_default();
      *st=format!("{action}\r\n{rest}");
     }
     drop(st);
     swallow_run=0;
     }
    }
    // The bypass is a window, not a decision: it ends by itself and the model is tried again.
    if let Some(until)=bypass_until{if Instant::now()>=until{bypass_until=None;model_bypassed=false;boot("model stage: bypass window ended, the model is back in the path");}}
    (in_ss,out_ss,sig_frames,frames_second)=(0.,0.,0,0);}
   report=Instant::now();}
 }
 Ok(())
}}

#[cfg(test)]mod tests{
 /// One window, one id per control. Two controls sharing an id make GetDlgItem answer for the first one, so a
 /// click on the second control is delivered as the first one's command: the tab walk then cannot close either.
 #[test]fn every_control_in_the_main_window_has_its_own_id(){
  // The tabs, the close button and the status box are one control each, shown on several pages, so they are
  // the only ids that may repeat. Any other id seen twice belongs to two different controls.
  let shared=[super::TAB_DEVICES,super::TAB_MUSIC,super::TAB_VOICE,super::CLOSE_SETTINGS,super::STATUS];
  let mut seen:Vec<i32>=Vec::new();
  for page in [super::Mode::Main,super::Mode::Devices,super::Mode::Music,super::Mode::Voice]{
   for &id in &super::tab_order(page){
    if shared.contains(&id){continue}
    assert!(!seen.contains(&id),"id {id} is used by two different controls in the main window, so GetDlgItem answers for the first one");
    seen.push(id);
   }
  }
 }
 /// Every control in the shared main-window order is reachable forward and backward.
 #[test]fn main_tab_order_is_reversible(){
  assert_eq!(super::MAIN_TAB_ORDER,&[super::SETTINGS,super::START,super::STOP,super::STATUS]);
  for page in [super::Mode::Main,super::Mode::Devices,super::Mode::Music,super::Mode::Voice]{
   let order=super::tab_order(page);let e=vec![true;order.len()];
   for &id in &order{
    let next=clear_mic::navigation::next_id(&order,&e,Some(id),false);
    assert!(next.is_some(),"a control is unreachable on {page:?}");
    assert_eq!(clear_mic::navigation::next_id(&order,&e,next,true),Some(id),"the walk must close on {page:?}");
   }
  }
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
