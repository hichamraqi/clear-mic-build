//! Voice changer page (v35). A child window over the main page, opened by the main window's
//! "Voice changer" button and closed with Esc or its Close button. Default is Off (your normal voice).
//! Nothing here opens audio: Apply only stores the choice in `State::voice`, and Start reads it.
//! Sections open on demand so the page stays uncrowded; the section buttons say "Open section:" /
//! "Close section:" so the state is spoken by a screen reader. Every control has a label and a Tab stop.
use super::{child,state,text,wide,ROUTE};
use clear_mic::transport::Route;
use clear_mic::voicepack::{Quality,Manifest,available_profiles,resolve_profile};
use std::mem::zeroed;
use std::ptr::{null,null_mut};
use std::sync::atomic::{AtomicBool,AtomicUsize,Ordering};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::{COLOR_WINDOW,HBRUSH};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{BST_CHECKED,BST_UNCHECKED};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const VP_TITLE:i32=160;
const SEC_VOICE:i32=140;const VP_LIST_L:i32=141;const VP_LIST:i32=142;
const SEC_MON:i32=143;const VP_MON_WARN:i32=144;const VP_MON_ON:i32=145;const VP_MON_DEV_L:i32=146;const VP_MON_DEV:i32=147;const VP_MON_GAIN_L:i32=148;const VP_MON_GAIN:i32=149;
const SEC_DET:i32=150;const VP_DETAILS_L:i32=151;const VP_DETAILS:i32=152;
const SEC_ADV:i32=153;const VP_ADV_TEXT:i32=154;const VP_MON_BUF_L:i32=155;const VP_MON_BUF:i32=156;
const VP_APPLY:i32=157;const VP_CLOSE:i32=158;const VP_STATUS:i32=159;
const VP_QUAL_L:i32=161;const VP_QUAL:i32=162;const VP_DENOISE:i32=163;
/// Tab and Shift+Tab cycle this list, in visual order; hidden or disabled controls are skipped.
pub const PAGE_ORDER:&[i32]=&[SEC_VOICE,VP_LIST,VP_QUAL,VP_DENOISE,SEC_MON,VP_MON_ON,VP_MON_DEV,VP_MON_GAIN,SEC_DET,VP_DETAILS,SEC_ADV,VP_MON_BUF,VP_APPLY,VP_CLOSE,VP_STATUS];
const MON_BUFS:[u32;3]=[100,200,400];

/// The applied voice changer settings. `folder` empty means Off. Read by Start; while a session runs
/// the page controls are disabled, so the choice cannot change mid-session (voicepack Selection rule 5).
#[derive(Clone)]
pub struct VoiceUi{pub folder:String,pub monitor_on:bool,pub monitor_device:Option<usize>,pub monitor_gain_pct:u32,pub monitor_buf_ms:u32,pub quality:Quality,
 /// "Denoise before voice change" (default on). The engine reads this at Start; the page only stores it.
 pub denoise:bool}
impl Default for VoiceUi{fn default()->Self{Self{folder:String::new(),monitor_on:false,monitor_device:None,monitor_gain_pct:50,monitor_buf_ms:200,quality:Quality::Full,denoise:true}}}

// UI-thread only, same rule as STATE in mod.rs: created, used and freed inside the message loop.
static PAGE:AtomicUsize=AtomicUsize::new(0);
static CLASS_DONE:AtomicBool=AtomicBool::new(false);
static OPEN_VOICE:AtomicBool=AtomicBool::new(true);
static OPEN_MON:AtomicBool=AtomicBool::new(false);
static OPEN_DET:AtomicBool=AtomicBool::new(false);
static OPEN_ADV:AtomicBool=AtomicBool::new(false);

fn page()->HWND{PAGE.load(Ordering::Relaxed) as HWND}
pub fn handles(id:i32)->bool{(140..=162).contains(&id)}
pub fn is_open()->bool{let h=page();!h.is_null()&&unsafe{IsWindowVisible(h)}!=0}

fn status(page:HWND,msg:&str){unsafe{SetWindowTextW(GetDlgItem(page,VP_STATUS),wide(msg).as_ptr());}super::announce::speak(msg);}
fn beep(){unsafe{windows_sys::Win32::System::Diagnostics::Debug::MessageBeep(MB_ICONERROR);}}

