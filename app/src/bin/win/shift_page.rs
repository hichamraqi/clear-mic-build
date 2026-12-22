//! Pitch voice changer page (Light and Full). A child window over the main page, opened by the main
//! window's "Change my voice pitch" button, closed with Esc or Close. Default is Off: your normal voice.
//! Nothing here opens audio. The page stores three numbers (clear_mic::shift_params), keeps them in settings,
//! and Start reads `current()`. Pitch is a standard drop-down list (Up/Down arrows change the value, NVDA reads
//! the selected entry); every change is also spoken as text with its unit, English then Arabic.
//! The formant list exists in code but is hidden until the real stage verifies it (see docs/voice-shift-ui-spec.md).
use super::{child,state,wide,announce};
use clear_mic::shift_params::*;
use std::mem::zeroed;
use std::ptr::{null,null_mut};
use std::sync::{Mutex,atomic::{AtomicBool,AtomicUsize,Ordering}};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::{COLOR_WINDOW,HBRUSH};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const SP_TITLE:i32=170;const SP_ON:i32=171;const SP_PITCH_L:i32=172;const SP_PITCH:i32=173;
const SP_FORM_L:i32=175;const SP_FORM:i32=176;const SP_RESET:i32=178;const SP_CLOSE:i32=179;const SP_STATUS:i32=180;
/// Tab order, visual order. Used by keyboard() and by the tab-order test.
pub const PAGE_ORDER:&[i32]=&[SP_ON,SP_PITCH,SP_RESET,SP_CLOSE,SP_STATUS];

static PAGE:AtomicUsize=AtomicUsize::new(0);
static CLASS_DONE:AtomicBool=AtomicBool::new(false);
static SHIFT:Mutex<ShiftUi>=Mutex::new(ShiftUi{on:false,pitch_semitones:0,formant_pct:0});

/// What Start should use. Neutral and off until the user turns it on.
pub fn current()->ShiftUi{*SHIFT.lock().unwrap()}
/// Called when the remembered choices are put back at launch.
pub fn load(on:bool,pitch:i32,formant:i32){let c=ShiftUi::new(on,pitch,formant);*SHIFT.lock().unwrap()=c;unsafe{super::pitch_changed(c.pitch_semitones)};}
fn page()->HWND{PAGE.load(Ordering::Relaxed) as HWND}
pub fn is_open()->bool{let h=page();!h.is_null()&&unsafe{IsWindowVisible(h)}!=0}
fn status(p:HWND,msg:&str){unsafe{SetWindowTextW(GetDlgItem(p,SP_STATUS),wide(msg).as_ptr());}announce::speak(msg);}
fn save(){let c=current();let mut s=super::settings_load().unwrap_or_default();s.shift_on=c.on;s.pitch_semitones=c.pitch_semitones;s.formant_pct=c.formant_pct;super::settings_save(&s);}

unsafe fn combo(p:HWND,id:i32)->HWND{GetDlgItem(p,id)}
unsafe fn read_lists(p:HWND)->(i32,i32){
 (pos_to_pitch(SendMessageW(combo(p,SP_PITCH),CB_GETCURSEL,0,0).max(0) as i32),pos_to_formant(SendMessageW(combo(p,SP_FORM),CB_GETCURSEL,0,0).max(0) as i32))
}
unsafe fn fill(p:HWND){
 let (a,b)=(combo(p,SP_PITCH),combo(p,SP_FORM));
 if SendMessageW(a,CB_GETCOUNT,0,0)<=0{for i in 0..=PITCH_SLIDER_MAX{SendMessageW(a,CB_ADDSTRING,0,wide(&pitch_item_text(pos_to_pitch(i))).as_ptr() as isize);}}
 if SendMessageW(b,CB_GETCOUNT,0,0)<=0{for i in 0..=FORMANT_SLIDER_MAX{SendMessageW(b,CB_ADDSTRING,0,wide(&formant_item_text(pos_to_formant(i))).as_ptr() as isize);}}
}
unsafe fn select_current(p:HWND){
 let c=current();
 SendMessageW(combo(p,SP_PITCH),CB_SETCURSEL,pitch_to_pos(c.pitch_semitones) as usize,0);
 SendMessageW(combo(p,SP_FORM),CB_SETCURSEL,formant_to_pos(c.formant_pct) as usize,0);
}
unsafe fn enable_state(p:HWND){
 let running=state().worker.is_some();
 for id in [SP_ON,SP_PITCH,SP_FORM,SP_RESET]{EnableWindow(GetDlgItem(p,id),(!running) as i32);}
 repair_focus(p);
}
/// Focus must never sit on a disabled or hidden control: move it to the first usable stop.
unsafe fn repair_focus(p:HWND){
 let f=GetFocus();
 if !(f.is_null()||IsWindowEnabled(f)==0||IsWindowVisible(f)==0){return}
 for &id in PAGE_ORDER{let h=GetDlgItem(p,id);if !h.is_null()&&IsWindowEnabled(h)!=0&&IsWindowVisible(h)!=0{SetFocus(h);return}}
}

