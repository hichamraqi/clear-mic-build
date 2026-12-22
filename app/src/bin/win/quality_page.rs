//! Audio quality page: every quality switch on its own, keyboard first.
//!
//! A child window over the main page, opened by the main window's "Audio quality" button and closed
//! with Esc or Close. Nothing here opens audio. Each control is a checkbox or a radio button with a
//! name and a state a screen reader can read on its own, reachable with Tab and activated with Enter
//! or Space, in one visual order (PAGE_ORDER). Every change is saved in settings, applied to the
//! running session through `super::quality_live()`, and spoken.
//!
//! Two switches cannot land mid-session and the page says so instead of pretending: the mask choice
//! (MEAN/MAX) is built into the decoder graph, so it is read at the next Start.
//!
//! Defaults are the shipped ones (`clear_mic::quality::DEFAULT`): A and B on, because his own recording
//! showed the hum surviving the model at 50 Hz and across its whole harmonic series; the model DFN3; the
//! attenuation limit at the old 100 dB; the mask MAX; the post-filter off. Everything else is off until
//! the member turns it on, so the page never changes more of the sound than it says it does.
use super::{announce, child, state, text, wide};
use clear_mic::quality::{AttenLim, Quality};
use std::mem::zeroed;
use std::ptr::{null, null_mut};
use std::sync::{Mutex, atomic::{AtomicBool, AtomicUsize, Ordering}};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::{COLOR_WINDOW, HBRUSH};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const Q_TITLE:i32=190;const Q_ATTEN_L:i32=191;const Q_ATTEN_100:i32=192;const Q_ATTEN_30:i32=193;const Q_ATTEN_20:i32=194;
const Q_EQ:i32=196;const Q_LEVEL:i32=197;const Q_PF_L:i32=198;const Q_PF_OFF:i32=199;
const Q_PF_001:i32=200;const Q_PF_002:i32=201;const Q_MASK:i32=202;const Q_MIX:i32=203;const Q_NOISE:i32=204;
const Q_RESET:i32=205;const Q_CLOSE:i32=206;const Q_STATUS:i32=207;
const Q_MODEL_L:i32=208;const Q_UNAVAILABLE:i32=212;const Q_SPECTRAL:i32=213;
/// Tab order, visual order. Used by keyboard() and by the tab-order test.
pub const PAGE_ORDER:&[i32]=&[Q_ATTEN_100,Q_ATTEN_30,Q_ATTEN_20,Q_SPECTRAL,Q_EQ,Q_LEVEL,Q_PF_OFF,Q_PF_001,Q_PF_002,Q_MASK,Q_MIX,Q_NOISE,Q_RESET,Q_CLOSE,Q_STATUS];

static PAGE:AtomicUsize=AtomicUsize::new(0);
static CLASS_DONE:AtomicBool=AtomicBool::new(false);
// The page holds one value and starts from the shipped default, not from a second copy of it.
static Q:Mutex<Quality>=Mutex::new(clear_mic::quality::DEFAULT);

/// What the page currently holds: the audio thread reads the same value through `super::quality_live()`.
pub fn current()->Quality{*Q.lock().unwrap()}
/// Called when the remembered choices are put back at launch, before the window is shown.
pub fn load(q:Quality){*Q.lock().unwrap()=q;if let Some(live)=super::quality_live(){live.store(&q);}}
fn page()->HWND{PAGE.load(Ordering::Relaxed) as HWND}
pub fn is_open()->bool{let h=page();!h.is_null()&&unsafe{IsWindowVisible(h)}!=0}
fn save(){let q=current();let Some(mut s)=super::settings_load()else{return};s.quality=q;super::settings_save(&s);}
fn status(p:HWND,msg:&str){unsafe{SetWindowTextW(GetDlgItem(p,Q_STATUS),wide(msg).as_ptr());}announce::speak(msg);}
unsafe fn checked(p:HWND,id:i32)->bool{SendMessageW(GetDlgItem(p,id),BM_GETCHECK,0,0)==BST_CHECKED as isize}

/// Puts the held value into the controls. Radios are set one by one: Windows does not group them
/// across a re-set, and a screen reader reads whichever one is checked.
unsafe fn show(p:HWND,q:Quality){
 SendMessageW(GetDlgItem(p,if q.atten==AttenLim::Unlimited{Q_ATTEN_100}else if q.atten==AttenLim::Limit20{Q_ATTEN_20}else{Q_ATTEN_30}),BM_SETCHECK,BST_CHECKED as usize,0);
 SendMessageW(GetDlgItem(p,if q.post_filter==1{Q_PF_001}else if q.post_filter==2{Q_PF_002}else{Q_PF_OFF}),BM_SETCHECK,BST_CHECKED as usize,0);
 for (id,on) in [(Q_SPECTRAL,q.spectral),(Q_EQ,q.presence_eq),(Q_LEVEL,q.level_target),(Q_MASK,q.mask_mean),(Q_MIX,q.dry_wet),(Q_NOISE,q.comfort_noise)]{
  SendMessageW(GetDlgItem(p,id),BM_SETCHECK,(if on{BST_CHECKED}else{BST_UNCHECKED}) as usize,0);
 }
}