/// Bounded reader of one file inside a pack folder under %LOCALAPPDATA%\ClearMic\voices. Never follows symlinks.
pub(super) fn pack_read(folder:&str,path:&str)->Option<Vec<u8>>{
 let root=std::env::var_os("LOCALAPPDATA").map(|l|std::path::PathBuf::from(l).join("ClearMic").join("voices"))?;
 let p=root.join(folder).join(path);
 let m=std::fs::symlink_metadata(&p).ok()?;
 if !m.is_file(){return None}
 let f=std::fs::File::open(&p).ok()?;
 clear_mic::bounded_read::read(f,512*1024*1024).ok()
}

/// First non-empty line of a pack text file, cut to 80 characters, for list items and details.
fn first_line(folder:&str,path:&str,cap:usize)->String{
 match pack_read(folder,path){
  Some(b)=>{let s=String::from_utf8_lossy(&b);let line=s.lines().map(str::trim).find(|l|!l.is_empty()).unwrap_or("");line.chars().take(cap).collect()}
  None=>"not found".into(),
 }
}

/// Pure choice logic for the Quality / speed control (tested without Windows).
/// `packs` are the parsed manifests by folder. Given the folder currently selected in the list:
/// the profile that folder is, and which profiles the same voice offers.
pub fn profile_of(packs:&[(String,Manifest)],folder:&str)->Option<(Quality,Vec<Quality>)>{
 let m=&packs.iter().find(|(f,_)|f==folder)?.1;
 if m.group.is_empty(){return None}
 Some((m.profile,available_profiles(packs,&m.group)))
}
/// Folder to select when the user picks `q` for the voice of `folder`. No silent fallback: an error is announced.
pub fn folder_for(packs:&[(String,Manifest)],folder:&str,q:Quality)->Result<String,String>{
 let m=&packs.iter().find(|(f,_)|f==folder).ok_or("choose a voice first")?.1;
 resolve_profile(packs,&m.group,q).map(|s|s.to_string())
}
fn quality_index(q:Quality)->usize{match q{Quality::Full=>0,Quality::Fast=>1}}
fn quality_from_index(i:isize)->Quality{if i==1{Quality::Fast}else{Quality::Full}}

/// Valid packs (parsed manifests) for the current list, by folder.
fn load_packs(choices:&[clear_mic::voicepack::Choice])->Vec<(String,Manifest)>{
 choices.iter().filter(|c|c.usable&&!c.folder.is_empty()).filter_map(|c|{
  let b=pack_read(&c.folder,"pack.json")?;
  clear_mic::voicepack::parse_manifest(&String::from_utf8_lossy(&b)).ok().map(|m|(c.folder.clone(),m))
 }).collect()
}

/// Show the profile of the selected list entry in the Quality / speed box and enable it only when the voice offers both.
unsafe fn update_quality(page:HWND){
 let s=state();let sel=SendMessageW(GetDlgItem(page,VP_LIST),LB_GETCURSEL,0,0);
 let q=GetDlgItem(page,VP_QUAL);
 let folder=s.voices.get(sel.max(0) as usize).map(|v|v.folder.clone()).unwrap_or_default();
 let packs=load_packs(&s.voices);
 let info=if folder.is_empty(){None}else{profile_of(&packs,&folder)};
 match info{
  Some((cur,avail))=>{SendMessageW(q,CB_SETCURSEL,quality_index(cur),0);EnableWindow(q,(s.worker.is_none()&&avail.len()>1) as i32);}
  None=>{SendMessageW(q,CB_SETCURSEL,quality_index(Quality::Full),0);EnableWindow(q,0);}
 }
}

unsafe fn fill_quality(page:HWND){
 let q=GetDlgItem(page,VP_QUAL);
 if SendMessageW(q,CB_GETCOUNT,0,0)<=0{for x in [Quality::Full,Quality::Fast]{SendMessageW(q,CB_ADDSTRING,0,wide(x.label()).as_ptr() as isize);}}
}