pub unsafe fn open(main:HWND){
 let mut p=page();
 if p.is_null(){
    if !CLASS_DONE.swap(true,Ordering::Relaxed){
   let inst=GetModuleHandleW(null_mut());let class=wide("ClearMicShiftPage");
   let wc=WNDCLASSW{lpfnWndProc:Some(page_proc),hInstance:inst,lpszClassName:class.as_ptr(),hbrBackground:(COLOR_WINDOW+1) as HBRUSH,..zeroed()};
   RegisterClassW(&wc);
  }
  let inst=GetModuleHandleW(null_mut());
  p=CreateWindowExW(0,wide("ClearMicShiftPage").as_ptr(),wide("مغيّر درجة الصوت - Pitch changer").as_ptr(),WS_CHILD,0,0,10,10,main,null_mut(),inst,null());
  if p.is_null(){CLASS_DONE.store(false,Ordering::Relaxed);return}
  PAGE.store(p as usize,Ordering::Relaxed);
 }
 let c=current();
 SendMessageW(GetDlgItem(p,SP_ON),BM_SETCHECK,(if c.on{BST_CHECKED}else{BST_UNCHECKED}) as usize,0);
 fill(p);select_current(p);enable_state(p);
 if state().worker.is_some(){status(p,"الجلسة شغّالة. أوقفها لتغيير الصوت. زر Esc يغلق هذه الصفحة. (a session is running; stop it to change the voice)");}
 else{status(p,"صفحة درجة الصوت. الإيقاف يعني صوتك الطبيعي. التغييرات محفوظة للبدء القادم. زر Esc يغلق هذه الصفحة. (pitch page)");}
 let mut r:RECT=zeroed();GetClientRect(main,&mut r);
 SetWindowPos(p,null_mut(),0,0,r.right,r.bottom,SWP_NOZORDER|SWP_SHOWWINDOW);
 layout(p);
 SetFocus(GetDlgItem(p,SP_ON));repair_focus(p);
}
pub unsafe fn close(main:HWND){
 let p=page();if !p.is_null(){ShowWindow(p,SW_HIDE);}
 let b=GetDlgItem(main,super::SHIFT);
 if IsWindowEnabled(b)!=0{SetFocus(b);}else{SetFocus(GetDlgItem(main,if state().worker.is_some(){super::STOP}else{super::START}));}
}
unsafe fn layout(p:HWND){
 let mut r:RECT=zeroed();GetClientRect(p,&mut r);let w=(r.right-24).max(200);
 let mut y=10;
 for (id,h) in [(SP_TITLE,40),(SP_ON,44),(SP_PITCH_L,36),(SP_PITCH,200),(SP_FORM_L,36),(SP_FORM,200),(SP_RESET,30),(SP_CLOSE,30),(SP_STATUS,90)]{
  let c=GetDlgItem(p,id);let width=if id==SP_RESET||id==SP_CLOSE||id==SP_PITCH||id==SP_FORM{260}else{w};
  // A drop-down list reserves its open height; the closed box stays one line.
  SetWindowPos(c,null_mut(),12,y,width,h,SWP_NOZORDER);y+=if id==SP_PITCH||id==SP_FORM{30+6}else{h+6};
 }
}

