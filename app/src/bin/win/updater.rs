//! Check for updates (docs/UPDATER-SPEC.md). Windows side: HTTPS through WinHTTP (OS TLS, no extra crates),
//! one worker thread, status text through the existing status line that NVDA speaks. No admin, no PowerShell,
//! no helper process. All trust decisions are in clear_mic::update (signature first, then hash and size).
//! Files touched: this edition's exe, its .new and .backup siblings, and %LOCALAPPDATA%\ClearMic\updates.
use super::{state,wide};
use clear_mic::update::*;
use std::{ffi::c_void,path::PathBuf,ptr::{null,null_mut},sync::{Mutex,atomic::{AtomicBool,Ordering}}};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Networking::WinHttp::*;
use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

pub const WM_UPDATE_STATE:u32=windows_sys::Win32::UI::WindowsAndMessaging::WM_APP+3;
static BUSY:AtomicBool=AtomicBool::new(false);
static PENDING:Mutex<Option<Manifest>>=Mutex::new(None);

pub fn variant()->Variant{Variant::from_package(env!("CARGO_PKG_NAME"))}
pub fn busy()->bool{BUSY.load(Ordering::Acquire)}
pub fn pending()->bool{PENDING.lock().map(|p|p.is_some()).unwrap_or(false)}
fn exe_dir()->Option<PathBuf>{std::env::current_exe().ok()?.parent().map(|p|p.to_path_buf())}
fn exe_name_ok()->bool{std::env::current_exe().ok().and_then(|p|p.file_name().map(|n|n.to_string_lossy().eq_ignore_ascii_case(variant().exe_name()))).unwrap_or(false)}
pub fn backup_exists()->bool{exe_dir().is_some_and(|d|d.join(variant().backup_name()).is_file())}
fn updates_dir()->Option<PathBuf>{std::env::var_os("LOCALAPPDATA").map(|l|PathBuf::from(l).join("ClearMic").join("updates"))}
fn say(status:&Mutex<String>,text:&str){if let Ok(mut s)=status.lock(){*s=text.to_string();}}

enum NetFail{NoConnection,Server(u32),Other}
fn net_text(f:&NetFail)->String{match f{NetFail::NoConnection=>"No connection to the update server.".into(),NetFail::Server(c)=>format!("The update server answered with an error ({c})."),NetFail::Other=>"The update download failed.".into()}}

struct Handle(*mut c_void);
impl Drop for Handle{fn drop(&mut self){if !self.0.is_null(){unsafe{WinHttpCloseHandle(self.0);}}}}

/// GET an https URL on the update channel. Calls `sink` with each chunk, never reads more than `max` bytes.
fn get(url:&str,max:u64,sink:&mut dyn FnMut(&[u8])->bool)->Result<(),NetFail>{
 let rest=url.strip_prefix("https://").ok_or(NetFail::Other)?;
 let (host,path)=rest.split_once('/').ok_or(NetFail::Other)?;
 let path=format!("/{path}");
 unsafe{
  let mut session=Handle(WinHttpOpen(wide("ClearMic-Updater").as_ptr(),WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,null(),null(),0));
  if session.0.is_null(){session=Handle(WinHttpOpen(wide("ClearMic-Updater").as_ptr(),WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,null(),null(),0));}
  if session.0.is_null(){return Err(NetFail::Other)}
  WinHttpSetTimeouts(session.0,15000,15000,30000,60000);
  let conn=Handle(WinHttpConnect(session.0,wide(host).as_ptr(),INTERNET_DEFAULT_HTTPS_PORT as u16,0));
  if conn.0.is_null(){return Err(NetFail::NoConnection)}
  let req=Handle(WinHttpOpenRequest(conn.0,wide("GET").as_ptr(),wide(&path).as_ptr(),null(),null(),null_mut(),WINHTTP_FLAG_SECURE));
  if req.0.is_null(){return Err(NetFail::Other)}
  if WinHttpSendRequest(req.0,null(),0,null(),0,0,0)==0||WinHttpReceiveResponse(req.0,null_mut())==0{return Err(NetFail::NoConnection)}
  let (mut code,mut len)=(0u32,4u32);
  if WinHttpQueryHeaders(req.0,WINHTTP_QUERY_STATUS_CODE|WINHTTP_QUERY_FLAG_NUMBER,null(),&mut code as *mut u32 as *mut c_void,&mut len,null_mut())==0{return Err(NetFail::Other)}
  if code!=200{return Err(NetFail::Server(code))}
  let (mut buf,mut total)=(vec![0u8;1<<16],0u64);
  loop{
   let mut got=0u32;
   if WinHttpReadData(req.0,buf.as_mut_ptr() as *mut c_void,buf.len() as u32,&mut got)==0{return Err(NetFail::NoConnection)}
   if got==0{break}
   total+=got as u64;if total>max{return Err(NetFail::Other)}
   if !sink(&buf[..got as usize]){return Err(NetFail::Other)}
  }
 }
 Ok(())
}
fn fetch_small(url:&str,max:usize)->Result<Vec<u8>,NetFail>{let mut v=Vec::new();get(url,max as u64,&mut |c|{v.extend_from_slice(c);true})?;Ok(v)}