/// The user changed Quality / speed: select the same voice's matching pack, or say it is not installed (no fallback).
unsafe fn quality_changed(page:HWND){
 let s=state();let list=GetDlgItem(page,VP_LIST);
 let sel=SendMessageW(list,LB_GETCURSEL,0,0);
 let folder=s.voices.get(sel.max(0) as usize).map(|v|v.folder.clone()).unwrap_or_default();
 let want=quality_from_index(SendMessageW(GetDlgItem(page,VP_QUAL),CB_GETCURSEL,0,0));
 let packs=load_packs(&s.voices);
 match folder_for(&packs,&folder,want){
  Ok(f)=>{
   if let Some(i)=s.voices.iter().position(|v|v.folder==f){SendMessageW(list,LB_SETCURSEL,i,0);}
   update_details(page);update_quality(page);
   status(page,&format!("{}. Press Apply to keep it for the next Start.",want.label()));
  }
  Err(e)=>{update_quality(page);status(page,&format!("Not changed: {e}."));beep();}
 }
}

unsafe fn fill_list(page:HWND){
 let s=state();
 let mut folders=Vec::new();
 if let Some(root)=std::env::var_os("LOCALAPPDATA").map(|l|std::path::PathBuf::from(l).join("ClearMic").join("voices")){
  if let Ok(rd)=std::fs::read_dir(root){for e in rd.flatten().take(64){if e.file_type().is_ok_and(|t|t.is_dir()&&!t.is_symlink()){if let Some(n)=e.file_name().to_str(){folders.push(n.to_string());}}}}
 }
 s.voices=clear_mic::voicepack::build_choices(&folders,&mut |f,p|pack_read(f,p));
 for c in s.voices.iter_mut(){c.label=clear_mic::voice_label::display_label(&c.folder,&c.label);}
 let list=GetDlgItem(page,VP_LIST);
 SendMessageW(list,LB_RESETCONTENT,0,0);
 for v in &s.voices{
  let item=if v.folder.is_empty(){v.label.clone()}else{format!("{} | licence: {}",v.label,first_line(&v.folder,"LICENSES.txt",80))};
  SendMessageW(list,LB_ADDSTRING,0,wide(&item).as_ptr() as isize);
 }
 let current=s.voices.iter().position(|v|!v.folder.is_empty()&&v.folder==s.voice.folder).unwrap_or(0);
 SendMessageW(list,LB_SETCURSEL,current,0);
}

unsafe fn fill_monitor_devices(page:HWND){
 let s=state();let c=GetDlgItem(page,VP_MON_DEV);
 SendMessageW(c,CB_RESETCONTENT,0,0);
 SendMessageW(c,CB_ADDSTRING,0,wide("Off: no self-monitor").as_ptr() as isize);
 for n in &s.outputs{SendMessageW(c,CB_ADDSTRING,0,wide(n).as_ptr() as isize);}
 SendMessageW(c,CB_SETCURSEL,s.voice.monitor_device.map(|i|i+1).unwrap_or(0),0);
 let gain=GetDlgItem(page,VP_MON_GAIN);
 if SendMessageW(gain,CB_GETCOUNT,0,0)<=0{for p in (0..=100).step_by(10){SendMessageW(gain,CB_ADDSTRING,0,wide(&format!("{p} percent")).as_ptr() as isize);}}
 SendMessageW(gain,CB_SETCURSEL,(s.voice.monitor_gain_pct/10) as usize,0);
 let buf=GetDlgItem(page,VP_MON_BUF);
 if SendMessageW(buf,CB_GETCOUNT,0,0)<=0{for (i,ms) in MON_BUFS.iter().enumerate(){let label=if i==1{format!("{ms} ms (default)")}else{format!("{ms} ms")};SendMessageW(buf,CB_ADDSTRING,0,wide(&label).as_ptr() as isize);}}
 SendMessageW(buf,CB_SETCURSEL,MON_BUFS.iter().position(|&m|m==s.voice.monitor_buf_ms).unwrap_or(1),0);
}

/// Details and licence text for the selected list entry, so the choice is never blind.
unsafe fn update_details(page:HWND){
 let s=state();let sel=SendMessageW(GetDlgItem(page,VP_LIST),LB_GETCURSEL,0,0);
 let body=match s.voices.get(sel.max(0) as usize){
  None=>"No voice selected.".into(),
  Some(v) if v.folder.is_empty()=>"Off: your normal voice. The voice changer changes nothing and the audio path stays bit-identical to the plain build.".into(),
  Some(v)=>{
   let licences=first_line_block(&v.folder,"LICENSES.txt",1500);
   let consent=first_line_block(&v.folder,"CONSENT.txt",800);
   format!("{}\r\nFolder: {}\r\n\r\nLICENSES.txt:\r\n{licences}\r\n\r\nCONSENT.txt:\r\n{consent}",v.label,v.folder)
  }
 };
 SetWindowTextW(GetDlgItem(page,VP_DETAILS),wide(&body).as_ptr());
}
fn first_line_block(folder:&str,path:&str,cap:usize)->String{
 match pack_read(folder,path){Some(b)=>String::from_utf8_lossy(&b).chars().take(cap).collect(),None=>"not found; the pack should have been refused".into()}
}