pub unsafe fn command(main:HWND,id:i32,_notify:u16){
 let p=page();if p.is_null(){return}
 match id{
  SP_ON=>{
   let on=SendMessageW(GetDlgItem(p,SP_ON),BM_GETCHECK,0,0)==BST_CHECKED as isize;
   let mut c=current();c.on=on;*SHIFT.lock().unwrap()=c;save();
   let line=if !on{"تغيير الصوت متوقف. صوتك الطبيعي هو المستخدم. (pitch change off)".to_string()}else if c.pitch_semitones==0{"تغيير الصوت شغّال، ودرجة الصوت بلا تغيير، فصوتك كما هو. (pitch change on, no change)".to_string()}else{format!("Pitch change on: {}. Kept for the next Start. تغيير الصوت شغّال.",clear_mic::shift_params::pitch_status(c.pitch_semitones))};
   status(p,&line);
  }
  SP_RESET=>{
   let on=current().on;*SHIFT.lock().unwrap()=ShiftUi::new(on,0,0);save();
   select_current(p);status(p,"أُعيد الضبط إلى بلا تغيير. (pitch reset to no change)");
  }
  SP_PITCH|SP_FORM=>if _notify as u32==CBN_SELCHANGE{list_changed(p,id)},
  SP_CLOSE=>close(main),
  _=>{}
 }
}

/// A list selection changed. Store, save, and speak the new value with its unit.
unsafe fn list_changed(p:HWND,id:i32){
 let (pitch,formant)=read_lists(p);let mut c=current();
 let (msg,changed)=if id==SP_PITCH{(pitch_text(pitch),pitch!=c.pitch_semitones)}else{(formant_text(formant),formant!=c.formant_pct)};
 if !changed{return}
 c.pitch_semitones=pitch;c.formant_pct=formant;*SHIFT.lock().unwrap()=c;save();super::pitch_changed(pitch);announce::speak(&msg);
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
  if super::text(&class)=="Button"&&IsWindowEnabled(focus)!=0{SendMessageW(focus,BM_CLICK,0,0);}
  return true
 }
 false
}

unsafe extern "system" fn page_proc(hwnd:HWND,msg:u32,w:WPARAM,l:LPARAM)->LRESULT{match msg{
 WM_CREATE=>{
  child(hwnd,"STATIC","مغيّر درجة الصوت. زر Esc يغلق هذه الصفحة. (pitch changer)",SP_TITLE,0,0,10,10,0);
  child(hwnd,"BUTTON","&تغيير صوتي: الإيقاف يعني صوتك الطبيعي. (change my voice)",SP_ON,0,0,10,10,WS_TABSTOP|BS_AUTOCHECKBOX as u32);
  child(hwnd,"STATIC","&درجة الصوت بأنصاف النغمات، من 4- إلى 4+ (الأقل = صوت أعمق). (pitch in semitones)",SP_PITCH_L,0,0,10,10,0);
  child(hwnd,"COMBOBOX","",SP_PITCH,0,0,10,10,WS_TABSTOP|CBS_DROPDOWNLIST as u32|WS_VSCROLL);
  child(hwnd,"STATIC","",SP_FORM_L,0,0,10,10,0);
  child(hwnd,"COMBOBOX","",SP_FORM,0,0,10,10,WS_TABSTOP|CBS_DROPDOWNLIST as u32|WS_VSCROLL);
 // The formant control is hidden until the real stage verifies it: on real speech it measured as a near no-op while costing Arabic accuracy.
 ShowWindow(GetDlgItem(hwnd,SP_FORM_L),SW_HIDE);ShowWindow(GetDlgItem(hwnd,SP_FORM),SW_HIDE);
  child(hwnd,"BUTTON","&إعادة الضبط إلى بلا تغيير (reset to no change)",SP_RESET,0,0,10,10,WS_TABSTOP);
  child(hwnd,"BUTTON","إ&غلاق الصفحة (close)",SP_CLOSE,0,0,10,10,WS_TABSTOP);
  child(hwnd,"EDIT","",SP_STATUS,0,0,10,10,WS_TABSTOP|WS_BORDER|(ES_MULTILINE|ES_READONLY|ES_AUTOVSCROLL) as u32|WS_VSCROLL);
  0
 }
 // Child controls send their notifications to this page, not to main: forward them.
 WM_COMMAND=>{command(GetParent(hwnd),(w&0xffff) as i32,((w>>16)&0xffff) as u16);0}
 _=>DefWindowProcW(hwnd,msg,w,l)}}

#[cfg(test)]
mod tests{
 use super::*;
 #[test] fn page_order_has_every_tab_stop_once(){
  for (i,a) in PAGE_ORDER.iter().enumerate(){assert!(!PAGE_ORDER[i+1..].contains(a));}
  let e=[true;PAGE_ORDER.len()];
  for &id in PAGE_ORDER{
   let next=clear_mic::navigation::next_id(PAGE_ORDER,&e,Some(id),false);
   assert_eq!(clear_mic::navigation::next_id(PAGE_ORDER,&e,next,true),Some(id));
  }
 }
}