fn finish(hwnd:HWND,status:&Mutex<String>,text:&str){say(status,text);BUSY.store(false,Ordering::Release);unsafe{PostMessageW(hwnd,WM_UPDATE_STATE,0,0);}}

/// "Check for updates": fetch manifest and signature, verify, compare. Nothing is downloaded before the user confirms.
pub unsafe fn check(hwnd:HWND){
 if BUSY.swap(true,Ordering::AcqRel){return}
 let status=state().status.clone();let v=variant();
 if !exe_name_ok(){finish(hwnd,&status,&format!("Updates need this file to be named {}. Rename it back, then check again.",v.exe_name()));return}
 *PENDING.lock().unwrap()=None;
 say(&status,"Checking for updates.");PostMessageW(hwnd,WM_UPDATE_STATE,0,0);
 let hwnd_raw=hwnd as usize;
 let spawned=std::thread::Builder::new().name("clear-mic-update-check".into()).spawn(move||{
  let hwnd=hwnd_raw as HWND;
  let manifest=match fetch_small(&v.manifest_url(),MAX_MANIFEST_BYTES){Ok(m)=>m,Err(e)=>{finish(hwnd,&status,&net_text(&e));return}};
  // A missing signature asset is a refusal, never a fallback to the hash.
  let sig=match fetch_small(&v.signature_url(),1024){Ok(s)=>Some(s),Err(NetFail::Server(404))=>None,Err(e)=>{finish(hwnd,&status,&net_text(&e));return}};
  if let Err(e)=verify_signature(&manifest,sig.as_deref(),PUBLIC_KEY_HEX){finish(hwnd,&status,&format!("Update refused: {e}. Your current version is unchanged."));return}
  let m=match parse_manifest(&manifest,v){Ok(m)=>m,Err(e)=>{finish(hwnd,&status,&format!("Update refused: {e}. Your current version is unchanged."));return}};
  if !is_newer(&m.build,STAMP){finish(hwnd,&status,&format!("You have the latest version, build {STAMP}."));return}
  let text=format!("Update available: build {}. Press the Install update button to install it, or Not now.",m.build);
  *PENDING.lock().unwrap()=Some(m);finish(hwnd,&status,&text);
 });
 if spawned.is_err(){finish(hwnd,&state().status.clone(),"Could not start the update check.");}
}

/// "Not now": forget the offer. Nothing was downloaded.
pub unsafe fn dismiss(hwnd:HWND){
 if busy(){return}
 *PENDING.lock().unwrap()=None;say(&state().status,"Update dismissed. Nothing was downloaded.");PostMessageW(hwnd,WM_UPDATE_STATE,0,0);
}

fn cleanup(dir:&PathBuf,updates:&Option<PathBuf>,v:Variant){
 let _=std::fs::remove_file(dir.join(v.new_name()));
 if let Some(u)=updates{let _=std::fs::remove_file(u.join(v.new_name()));}
}