/// Monitor controls make sense only with a real voice chosen; with Off they are disabled.
unsafe fn update_monitor_state(page:HWND){
 let s=state();
 let running=s.worker.is_some();
 let sel=SendMessageW(GetDlgItem(page,VP_LIST),LB_GETCURSEL,0,0);
 let voice_chosen=sel>0;
 let on=voice_chosen&&SendMessageW(GetDlgItem(page,VP_MON_ON),BM_GETCHECK,0,0)==BST_CHECKED as isize;
 EnableWindow(GetDlgItem(page,VP_MON_ON),(!running&&voice_chosen) as i32);
 for id in [VP_MON_DEV,VP_MON_GAIN,VP_MON_BUF]{EnableWindow(GetDlgItem(page,id),(!running&&on) as i32);}
 // Only config-changing controls lock while a session runs; sections and details stay browsable.
 for id in [VP_LIST,VP_APPLY,VP_DENOISE]{EnableWindow(GetDlgItem(page,id),(!running) as i32);}
 update_quality(page);
 repair_focus(page);
}

/// Never leave focus on a hidden or disabled control: NVDA would lose the cursor.
unsafe fn repair_focus(page:HWND){
 let f=GetFocus();
 let bad=f.is_null()||IsWindowEnabled(f)==0||IsWindowVisible(f)==0;
 if !bad{return}
 for &id in PAGE_ORDER{let h=GetDlgItem(page,id);if !h.is_null()&&IsWindowEnabled(h)!=0&&IsWindowVisible(h)!=0{SetFocus(h);return}}
}

fn place(page:HWND,id:i32,y:&mut i32,h:i32,w:i32,visible:bool){
 unsafe{
  let c=GetDlgItem(page,id);
  ShowWindow(c,if visible{SW_SHOW}else{SW_HIDE});
  if visible{SetWindowPos(c,null_mut(),12,*y,w,h,SWP_NOZORDER);*y+=h+4;}
 }
}

/// Stack the sections top to bottom; closed sections hide their controls and take only the header line.
unsafe fn layout(page:HWND){
 let mut r:RECT=zeroed();GetClientRect(page,&mut r);let w=(r.right-24).max(200);
 let voice_open=OPEN_VOICE.load(Ordering::Relaxed);let mon_open=OPEN_MON.load(Ordering::Relaxed);
 let det_open=OPEN_DET.load(Ordering::Relaxed);let adv_open=OPEN_ADV.load(Ordering::Relaxed);
 let head=|name:&str,open:bool|format!("{} section: {name}",if open{"Close"}else{"Open"});
 SetWindowTextW(GetDlgItem(page,SEC_VOICE),wide(&head("&Choose a voice",voice_open)).as_ptr());
 SetWindowTextW(GetDlgItem(page,SEC_MON),wide(&head("&Self-monitoring (headphones only)",mon_open)).as_ptr());
 SetWindowTextW(GetDlgItem(page,SEC_DET),wide(&head("Voice &details and licence",det_open)).as_ptr());
 SetWindowTextW(GetDlgItem(page,SEC_ADV),wide(&head("&Advanced",adv_open)).as_ptr());
 let mut y=36;
 place(page,SEC_VOICE,&mut y,24,w,true);
 place(page,VP_LIST_L,&mut y,18,w,voice_open);
 place(page,VP_LIST,&mut y,110,w,voice_open);
 place(page,VP_QUAL_L,&mut y,18,w,voice_open);
 place(page,VP_QUAL,&mut y,100,360.min(w),voice_open);
 place(page,VP_DENOISE,&mut y,24,w,voice_open);
 y+=4;
 place(page,SEC_MON,&mut y,24,w,true);
 place(page,VP_MON_WARN,&mut y,44,w,mon_open);
 place(page,VP_MON_ON,&mut y,22,w,mon_open);
 place(page,VP_MON_DEV_L,&mut y,18,w,mon_open);
 place(page,VP_MON_DEV,&mut y,140,w,mon_open);
 place(page,VP_MON_GAIN_L,&mut y,18,w,mon_open);
 place(page,VP_MON_GAIN,&mut y,140,220,mon_open);
 y+=4;
 place(page,SEC_DET,&mut y,24,w,true);
 place(page,VP_DETAILS_L,&mut y,18,w,det_open);
 place(page,VP_DETAILS,&mut y,100,w,det_open);
 y+=4;
 place(page,SEC_ADV,&mut y,24,w,true);
 place(page,VP_ADV_TEXT,&mut y,58,w,adv_open);
 place(page,VP_MON_BUF_L,&mut y,18,w,adv_open);
 place(page,VP_MON_BUF,&mut y,140,220,adv_open);
 y+=6;
 place(page,VP_APPLY,&mut y,30,150,true);
 let c=GetDlgItem(page,VP_CLOSE);SetWindowPos(c,null_mut(),170,y-34,150,30,SWP_NOZORDER);
 place(page,VP_STATUS,&mut y,46,w,true);
}

