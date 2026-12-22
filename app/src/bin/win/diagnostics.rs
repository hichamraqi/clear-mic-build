#![allow(dead_code)] // legacy diagnostics, variants used by older builds; see docs/lint-allow-list.md
//! Fixed-schema, audio-free diagnostic writer. Never format raw errors/audio/device names.
use std::{fs::{self,OpenOptions},io::{self,Write},path::{Path,PathBuf},sync::{Arc,atomic::{AtomicI64,AtomicU64,Ordering},mpsc::{self,SyncSender,TrySendError}},thread,time::{Duration,Instant,SystemTime,UNIX_EPOCH}};
const CAP:u64=262144;
#[derive(Clone,Copy)]pub enum Event {AppOpen,Refresh,Start,Cancel,ModelReady,MicOpen,MicStarted,WaitClient,DriverArmed,Processed,Stop,WorkerEnded,WorkerError,Panic,AppClose,Exit(u32),Restart(u32),Driver{queued:u32,underruns:u32,overflows:u32,fault:u32},WindowsError(u32),ClockCorrection(i32),RenderQueue{queued:u32,packets:u32},ForcedExitRequested,CleanupUnconfirmed,SafeReset(u32),RenderSkipped(u32),SkipRun(clear_mic::policy::SkipRun),Timing(u32),AutoStop(u32)}
impl Event {fn fields(self)->(u32,[u32;4]){match self{Self::Exit(reason)=>(25,[reason,0,0,0]),Self::Restart(n)=>(26,[n,0,0,0]),Self::AppOpen=>(1,[0;4]),Self::Refresh=>(2,[0;4]),Self::Start=>(3,[0;4]),Self::Cancel=>(4,[0;4]),Self::ModelReady=>(5,[0;4]),Self::MicOpen=>(6,[0;4]),Self::MicStarted=>(7,[0;4]),Self::WaitClient=>(8,[0;4]),Self::DriverArmed=>(9,[0;4]),Self::Processed=>(10,[0;4]),Self::Stop=>(11,[0;4]),Self::WorkerEnded=>(12,[0;4]),Self::ForcedExitRequested=>(23,[0;4]),Self::CleanupUnconfirmed=>(24,[0;4]),Self::WorkerError=>(13,[0;4]),Self::Panic=>(14,[0;4]),Self::AppClose=>(15,[0;4]),Self::Driver{queued,underruns,overflows,fault}=>(17,[queued,underruns,overflows,fault]),Self::WindowsError(n)=>(18,[n,0,0,0]),Self::ClockCorrection(ppm)=>(21,[(ppm+1000) as u32,0,0,0]),Self::RenderQueue{queued,packets}=>(22,[queued,packets,0,0]),Self::SafeReset(n)=>(33,[n,0,0,0]),Self::RenderSkipped(n)=>(34,[n,0,0,0]),Self::Timing(bits)=>(36,[bits,0,0,0]),Self::AutoStop(n)=>(27,[n,0,0,0]),Self::SkipRun(r)=>(35,[r.start_ms.min(u32::MAX as u64) as u32,r.len,r.queued_start,r.queued_last])}}}
enum Message{Record(u64,Event),Delete,Export(mpsc::SyncSender<io::Result<PathBuf>>)}
struct Inner{sender:Option<SyncSender<Message>>,thread:Option<thread::JoinHandle<()>>,start:Instant,dropped:Arc<AtomicU64>,failed:Arc<AtomicU64>,unreported:Arc<AtomicU64>,first_code:Arc<AtomicI64>}
/// Count a write failure and keep the first OS error code for the status line.
fn note_failure(f:&AtomicU64,fc:&AtomicI64,e:&io::Error){f.fetch_add(1,Ordering::Relaxed);let code=e.raw_os_error().map(|c|c as i64).unwrap_or(-1);let _=fc.compare_exchange(0,code,Ordering::Relaxed,Ordering::Relaxed);}
impl Drop for Inner{fn drop(&mut self){self.sender.take();if let Some(h)=self.thread.take(){let _=h.join();}}}
#[derive(Clone)]pub struct Log(Arc<Inner>);
/// Event codes that make a diagnostics file evidence: an error, a panic, a forced exit, an unconfirmed
/// cleanup, a safe capture reset, or a run of skipped render packets.
pub const TROUBLE_CODES:[u32;7]=[13,14,23,24,27,33,34];
/// Diagnostics files kept in the archive. Older clean ones are deleted; troubled ones never are.
pub const KEEP_FILES:usize=20;
/// True when this diagnostics text recorded a problem worth keeping.
pub fn is_troubled(text:&str)->bool{
 for line in text.lines(){let mut parts=line.split(' ');let _ms=parts.next();let Some(code)=parts.next()else{continue};
  let Ok(code)=code.parse::<u32>()else{continue};if TROUBLE_CODES.contains(&code)||code==35{return true}}
 false
}
/// UTC seconds this diagnostics file started, from its header line; the file time when the header is missing.
fn started_secs(path:&Path)->Option<u64>{
 let file=fs::File::open(path).ok()?;let head=clear_mic::bounded_read::read(file,128).ok()?;let text=String::from_utf8_lossy(&head);
 if let Some(rest)=text.lines().next().and_then(|l|l.strip_prefix("v1 utc_ms=")){
  if let Some(ms)=rest.split(' ').next().and_then(|n|n.parse::<u64>().ok()){return Some(ms/1000)}}
 fs::metadata(path).ok()?.modified().ok()?.duration_since(SystemTime::UNIX_EPOCH).ok().map(|d|d.as_secs())
}
/// Moves the run that just ended out of `current.log` and into the archive, one file per run.
fn rotate_previous(directory:&Path)->io::Result<()>{
 let current=directory.join("current.log");
 let Ok(meta)=fs::metadata(&current)else{return Ok(())};
 if meta.len()==0{return Ok(())}
 let sessions=directory.join("sessions");fs::create_dir_all(&sessions)?;
 let stamp=started_secs(&current).unwrap_or(0);
 let target=sessions.join(format!("diag-{}.log",clear_mic::session_log::utc_stamp(stamp)));
 fs::rename(&current,target)
}
/// Keeps the newest `KEEP_FILES` clean files and every troubled one; troubled files are copied to `errors/`.
fn retain_sessions(directory:&Path){
 let sessions=directory.join("sessions");let Ok(rd)=fs::read_dir(&sessions)else{return};
 let mut files:Vec<(String,u64,bool)>=Vec::new();
 for e in rd.flatten(){let name=e.file_name().to_string_lossy().to_string();
  if !name.starts_with("diag-")||!name.ends_with(".log"){continue}
  let Ok(meta)=e.metadata()else{continue};
  let text=fs::read(e.path()).map(|b|String::from_utf8_lossy(&b).to_string()).unwrap_or_default();
  let troubled=is_troubled(&text);
  if troubled{let _=fs::create_dir_all(directory.join("errors"));let _=fs::copy(e.path(),directory.join("errors").join(&name));}
  files.push((name,meta.len(),troubled));}
 files.sort_by(|a,b|a.0.cmp(&b.0));
 let clean:Vec<&(String,u64,bool)>=files.iter().filter(|f|!f.2).collect();
 let mut remove=clean.len().saturating_sub(KEEP_FILES);
 for (name,_,_) in clean{if remove==0{break}let _=fs::remove_file(sessions.join(name));remove-=1;}
}