/// "Install update": download the verified manifest's exe, check size and sha256, swap, keep one backup.
pub unsafe fn install_update(hwnd:HWND){
 if BUSY.swap(true,Ordering::AcqRel){return}
 let status=state().status.clone();let v=variant();
 let Some(m)=PENDING.lock().unwrap().clone() else{finish(hwnd,&status,"No update is waiting. Press Check for updates first.");return};
 let (Some(dir),updates)=(exe_dir(),updates_dir()) else{finish(hwnd,&status,"Update failed, your current version is unchanged. Cannot find the program folder.");return};
 say(&status,"Downloading the update.");PostMessageW(hwnd,WM_UPDATE_STATE,0,0);
 let hwnd_raw=hwnd as usize;
 let spawned=std::thread::Builder::new().name("clear-mic-update-install".into()).spawn(move||{
  let hwnd=hwnd_raw as HWND;
  let fail=|why:String|{cleanup(&dir,&updates,v);finish(hwnd,&status,&format!("Update failed, your current version is unchanged. {why}"));};
  let Some(ud)=updates.clone() else{fail("No user data folder.".into());return};
  if let Err(e)=std::fs::create_dir_all(&ud){fail(format!("Cannot create the update folder: {e}."));return}
  let part=ud.join(v.new_name());
  let mut file=match std::fs::File::create(&part){Ok(f)=>f,Err(e)=>{fail(format!("Cannot write the update file: {e}."));return}};
  let (mut hash,mut said_half,mut write_err)=(StreamHash::new(),false,None);
  let res=get(&m.url,m.size,&mut |c|{
   use std::io::Write;
   if let Err(e)=file.write_all(c){write_err=Some(e.to_string());return false}
   hash.update(c);
   if !said_half&&hash.n*2>=m.size{said_half=true;say(&status,"Update download is halfway.");}
   true});
  drop(file);
  if let Some(e)=write_err{fail(format!("Cannot write the update file: {e}."));return}
  if let Err(e)=res{fail(net_text(&e));return}
  let (digest,n)=hash.finish();
  if n!=m.size{fail(UpdateError::SizeMismatch.to_string()+".");return}
  if digest!=m.sha256{fail(UpdateError::HashMismatch.to_string()+".");return}
  say(&status,"Download finished and checked. Installing.");
  // Copy next to the exe (rename across drives can fail), check the copy again, then swap.
  let next=dir.join(v.new_name());
  if let Err(e)=std::fs::copy(&part,&next){fail(if e.kind()==std::io::ErrorKind::PermissionDenied{format!("Access denied in the program folder. Move Clear Mic to a folder you can write to.")}else{format!("Cannot copy the update: {e}.")});return}
  match file_sha256(&next){Ok((h,sz)) if h==m.sha256&&sz==m.size=>{},_=>{fail("The copied update did not match its checksum.".into());return}}
  let _=std::fs::remove_file(&part);
  match install(&dir,v){
   Ok(())=>{*PENDING.lock().unwrap()=None;finish(hwnd,&status,&format!("Update installed, build {}. Close and reopen Clear Mic to finish. Restore previous version is available.",m.build));}
   Err(e)=>fail(format!("{e}."))
  }
 });
 if spawned.is_err(){finish(hwnd,&state().status.clone(),"Could not start the update.");}
}

/// "Restore previous version": exe and backup trade places. Needs a restart.
pub unsafe fn restore_previous(hwnd:HWND){
 if BUSY.swap(true,Ordering::AcqRel){return}
 let status=state().status.clone();
 let Some(dir)=exe_dir() else{finish(hwnd,&status,"Cannot find the program folder.");return};
 if !exe_name_ok(){finish(hwnd,&status,&format!("Restore needs this file to be named {}.",variant().exe_name()));return}
 match restore(&dir,variant()){
  Ok(())=>finish(hwnd,&status,"Previous version restored. Close and reopen Clear Mic to use it."),
  Err(e)=>finish(hwnd,&status,&format!("Restore failed, your current version is unchanged. {e}."))
 }
}

/// At startup: a leftover .new file means the last update did not finish. Returns the notice to append, if any.
pub fn startup_notice()->Option<&'static str>{
 let dir=exe_dir()?;
 if clean_interrupted(&dir,variant()){Some("Update did not finish, your previous version is still installed.")}else{None}
}