pub unsafe fn open(main:HWND){
 let mut p=page();
 if p.is_null(){
  if !CLASS_DONE.swap(true,Ordering::Relaxed){
   let inst=GetModuleHandleW(null_mut());let class=wide("ClearMicVoicePage");
   let wc=WNDCLASSW{lpfnWndProc:Some(page_proc),hInstance:inst,lpszClassName:class.as_ptr(),hbrBackground:(COLOR_WINDOW+1) as HBRUSH,..zeroed()};
   RegisterClassW(&wc);
  }
  let inst=GetModuleHandleW(null_mut());
  p=CreateWindowExW(0,wide("ClearMicVoicePage").as_ptr(),wide("Voice changer").as_ptr(),WS_CHILD,0,0,10,10,main,null_mut(),inst,null());
  if p.is_null(){CLASS_DONE.store(false,Ordering::Relaxed);return}
  PAGE.store(p as usize,Ordering::Relaxed);
 }
 fill_list(p);fill_quality(p);fill_monitor_devices(p);update_details(p);
 let s=state();let on=s.voice.monitor_on&&s.voice.monitor_device.is_some();
 SendMessageW(GetDlgItem(p,VP_MON_ON),BM_SETCHECK,(if on{BST_CHECKED}else{BST_UNCHECKED}) as usize,0);
 SendMessageW(GetDlgItem(p,VP_DENOISE),BM_SETCHECK,(if s.voice.denoise{BST_CHECKED}else{BST_UNCHECKED}) as usize,0);
 update_monitor_state(p);
 if s.worker.is_some(){status(p,"A session is running. Stop it to change the voice. Esc closes this page.");}else{status(p,"Nothing applied yet on this visit. Enter on Apply keeps your choice for the next Start.");}
 let mut r:RECT=zeroed();GetClientRect(main,&mut r);
 SetWindowPos(p,null_mut(),0,0,r.right,r.bottom,SWP_NOZORDER|SWP_SHOWWINDOW);
 layout(p);
 SetFocus(GetDlgItem(p,SEC_VOICE));
}

pub unsafe fn close(main:HWND){
 let p=page();if !p.is_null(){ShowWindow(p,SW_HIDE);}
 let v=GetDlgItem(main,super::VOICE);
 if IsWindowEnabled(v)!=0{SetFocus(v);}
 else{let running=state().worker.is_some();SetFocus(GetDlgItem(main,if running{super::STOP}else{super::START}));}
}

unsafe fn toggle(main:HWND,flag:&AtomicBool,section_first:i32){
 let now=!flag.load(Ordering::Relaxed);flag.store(now,Ordering::Relaxed);
 let p=page();
 layout(p);
 // Closing a section while focus is inside it moves focus to its header, so focus is never on a hidden control.
 if !now{let f=GetFocus();if !f.is_null()&&(IsWindowVisible(f)==0||IsWindowEnabled(f)==0){SetFocus(GetDlgItem(p,section_first));}}
 // Announce the new state: focus stays on the button, whose text carries "Open/Close section:",
 // but a screen reader does not re-read it on its own (checklist V3).
 let mut b=[0u16;128];let n=GetWindowTextW(GetDlgItem(p,section_first),b.as_mut_ptr(),b.len() as i32);if n>0{super::announce::speak(&String::from_utf16_lossy(&b[..n as usize]));}
 let _=main;
}