impl Log{
 pub fn new(directory:PathBuf)->io::Result<Self>{fs::create_dir_all(&directory)?;
 // One file per run: the previous run is archived before this one starts, so a problem found later
 // still has its own log instead of sharing two rotating files with every other run.
 rotate_previous(&directory)?;retain_sessions(&directory);let (tx,rx)=mpsc::sync_channel(256);let dropped=Arc::new(AtomicU64::new(0));let failed=Arc::new(AtomicU64::new(0));let unreported=Arc::new(AtomicU64::new(0));
 let first_code=Arc::new(AtomicI64::new(0));let (d,f,u,fc)=(dropped.clone(),failed.clone(),unreported.clone(),first_code.clone());let start=Instant::now();
 // UTC mapping is a single numeric header. Later records use monotonic elapsed ms.
 let epoch=SystemTime::now().duration_since(UNIX_EPOCH).map_err(io::Error::other)?.as_millis();
 let writer=thread::Builder::new().name("diagnostics".into()).spawn(move||{
  if let Err(e)=append(&directory,&format!("v1 utc_ms={epoch} mono_ms=0\n")){note_failure(&f,&fc,&e);}
  let mut failed_reported=0u64;
  loop {let mut disconnected=false;match rx.recv_timeout(Duration::from_millis(250)) {
   Ok(Message::Record(ms,event))=>{let (id,fields)=event.fields();let line=format!("{ms} {id} {} {} {} {}\n",fields[0],fields[1],fields[2],fields[3]);if let Err(e)=append(&directory,&line){note_failure(&f,&fc,&e);}},
   Ok(Message::Export(reply))=>{let _=reply.send(export_files(&directory));},
   Ok(Message::Delete)=>{for name in ["current.log","previous.log"]{if let Err(e)=fs::remove_file(directory.join(name)){if e.kind()!=io::ErrorKind::NotFound{note_failure(&f,&fc,&e);}}}
    // The archive goes with them; the error copies stay, because they are the evidence a problem happened.
    if let Ok(rd)=fs::read_dir(directory.join("sessions")){for e in rd.flatten(){let p=e.path();if p.extension().is_some_and(|x|x=="log"){let _=fs::remove_file(p);}}}},
   Err(mpsc::RecvTimeoutError::Timeout)=>{},Err(mpsc::RecvTimeoutError::Disconnected)=>disconnected=true
  }
  let lost=u.swap(0,Ordering::Relaxed);if lost>0{if let Err(e)=append(&directory,&format!("{} 19 {lost} 0 0 0\n",start.elapsed().as_millis())){u.fetch_add(lost,Ordering::Relaxed);note_failure(&f,&fc,&e);}}
  let failures=f.load(Ordering::Relaxed);if failures>failed_reported&&append(&directory,&format!("{} 20 {failures} 0 0 0\n",start.elapsed().as_millis())).is_ok(){failed_reported=failures;}
  if disconnected{break}
  // d keeps the lifetime of cumulative count independent from record delivery.
  let _=d.load(Ordering::Relaxed);
  }
 }).map_err(io::Error::other)?;
 Ok(Self(Arc::new(Inner{sender:Some(tx),thread:Some(writer),start,dropped,failed,unreported,first_code}))) }
 /// A writer that never opened: diagnostics stay unavailable, audio must still run (3005o).
 pub fn failed_stub(err:&io::Error)->Self{let first_code=Arc::new(AtomicI64::new(err.raw_os_error().map(|c|c as i64).unwrap_or(-1)));Self(Arc::new(Inner{sender:None,thread:None,start:Instant::now(),dropped:Arc::new(AtomicU64::new(0)),failed:Arc::new(AtomicU64::new(1)),unreported:Arc::new(AtomicU64::new(0)),first_code}))}
 /// The first OS error code behind a failed write, when the OS gave one.
 pub fn first_error_code(&self)->Option<i32>{match self.0.first_code.load(Ordering::Relaxed){code if code>0=>Some(code as i32),_=>None}}
 pub fn event(&self,event:Event){if let Some(tx)=&self.0.sender{match tx.try_send(Message::Record(self.0.start.elapsed().as_millis().min(u64::MAX as u128) as u64,event)){Ok(())=>{},Err(TrySendError::Full(_))|Err(TrySendError::Disconnected(_))=>{self.0.dropped.fetch_add(1,Ordering::Relaxed);self.0.unreported.fetch_add(1,Ordering::Relaxed);}}}}
 pub fn counts(&self)->(u64,u64){(self.0.dropped.load(Ordering::Relaxed),self.0.failed.load(Ordering::Relaxed))}
 pub fn export(&self)->io::Result<PathBuf>{let(tx,rx)=mpsc::sync_channel(1);self.0.sender.as_ref().ok_or_else(||io::Error::other("Writer closed"))?.try_send(Message::Export(tx)).map_err(|_|io::Error::other("Writer busy; retry export"))?;rx.recv_timeout(Duration::from_secs(3)).map_err(|_|io::Error::other("Export timed out; check export folder before retrying"))?}
 pub fn delete(&self){if let Some(tx)=&self.0.sender{if tx.try_send(Message::Delete).is_err(){self.0.failed.fetch_add(1,Ordering::Relaxed);}}}
}
fn append(directory:&Path,line:&str)->io::Result<()>{
 // GUI rejects elevated execution before opening this writer. This check also
 // refuses existing directory symlinks/junctions; Windows handle/ACL review pending.
 #[cfg(windows)]{use std::os::windows::fs::MetadataExt;for ancestor in directory.ancestors(){let metadata=fs::symlink_metadata(ancestor)?;if metadata.file_attributes()&0x400!=0{return Err(io::Error::new(io::ErrorKind::PermissionDenied,"Reparse directory"))}}}
let current=directory.join("current.log");let previous=directory.join("previous.log");let len=match fs::metadata(&current){Ok(m)=>m.len(),Err(e)if e.kind()==io::ErrorKind::NotFound=>0,Err(e)=>return Err(e)};if len+line.len() as u64>CAP{match fs::remove_file(&previous){Ok(())=>{},Err(e)if e.kind()==io::ErrorKind::NotFound=>{},Err(e)=>return Err(e)}fs::rename(&current,&previous)?;}let mut options=OpenOptions::new();options.create(true).append(true);
 #[cfg(windows)]{use std::os::windows::fs::OpenOptionsExt;options.custom_flags(0x00200000);}
 let mut file=options.open(&current)?;
 #[cfg(windows)]{use std::os::windows::fs::MetadataExt;let metadata=file.metadata()?;if metadata.file_attributes()&0x400!=0||!single_link(&file)?{return Err(io::Error::new(io::ErrorKind::PermissionDenied,"Reparse or linked log file"))}}
 file.write_all(line.as_bytes())}