/// Applies a change: held value, shared live value, settings file, status line, speech.
fn apply(p:HWND,q:Quality,note:&str){
 *Q.lock().unwrap()=q;
 if let Some(live)=super::quality_live(){live.store(&q);}
 save();
 let running=unsafe{state().worker.is_some()};
 let tail=if running{"طُبّق على الجلسة الآن. (applied now)"}else{"محفوظ للجلسة القادمة. (kept for the next Start)"};
 let line=format!("{note} {tail}\r\n{}",q.summary());
 status(p,&format!("{note} {tail}"));
 unsafe{SetWindowTextW(GetDlgItem(p,Q_STATUS),wide(&line).as_ptr());}
}

pub unsafe fn open(main:HWND){
 let mut p=page();
 if p.is_null(){
  if !CLASS_DONE.swap(true,Ordering::Relaxed){
   let inst=GetModuleHandleW(null_mut());let class=wide("ClearMicQualityPage");
   let wc=WNDCLASSW{lpfnWndProc:Some(page_proc),hInstance:inst,lpszClassName:class.as_ptr(),hbrBackground:(COLOR_WINDOW+1) as HBRUSH,..zeroed()};
   RegisterClassW(&wc);
  }
  let inst=GetModuleHandleW(null_mut());
  p=CreateWindowExW(0,wide("ClearMicQualityPage").as_ptr(),wide("جودة الصوت - Audio quality").as_ptr(),WS_CHILD,0,0,10,10,main,null_mut(),inst,null());
  if p.is_null(){CLASS_DONE.store(false,Ordering::Relaxed);return}
  PAGE.store(p as usize,Ordering::Relaxed);
 }
 show(p,current());
 let line=format!("صفحة جودة الصوت. كل مفتاح مستقل ومحفوظ. زر Esc يغلق الصفحة.\r\n{}",current().summary());
 SetWindowTextW(GetDlgItem(p,Q_STATUS),wide(&line).as_ptr());
 let mut r:RECT=zeroed();GetClientRect(main,&mut r);
 SetWindowPos(p,null_mut(),0,0,r.right,r.bottom,SWP_NOZORDER|SWP_SHOWWINDOW);
 layout(p);
 SetFocus(GetDlgItem(p,Q_ATTEN_100));
 announce::speak("صفحة جودة الصوت. كل مفتاح مستقل ومحفوظ. زر Esc يغلق الصفحة.");
}

pub unsafe fn close(main:HWND){
 let p=page();if !p.is_null(){ShowWindow(p,SW_HIDE);}
 let b=GetDlgItem(main,super::QUALITY);
 if IsWindowEnabled(b)!=0{SetFocus(b);}else{SetFocus(GetDlgItem(main,if state().worker.is_some(){super::STOP}else{super::START}));}
}

unsafe fn layout(p:HWND){
 let mut r:RECT=zeroed();GetClientRect(p,&mut r);let w=(r.right-24).max(200);
 let mut y=10;
 for (id,h) in [(Q_TITLE,34),(Q_MODEL_L,44),(Q_UNAVAILABLE,44),(Q_ATTEN_L,22),(Q_ATTEN_100,26),(Q_ATTEN_30,26),(Q_ATTEN_20,26),(Q_SPECTRAL,44),(Q_EQ,44),(Q_LEVEL,44),(Q_PF_L,22),(Q_PF_OFF,26),(Q_PF_001,26),(Q_PF_002,26),(Q_MASK,44),(Q_MIX,44),(Q_NOISE,44),(Q_RESET,30),(Q_CLOSE,30),(Q_STATUS,150)]{
  let c=GetDlgItem(p,id);let width=if id==Q_RESET||id==Q_CLOSE{260}else{w};
  SetWindowPos(c,null_mut(),12,y,width,h,SWP_NOZORDER);y+=h+4;
 }
}