unsafe fn apply(main:HWND){
 let p=page();let s=state();
 let sel=SendMessageW(GetDlgItem(p,VP_LIST),LB_GETCURSEL,0,0);
 let Some(choice)=s.voices.get(sel.max(0) as usize).cloned() else{status(p,"Choose a voice from the list first. The first entry keeps your normal voice.");beep();return};
 let monitor_wanted=SendMessageW(GetDlgItem(p,VP_MON_ON),BM_GETCHECK,0,0)==BST_CHECKED as isize;
 if choice.folder.is_empty(){
  if monitor_wanted{status(p,"Monitoring plays the converted voice only. Choose a voice first, or turn monitoring off.");beep();return}
  s.voice=VoiceUi::default();
  status(p,"Applied: voice changer is Off. Your normal voice is used; the audio path is unchanged.");
  return
 }
 if !choice.usable{status(p,&format!("This voice pack was refused: {}. Choose Off or another pack.",choice.label));beep();return}
 let packs=load_packs(&s.voices);
 let quality=profile_of(&packs,&choice.folder).map(|(q,_)|q).unwrap_or_default();
 let denoise=SendMessageW(GetDlgItem(p,VP_DENOISE),BM_GETCHECK,0,0)==BST_CHECKED as isize;
 let mut cfg=VoiceUi{folder:choice.folder.clone(),quality,denoise,..VoiceUi::default()};
 if monitor_wanted{
  let dev=SendMessageW(GetDlgItem(p,VP_MON_DEV),CB_GETCURSEL,0,0);
  if dev<=0{status(p,"Monitoring is on but no headphones are chosen. Choose the headphones device, or turn monitoring off.");beep();return}
  let Some(name)=s.outputs.get((dev-1) as usize).cloned() else{status(p,"The headphones list changed. Close and reopen this page.");beep();return};
  if clear_mic::music::looks_like_cable(&name){status(p,"The monitor device looks like a virtual cable. That can feed the converted voice back into the call. Choose your real headphones.");beep();return}
  if let Some(route)=Route::from_selection(SendMessageW(GetDlgItem(main,ROUTE),CB_GETCURSEL,0,0)){
   if route.accepts_render_label(&name){status(p,"The monitor device is the call route itself. That would feed the converted voice back. Choose your real headphones.");beep();return}
  }
  cfg.monitor_on=true;cfg.monitor_device=Some((dev-1) as usize);
  cfg.monitor_gain_pct=(SendMessageW(GetDlgItem(p,VP_MON_GAIN),CB_GETCURSEL,0,0).clamp(0,10) as u32)*10;
  cfg.monitor_buf_ms=MON_BUFS[SendMessageW(GetDlgItem(p,VP_MON_BUF),CB_GETCURSEL,0,0).clamp(0,2) as usize];
 }
 let monitor_note=if cfg.monitor_on{format!(" Monitor: {} percent into {}, buffer {} ms.",cfg.monitor_gain_pct,s.outputs[cfg.monitor_device.unwrap()],cfg.monitor_buf_ms)}else{" Monitor: off.".into()};
 s.voice=cfg;
 status(p,&format!("Applied: {}. Denoise before voice change: {}.{monitor_note} Kept for the next Start; nothing is playing yet.",choice.label,if denoise{"on"}else{"off"}));
}

pub unsafe fn command(main:HWND,id:i32,notify:u16){
 match id{
  SEC_VOICE=>toggle(main,&OPEN_VOICE,SEC_VOICE),
  SEC_MON=>toggle(main,&OPEN_MON,SEC_MON),
  SEC_DET=>toggle(main,&OPEN_DET,SEC_DET),
  SEC_ADV=>toggle(main,&OPEN_ADV,SEC_ADV),
  VP_LIST=>{if notify as u32==LBN_SELCHANGE{update_details(page());update_monitor_state(page());}}
  VP_QUAL=>{if notify as u32==CBN_SELCHANGE{quality_changed(page());}}
  VP_MON_ON=>update_monitor_state(page()),
  VP_APPLY=>apply(main),
  VP_CLOSE=>close(main),
  _=>{}
 }
}

