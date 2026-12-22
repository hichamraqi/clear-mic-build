//! Background1Hz Windows counters. Never read on the audio-frame path.
use std::{sync::{Arc,atomic::{AtomicBool,Ordering}},thread,time::{Duration,Instant},path::PathBuf,mem::zeroed,ptr::null};
use windows_sys::Win32::{Foundation::FILETIME,System::{Performance::*,Threading::{GetCurrentProcess,GetProcessTimes,GetActiveProcessorCount,GetActiveProcessorGroupCount}}};
use clear_mic::cpu_metrics::{History,Sample,process_rate,MAX_CORES};
pub struct Monitor{stop:Arc<AtomicBool>,thread:Option<thread::JoinHandle<()>>}
impl Monitor{pub fn start(path:PathBuf,session:u64)->std::io::Result<Self>{let stop=Arc::new(AtomicBool::new(false));let flag=stop.clone();let thread=thread::Builder::new().name("audio-free-cpu-1hz".into()).spawn(move||run(path,flag,session))?;Ok(Self{stop,thread:Some(thread)})}}
impl Drop for Monitor{fn drop(&mut self){self.stop.store(true,Ordering::Release);if let Some(h)=self.thread.take(){h.thread().unpark();let _=h.join();}}}
/// PDH query: per-core machine counters plus a fixed allowlist of OS audio components
/// (audiodg, System) so external audio CPU can be attributed. No user-app names are read.
struct Query{handle:isize,counters:Vec<(u16,u16,isize)>,procs:[isize;2]}
impl Query{unsafe fn new()->Option<Self>{let mut handle=0;if PdhOpenQueryW(null(),0,&mut handle)!=0{return None}let mut q=Self{handle,counters:Vec::with_capacity(MAX_CORES),procs:[0;2]};
 q.procs=[add_proc(handle,"\\Process(audiodg)\\% Processor Time"),add_proc(handle,"\\Process(System)\\% Processor Time")];
 for group in 0..GetActiveProcessorGroupCount().min(128){for core in 0..GetActiveProcessorCount(group).min(128) as u16{if q.counters.len()>=MAX_CORES{break}let path:Vec<u16>=format!("\\Processor Information({group},{core})\\% Processor Time").encode_utf16().chain(Some(0)).collect();let mut counter=0;if PdhAddEnglishCounterW(handle,path.as_ptr(),0,&mut counter)==0{q.counters.push((group,core,counter));}}}
 if q.counters.is_empty()||PdhCollectQueryData(handle)!=0{return None}Some(q)}
 unsafe fn values(&mut self)->Option<(Vec<(u16,u16,u16)>,Option<u32>,Option<u32>)>{
  if PdhCollectQueryData(self.handle)!=0{return None}let mut values=Vec::with_capacity(self.counters.len());
  // The audio engine may start after the query: retry adding its counter until it exists.
  if self.procs[0]==0{self.procs[0]=add_proc(self.handle,"\\Process(audiodg)\\% Processor Time");}
  if self.procs[1]==0{self.procs[1]=add_proc(self.handle,"\\Process(System)\\% Processor Time");}
  for &(group,core,counter) in &self.counters{let mut value:PDH_FMT_COUNTERVALUE=zeroed();if PdhGetFormattedCounterValue(counter,PDH_FMT_DOUBLE,std::ptr::null_mut(),&mut value)!=0||![PDH_CSTATUS_VALID_DATA,PDH_CSTATUS_NEW_DATA].contains(&value.CStatus){continue}let v=value.Anonymous.doubleValue;if v.is_finite()&&(0.0..=100.01).contains(&v){values.push((group,core,(v.min(100.)*10.).round() as u16));}}
  let n=self.counters.len().max(1) as f64;let proc=|c:isize|->Option<u32>{if c==0{return None}let mut value:PDH_FMT_COUNTERVALUE=zeroed();if PdhGetFormattedCounterValue(c,PDH_FMT_DOUBLE,std::ptr::null_mut(),&mut value)!=0||![PDH_CSTATUS_VALID_DATA,PDH_CSTATUS_NEW_DATA].contains(&value.CStatus){return None}let v=value.Anonymous.doubleValue;if v.is_finite()&&(0.0..=100.01*n).contains(&v){Some((v*10.).round() as u32)}else{None}};
  if values.is_empty(){None}else{Some((values,proc(self.procs[0]),proc(self.procs[1])))}
 }}
/// Add one English PDH counter; 0 when the instance does not exist (yet).
unsafe fn add_proc(handle:isize,path:&str)->isize{let p:Vec<u16>=path.encode_utf16().chain(Some(0)).collect();let mut c=0;if PdhAddEnglishCounterW(handle,p.as_ptr(),0,&mut c)==0{c}else{0}}
impl Drop for Query{fn drop(&mut self){unsafe{PdhCloseQuery(self.handle);}}}
fn process()->Option<u64>{unsafe{let(mut a,mut b,mut k,mut u):(FILETIME,FILETIME,FILETIME,FILETIME)=(zeroed(),zeroed(),zeroed(),zeroed());if GetProcessTimes(GetCurrentProcess(),&mut a,&mut b,&mut k,&mut u)==0{return None}Some((((k.dwHighDateTime as u64)<<32)|k.dwLowDateTime as u64).saturating_add(((u.dwHighDateTime as u64)<<32)|u.dwLowDateTime as u64))}}
fn run(path:PathBuf,stop:Arc<AtomicBool>,session:u64){let began=Instant::now();let mut query=unsafe{Query::new()};let mut history=History::default();history.session(session);if clear_mic::report_store::replace(&path,history.json().as_bytes(),262144).is_err(){return}let mut last=process();let mut time=Instant::now();while !stop.load(Ordering::Acquire){thread::park_timeout(Duration::from_secs(1));if stop.load(Ordering::Acquire){break}let now=Instant::now();if now.duration_since(time)<Duration::from_secs(1){continue}let stage=Instant::now();let current=process();let rate=last.zip(current).and_then(|(a,b)|process_rate(a,b,now.duration_since(time).as_micros().min(u64::MAX as u128) as u64));last=current;time=now;let(cores,audiodg,system)=match query.as_mut().and_then(|q|unsafe{q.values()}){Some(v)=>v,None=>(Vec::new(),None,None)};history.push(Sample{elapsed_ms:began.elapsed().as_millis().min(u64::MAX as u128) as u64,process_one_core_permille:rate,logical_core_permille:cores,audiodg_machine_permille:audiodg,system_machine_permille:system,collection_us:stage.elapsed().as_micros().min(u64::MAX as u128) as u64});let text=history.json();if text.len()<=262144{if clear_mic::report_store::replace(&path,text.as_bytes(),262144).is_err(){break}}else{break}}}