pub unsafe fn command(main:HWND,id:i32,_notify:u16){
 let p=page();if p.is_null(){return}
 let mut q=current();
 match id{
  Q_SPECTRAL=>{q.spectral=checked(p,Q_SPECTRAL);apply(p,q,if q.spectral{"الأرضية الطيفية مفعّلة: تقدير الضجيج لكل نطاق، وكسب Wiener بأرضية 12 dB. (spectral floor on)"}else{"الأرضية الطيفية متوقفة. (spectral floor off)"});}
  Q_ATTEN_100|Q_ATTEN_30|Q_ATTEN_20=>{
   q.atten=match id{Q_ATTEN_100=>AttenLim::Unlimited,Q_ATTEN_20=>AttenLim::Limit20,_=>AttenLim::Limit30};
   // Say it with the number the model is given, not a menu label.
   apply(p,q,&format!("الحد من التخفيض {:.0} dB. (attenuation limit)",q.atten.db()));
  }
  Q_EQ=>{q.presence_eq=checked(p,Q_EQ);apply(p,q,if q.presence_eq{"وضوح الحروف مفعّل: زائد 1.5 dB عند 4 kHz. (presence EQ on)"}else{"وضوح الحروف متوقف. (presence EQ off)"});}
  Q_LEVEL=>{q.level_target=checked(p,Q_LEVEL);apply(p,q,if q.level_target{"مستوى الصوت مفعّل: الكلام قرب 17- LUFS. (level target on)"}else{"مستوى الصوت متوقف: الكسب الثابت والليمتر المعتمدان فقط. (level target off)"});}
  Q_PF_OFF|Q_PF_001|Q_PF_002=>{
   q.post_filter=match id{Q_PF_001=>1,Q_PF_002=>2,_=>0};
   apply(p,q,&format!("معامل ما بعد الفلتر {:.2}. (post-filter beta)",q.beta()));
  }
  Q_MASK=>{q.mask_mean=checked(p,Q_MASK);apply(p,q,if q.mask_mean{"تقليل القناع بالمتوسط MEAN. هو جزء من مخطط الفلتر نفسه، فيُقرأ في البدء القادم لا الآن. (mask MEAN)"}else{"تقليل القناع بالأقصى MAX (الافتراضي المعتمد). يُقرأ في البدء القادم. (mask MAX)"});}
  Q_MIX=>{q.dry_wet=checked(p,Q_MIX);apply(p,q,if q.dry_wet{"خلط الصوت الأصلي مفعّل: 90 بالمئة مفلتر و10 بالمئة من ميكروفونك، بمحاذاة تأخير. (dry/wet on)"}else{"خلط الصوت الأصلي متوقف: مفلتر بالكامل. (dry/wet off)"});}
  Q_NOISE=>{q.comfort_noise=checked(p,Q_NOISE);apply(p,q,if q.comfort_noise{"ضجيج مريح مفعّل: ضجيج وردي 55- dBFS في السكتات فقط. (comfort noise on)"}else{"ضجيج مريح متوقف. (comfort noise off)"});}
  Q_RESET=>{q=Quality::default();show(p,q);apply(p,q,"أُعيدت جودة الصوت إلى الافتراضيات المعتمدة. (reset to the approved defaults)");}
  Q_CLOSE=>close(main),
  _=>{}
 }
}

/// Tab, Shift+Tab, Enter and Esc on the page. Called from the main window's keyboard hook when open.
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
  return true
 }
 false
}