#[cfg(test)]mod tests{use super::*;#[test]fn bounded_records_and_delete(){let dir=std::env::temp_dir().join(format!("cm-log-test-{}",std::process::id()));fs::create_dir_all(&dir).unwrap();for _ in 0..40000{append(&dir,"123 1 0 0 0 0\n").unwrap();}for name in ["current.log","previous.log"]{assert!(fs::metadata(dir.join(name)).unwrap().len()<=CAP);}let l=Log::new(dir.clone()).unwrap();l.event(Event::AppOpen);l.delete();drop(l);assert!(!dir.join("current.log").exists());fs::remove_dir_all(dir).unwrap();}}

#[cfg(windows)]fn single_link(file:&std::fs::File)->io::Result<bool>{use std::{mem::zeroed,os::windows::io::AsRawHandle};use windows_sys::Win32::Storage::FileSystem::*;let mut info:BY_HANDLE_FILE_INFORMATION=unsafe{zeroed()};if unsafe{GetFileInformationByHandle(file.as_raw_handle(),&mut info)}==0{return Err(io::Error::last_os_error())}Ok(info.nNumberOfLinks==1)}

// Export only the fixed numeric schema. Imported or corrupted text is refused.
fn export_files(directory:&Path)->io::Result<PathBuf>{
 let mut content=String::from("Clear Mic source candidate diagnostics. No audio. No upload.\nNo automatic installation or settings changes. Separate explicit vendor setup is outside this audio log. This build's native UI, long sessions and NVDA interaction remain unverified.\nEvents: 1 open,2 refresh,3 start,4 cancel,5 model,6 mic-open,7 mic-start,9 cable-armed,10 processed,11 stop,12 worker-ended (close requested, not verified),13 error,14 panic,15 close,18 Windows error,19 dropped,20 I/O error,21 clock ppm+1000,22 render bytes/packets,23 forced process exit requested,24 device cleanup unconfirmed,25 exit reason (0 stopped by the member, 1 session error, 2 window closed, 3 forced exit),26 audio engine restarted in place (count in the five-minute window),33 capture safe reset (frames discarded),34 skipped render packets (cumulative), 35 render skip run (start ms, length, queue bytes at start and last skip).\n");
 for name in ["previous.log","current.log"]{let path=directory.join(name);let mut options=OpenOptions::new();options.read(true);
  #[cfg(windows)]{use std::os::windows::fs::OpenOptionsExt;options.custom_flags(0x00200000);}
  let file=match options.open(&path){Ok(f)=>f,Err(e)if e.kind()==io::ErrorKind::NotFound=>continue,Err(e)=>return Err(e)};
  #[cfg(windows)] {use std::os::windows::fs::MetadataExt;if file.metadata()?.file_attributes()&0x400!=0||!single_link(&file)?{return Err(io::Error::other("Linked log refused"))}}
  let bytes=clear_mic::bounded_read::read(file,CAP)?;if bytes.len() as u64>CAP{return Err(io::Error::other("Oversized log refused"))}
  let text=String::from_utf8(bytes).map_err(io::Error::other)?;
  for line in text.lines(){if !valid_line(line){return Err(io::Error::other("Unexpected diagnostic data refused"))}}
  content.push_str(name);content.push('\n');content.push_str(&text);
 }
 // The newest archived runs, oldest first, so the bundle carries the history a problem may be in.
 let mut archived:Vec<std::path::PathBuf>=fs::read_dir(directory.join("sessions")).map(|rd|rd.flatten().map(|e|e.path()).filter(|p|p.extension().is_some_and(|x|x=="log")).collect()).unwrap_or_default();
 archived.sort();let skip=archived.len().saturating_sub(5);
 for path in archived.into_iter().skip(skip){
  let Ok(file)=OpenOptions::new().read(true).open(&path)else{continue};let Ok(bytes)=clear_mic::bounded_read::read(file,CAP)else{continue};
  let Ok(text)=String::from_utf8(bytes)else{continue};
  if !text.lines().all(valid_line){continue}
  content.push_str(&path.file_name().map(|n|n.to_string_lossy().to_string()).unwrap_or_default());content.push('\n');content.push_str(&text);
 }
 let epoch=SystemTime::now().duration_since(UNIX_EPOCH).map_err(io::Error::other)?.as_nanos();let path=directory.join(format!("diagnostic-export-{epoch}.txt"));let mut file=OpenOptions::new().write(true).create_new(true).open(&path)?;file.write_all(content.as_bytes())?;file.sync_all()?;Ok(path)
}
fn valid_line(line:&str)->bool{if let Some(rest)=line.strip_prefix("v1 utc_ms="){return rest.strip_suffix(" mono_ms=0").is_some_and(|n|!n.is_empty()&&n.bytes().all(|b|b.is_ascii_digit()))}let fields:Vec<_>=line.split(' ').collect();fields.len()==6&&fields.iter().all(|n|!n.is_empty()&&n.bytes().all(|b|b.is_ascii_digit()))}
#[cfg(test)]mod export_tests{use super::*;#[test]fn excludes_unexpected_text(){assert!(valid_line("120 22 5760 14 0 0"));assert!(!valid_line("secret-token 1 2 3 4 5"));assert!(!valid_line("123 1 2 3 4 5 extra"));}#[test]fn ordered_export_contains_prior_event(){let dir=std::env::temp_dir().join(format!("cm-export-{}",std::process::id()));let log=Log::new(dir.clone()).unwrap();log.event(Event::Stop);let export=log.export().unwrap();let text=fs::read_to_string(export).unwrap();assert!(text.contains(" 11 0 0 0 0"));drop(log);fs::remove_dir_all(dir).unwrap();}}