/// Tab, Shift+Tab, Enter and Esc on the page. Called from the main window keyboard hook when the page is open.
pub unsafe fn keyboard(main:HWND,m:&MSG)->bool{
 if m.message!=WM_KEYDOWN{return false}
 if m.wParam==VK_ESCAPE as usize{close(main);return true}
 let focus=GetFocus();if focus.is_null(){return false}
 let p=page();if p.is_null(){return false}
 if m.wParam==VK_TAB as usize{
  let enabled:Vec<bool>=PAGE_ORDER.iter().map(|&id|{let h=GetDlgItem(p,id);!h.is_null()&&IsWindowEnabled(h)!=0&&IsWindowVisible(h)!=0}).collect();
  if let Some(id)=clear_mic::navigation::next_id(PAGE_ORDER,&enabled,Some(GetDlgCtrlID(focus)),GetKeyState(VK_SHIFT as i32)<0){SetFocus(GetDlgItem(p,id));SendMessageW(main,WM_UPDATEUISTATE,(1usize<<16)|2,0);}
  return true
 }
 if m.wParam==VK_RETURN as usize{
  if m.lParam&(1isize<<30)!=0{return true}
  let mut class=[0u16;32];GetClassNameW(focus,class.as_mut_ptr(),32);
  if text(&class)=="Button"&&IsWindowEnabled(focus)!=0{SendMessageW(focus,BM_CLICK,0,0);}
  else if text(&class)=="ComboBox"{SendMessageW(focus,CB_SHOWDROPDOWN,0,0);}
  return true
 }
 false
}

unsafe extern "system" fn page_proc(hwnd:HWND,msg:u32,w:WPARAM,_l:LPARAM)->LRESULT{match msg{
 // Child controls of this page send WM_COMMAND to the page, not to main. Forward it, or Apply, the list, Quality and Close do nothing.
 WM_COMMAND=>{command(GetParent(hwnd),(w&0xffff) as i32,((w>>16)&0xffff) as u16);0}
 WM_CREATE=>{
  child(hwnd,"STATIC","Voice changer. Default is Off: your normal voice. Esc closes this page.",VP_TITLE,12,10,560,20,0);
  child(hwnd,"BUTTON","",SEC_VOICE,0,0,10,10,WS_TABSTOP);
  child(hwnd,"STATIC","Voice &list (the first entry keeps your normal voice):",VP_LIST_L,0,0,10,10,0);
  child(hwnd,"LISTBOX","",VP_LIST,0,0,10,10,WS_TABSTOP|WS_BORDER|(LBS_NOTIFY|LBS_NOINTEGRALHEIGHT) as u32|WS_VSCROLL);
  child(hwnd,"STATIC","&Quality / speed for this voice (Quality is the original full precision and slower; Speed is faster with slightly lower quality):",VP_QUAL_L,0,0,10,10,0);
  child(hwnd,"COMBOBOX","",VP_QUAL,0,0,10,10,WS_TABSTOP|CBS_DROPDOWNLIST as u32|WS_VSCROLL);
  child(hwnd,"BUTTON","Denoise &before voice change (on by default)",VP_DENOISE,0,0,10,10,WS_TABSTOP|BS_AUTOCHECKBOX as u32);
  SendMessageW(GetDlgItem(hwnd,VP_DENOISE),BM_SETCHECK,BST_CHECKED as usize,0);
  child(hwnd,"BUTTON","",SEC_MON,0,0,10,10,WS_TABSTOP);
  child(hwnd,"STATIC","Headphones required. Never choose speakers: the converted voice would feed back into the microphone. The monitor goes only to the chosen headphones, never to the call.",VP_MON_WARN,0,0,10,10,0);
  child(hwnd,"BUTTON","&Hear my converted voice in my headphones (off by default)",VP_MON_ON,0,0,10,10,WS_TABSTOP|BS_AUTOCHECKBOX as u32);
  child(hwnd,"STATIC","Headphones &device for the monitor:",VP_MON_DEV_L,0,0,10,10,0);
  child(hwnd,"COMBOBOX","",VP_MON_DEV,0,0,10,10,WS_TABSTOP|CBS_DROPDOWNLIST as u32|WS_VSCROLL);
  child(hwnd,"STATIC","Monitor &volume:",VP_MON_GAIN_L,0,0,10,10,0);
  child(hwnd,"COMBOBOX","",VP_MON_GAIN,0,0,10,10,WS_TABSTOP|CBS_DROPDOWNLIST as u32|WS_VSCROLL);
  child(hwnd,"BUTTON","",SEC_DET,0,0,10,10,WS_TABSTOP);
  child(hwnd,"STATIC","Details of the selected voice (read-only):",VP_DETAILS_L,0,0,10,10,0);
  child(hwnd,"EDIT","",VP_DETAILS,0,0,10,10,WS_TABSTOP|WS_BORDER|ES_MULTILINE as u32|ES_READONLY as u32|ES_AUTOVSCROLL as u32|WS_VSCROLL);
  child(hwnd,"BUTTON","",SEC_ADV,0,0,10,10,WS_TABSTOP);
  child(hwnd,"STATIC","Conversion must keep up with real time. If it falls behind, the session stops with a message; the raw microphone is never used instead. Voice packs are verified (hashes, licence and consent files) before they can be chosen. If this version has no conversion engine built in, Start refuses a chosen voice and says so.",VP_ADV_TEXT,0,0,10,10,0);
  child(hwnd,"STATIC","Monitor &buffer:",VP_MON_BUF_L,0,0,10,10,0);
  child(hwnd,"COMBOBOX","",VP_MON_BUF,0,0,10,10,WS_TABSTOP|CBS_DROPDOWNLIST as u32|WS_VSCROLL);
  child(hwnd,"BUTTON","&Apply",VP_APPLY,0,0,10,10,WS_TABSTOP|BS_DEFPUSHBUTTON as u32);
  child(hwnd,"BUTTON","&Close (Esc)",VP_CLOSE,0,0,10,10,WS_TABSTOP);
  child(hwnd,"EDIT","",VP_STATUS,0,0,10,10,WS_TABSTOP|WS_BORDER|ES_MULTILINE as u32|ES_READONLY as u32|ES_AUTOVSCROLL as u32);
  0},
 _=>DefWindowProcW(hwnd,msg,w,_l)}}