unsafe extern "system" fn page_proc(hwnd:HWND,msg:u32,w:WPARAM,l:LPARAM)->LRESULT{match msg{
 WM_CREATE=>{
  child(hwnd,"STATIC","جودة الصوت. كل مفتاح مستقل، ومحفوظ، ويقرأه قارئ الشاشة. زر Esc يغلق هذه الصفحة. (Audio quality)",Q_TITLE,0,0,10,10,0);
 child(hwnd,"STATIC","موديل الفلترة يُختار مرة واحدة من قائمة موديل تقليل الضجيج، وهذه الصفحة لا تحفظ نسخة ثانية منه. (the model is chosen once, in the noise reduction model list)",Q_MODEL_L,0,0,10,10,0);
  child(hwnd,"STATIC","غير موجود في هذا الإصدار: DeepFilterNet2 (المكتبة المرفقة ترفض موديلات DFN2) و RNNoise (يحتاج ملف موديل خاص ومكتبة C). ولا يُدّعى أن أيًّا منهما يعمل. (not in this build)",Q_UNAVAILABLE,0,0,10,10,0);
  child(hwnd,"STATIC","&الحد من التخفيض: إلى أي حدّ قد ينزل الفلتر بالضجيج. الرقم الأقل يحفظ صوت الغرفة ويقلل الكتم. (attenuation limit)",Q_ATTEN_L,0,0,10,10,0);
  // One group: WS_GROUP starts a new radio group at the first button, and the three share it.
  child(hwnd,"BUTTON","بلا حد (&100 dB)، المرجع القديم (no limit)",Q_ATTEN_100,0,0,10,10,WS_TABSTOP|WS_GROUP as u32|BS_AUTORADIOBUTTON as u32);
  child(hwnd,"BUTTON","&30 dB",Q_ATTEN_30,0,0,10,10,WS_TABSTOP|BS_AUTORADIOBUTTON as u32);
  child(hwnd,"BUTTON","&20 dB",Q_ATTEN_20,0,0,10,10,WS_TABSTOP|BS_AUTORADIOBUTTON as u32);
  child(hwnd,"BUTTON","الأرضية &الطيفية: تقدير الضجيج بأقل الإحصاءات، 64 نطاقًا، وأرضية Wiener بمقدار 12 dB (مفعّلة افتراضيًا). (spectral floor)",Q_SPECTRAL,0,0,10,10,WS_TABSTOP|BS_AUTOCHECKBOX as u32);
  child(hwnd,"BUTTON","&وضوح الحروف: زائد 1.5 dB عند 4 kHz، بحدّ أعلى (متوقفة افتراضيًا). (presence EQ)",Q_EQ,0,0,10,10,WS_TABSTOP|BS_AUTOCHECKBOX as u32);
  child(hwnd,"BUTTON","&مستوى الصوت: الكلام قرب 17- LUFS والقمم تحت 1- dBFS (متوقف افتراضيًا). (level target)",Q_LEVEL,0,0,10,10,WS_TABSTOP|BS_AUTOCHECKBOX as u32);
  child(hwnd,"STATIC","&معامل ما بعد الفلتر: تنظيف الفلتر لبقاياه. (post-filter beta)",Q_PF_L,0,0,10,10,0);
  child(hwnd,"BUTTON","&متوقف (افتراضي) off",Q_PF_OFF,0,0,10,10,WS_TABSTOP|WS_GROUP as u32|BS_AUTORADIOBUTTON as u32);
  child(hwnd,"BUTTON","&0.01",Q_PF_001,0,0,10,10,WS_TABSTOP|BS_AUTORADIOBUTTON as u32);
  child(hwnd,"BUTTON","0.0&2",Q_PF_002,0,0,10,10,WS_TABSTOP|BS_AUTORADIOBUTTON as u32);
  child(hwnd,"BUTTON","تقليل &القناع بالمتوسط MEAN بدل الأقصى MAX (متوقف افتراضيًا؛ يُقرأ في البدء القادم). (mask reduction)",Q_MASK,0,0,10,10,WS_TABSTOP|BS_AUTOCHECKBOX as u32);
  child(hwnd,"BUTTON","&خلط الصوت الأصلي: 90 بالمئة مفلتر و10 بالمئة من ميكروفونك، بمحاذاة تأخير (متوقف افتراضيًا). (dry/wet)",Q_MIX,0,0,10,10,WS_TABSTOP|BS_AUTOCHECKBOX as u32);
  child(hwnd,"BUTTON","&ضجيج مريح في السكوت: 55- dBFS في السكتات فقط (متوقف افتراضيًا). (comfort noise)",Q_NOISE,0,0,10,10,WS_TABSTOP|BS_AUTOCHECKBOX as u32);
  child(hwnd,"BUTTON","&Reset to the approved defaults إعادة الضبط",Q_RESET,0,0,10,10,WS_TABSTOP);
  child(hwnd,"BUTTON","Close الإغلاق",Q_CLOSE,0,0,10,10,WS_TABSTOP);
  child(hwnd,"EDIT","",Q_STATUS,0,0,10,10,WS_TABSTOP|WS_BORDER|(ES_MULTILINE|ES_READONLY|ES_AUTOVSCROLL) as u32|WS_VSCROLL);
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
 #[test] fn every_quality_switch_has_its_own_control(){
  // One control per switch this page owns. The filter model is not one of them: it is chosen once, on
  // the Noise reduction model list, so this page must not offer a second control for it.
  let labels=[Q_ATTEN_100,Q_ATTEN_30,Q_ATTEN_20,Q_SPECTRAL,Q_EQ,Q_LEVEL,Q_PF_OFF,Q_PF_001,Q_PF_002,Q_MASK,Q_MIX,Q_NOISE];
  for id in labels{assert_eq!(PAGE_ORDER.iter().filter(|&&x|x==id).count(),1,"control {id} appears once");}
  assert_eq!(labels.len(),12);
  assert!(!PAGE_ORDER.contains(&Q_MODEL_L),"the model line is text, not a control");
 }
}