#[cfg(test)]mod archive_tests{use super::*;
 fn tmp(tag:&str)->std::path::PathBuf{let d=std::env::temp_dir().join(format!("cm-diag-{tag}-{}",std::process::id()));let _=fs::remove_dir_all(&d);fs::create_dir_all(&d).unwrap();d}
 #[test]fn trouble_codes_are_recognised(){assert!(is_troubled("10 13 0 0 0 0\n"));assert!(is_troubled("5 33 1 0 0 0\n"));assert!(is_troubled("9 35 1000 20 5760 5760\n"));assert!(!is_troubled("0 1 0 0 0 0\n120 22 5760 14 0 0\n"));assert!(!is_troubled(""));}
 #[test]fn each_run_gets_its_own_file_and_the_previous_one_is_archived(){let d=tmp("rotate");
  fs::write(d.join("current.log"),"v1 utc_ms=1796428800000 mono_ms=0\n10 3 0 0 0 0\n").unwrap();
  rotate_previous(&d).unwrap();
  assert!(!d.join("current.log").exists());
  assert!(d.join("sessions").join("diag-20261205T000000Z.log").exists());
  // A second run archives under its own name instead of overwriting the first.
  fs::write(d.join("current.log"),"v1 utc_ms=1796515200000 mono_ms=0\n10 3 0 0 0 0\n").unwrap();
  rotate_previous(&d).unwrap();
  let names:Vec<String>=fs::read_dir(d.join("sessions")).unwrap().flatten().map(|e|e.file_name().to_string_lossy().to_string()).collect();
  assert_eq!(names.len(),2);
  fs::remove_dir_all(&d).unwrap();}
 #[test]fn retention_keeps_the_newest_files_and_every_troubled_one(){let d=tmp("retain");let s=d.join("sessions");fs::create_dir_all(&s).unwrap();
  for n in 0..25{fs::write(s.join(format!("diag-20261201T{n:02}0000Z.log")),"1 3 0 0 0 0\n").unwrap();}
  fs::write(s.join("diag-20261200T000000Z.log"),"1 13 0 0 0 0\n").unwrap();
  retain_sessions(&d);
  let left:Vec<String>=fs::read_dir(&s).unwrap().flatten().map(|e|e.file_name().to_string_lossy().to_string()).collect();
  assert_eq!(left.len(),KEEP_FILES+1);
  assert!(left.contains(&"diag-20261200T000000Z.log".to_string()),"a troubled run is never deleted");
  assert!(d.join("errors").join("diag-20261200T000000Z.log").exists(),"a troubled run is copied to errors");
  fs::remove_dir_all(&d).unwrap();}
}
#[cfg(test)]mod bounded_export_regressions{use super::*;
#[test]fn rejects_oversize_and_bad_schema_and_keeps_both_logs_ordered(){let dir=std::env::temp_dir().join(format!("cm-export-cap-regression-{}",std::process::id()));fs::create_dir_all(&dir).unwrap();fs::write(dir.join("current.log"),vec![b'1';CAP as usize+1]).unwrap();assert!(export_files(&dir).is_err());fs::write(dir.join("current.log"),b"not numeric diagnostics\n").unwrap();assert!(export_files(&dir).is_err());let previous="1 11 0 0 0 0\n";let current="2 12 0 0 0 0\n";fs::write(dir.join("previous.log"),previous).unwrap();fs::write(dir.join("current.log"),current).unwrap();let path=export_files(&dir).unwrap();let text=fs::read_to_string(path).unwrap();assert!(text.ends_with(&format!("previous.log\n{previous}current.log\n{current}")));fs::remove_dir_all(dir).unwrap();}
}