#[cfg(test)]mod tests{
 use super::*;
 fn mk(group:&str,q:&str)->Manifest{
  let h="0".repeat(64);
  let t=format!(r#"{{"format":0,"name":"V","model_id":"x","sample_rate":16000,"chunk_ms":160,"files":[{{"path":"m.onnx","sha256":"{h}"}}],"languages_tested":["en"],"licence_confirmed":true{g},"profile":"{q}"}}"#,g=if group.is_empty(){String::new()}else{format!(",\"group\":\"{group}\"")});
  clear_mic::voicepack::parse_manifest(&t).unwrap()
 }
 #[test]fn quality_choice_switches_pack_and_never_falls_back(){
  let packs=vec![("v-full".to_string(),mk("V","full")),("v-fast".to_string(),mk("V","fast")),("w-full".to_string(),mk("W","full")),("solo".to_string(),mk("","full"))];
  assert_eq!(folder_for(&packs,"v-full",Quality::Fast).unwrap(),"v-fast");
  assert_eq!(folder_for(&packs,"v-fast",Quality::Full).unwrap(),"v-full");
  let e=folder_for(&packs,"w-full",Quality::Fast).unwrap_err();assert!(e.contains("Speed"),"{e}");
  assert!(folder_for(&packs,"solo",Quality::Fast).is_err());
  assert!(folder_for(&packs,"missing",Quality::Fast).is_err());
  let (cur,avail)=profile_of(&packs,"v-fast").unwrap();assert_eq!(cur,Quality::Fast);assert_eq!(avail.len(),2);
  assert_eq!(profile_of(&packs,"w-full").unwrap().1,vec![Quality::Full]);
  assert!(profile_of(&packs,"solo").is_none());
 }
 #[test]fn quality_combo_index_roundtrip_and_default_is_full(){
  for q in [Quality::Full,Quality::Fast]{assert_eq!(quality_from_index(quality_index(q) as isize),q);}
  assert_eq!(VoiceUi::default().quality,Quality::Full);
  assert_eq!(quality_from_index(-1),Quality::Full);
 }
}