#[cfg(test)]mod degrade_tests{use super::*;
 #[test]fn failed_stub_counts_and_reports_the_os_code(){let e=io::Error::from_raw_os_error(5);let l=Log::failed_stub(&e);l.event(Event::AppOpen);l.delete();assert_eq!(l.counts(),(0,1));assert_eq!(l.first_error_code(),Some(5));assert!(l.export().is_err());}
 #[test]fn unwritable_log_file_counts_failures_with_code_and_never_stops_the_caller(){
  // A read-only flag does not stop an administrator from writing on Windows, and the CI runner runs
  // elevated, so the append succeeds and there is nothing to count. The test says so and stands down
  // instead of failing the build for a property the runner cannot show.
  if matches!(unsafe{clear_mic::elevated::is_elevated()},Ok(true)){eprintln!("skipped: this process is elevated, so a read-only file is still writable");return}
  let dir=std::env::temp_dir().join(format!("cm-log-ro-{}",std::process::id()));fs::create_dir_all(&dir).unwrap();
  let path=dir.join("current.log");fs::write(&path,b"v1 utc_ms=1 mono_ms=0\n").unwrap();
  let rw=fs::metadata(&path).unwrap().permissions();let mut ro=rw.clone();ro.set_readonly(true);fs::set_permissions(&path,ro).unwrap();
  let l=Log::new(dir.clone()).unwrap();
  for _ in 0..20{l.event(Event::AppOpen);}
  for _ in 0..40{if l.counts().1>0{break}std::thread::sleep(Duration::from_millis(25));}
  let (_,failed)=l.counts();let code=l.first_error_code();
  drop(l);let _=fs::set_permissions(&path,rw);let _=fs::remove_dir_all(&dir);
  assert!(failed>0,"appends to a read-only current.log must be counted, never fatal");
  assert!(code.is_some(),"the OS error code must reach the status line");
 }
}
