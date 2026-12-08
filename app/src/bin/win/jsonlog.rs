//! Writes the structured session log (docs/log-schema.md) from the audio loop.
//! Records go through a bounded queue and never block audio. Any failure here only closes the log:
//! audio keeps running. Contains no audio and no text from outside the app.
use clear_mic::session_log::{file_is_error,plan_retention,session_file_name,LogFile,SessionLog,GLOBAL_CAP_BYTES};
use std::{path::PathBuf,time::{Duration,SystemTime,UNIX_EPOCH}};

pub struct JsonLog{log:Option<SessionLog>,pub frames:u64,pub resets:u64,pub skips:u64,began:std::time::Instant}
fn dir()->Option<PathBuf>{std::env::var_os("LOCALAPPDATA").map(|p|PathBuf::from(p).join("ClearMic").join("sessions"))}

fn retention(dir:&std::path::Path){
 let Ok(rd)=std::fs::read_dir(dir)else{return};let mut files=Vec::new();
 for e in rd.flatten(){let name=e.file_name().to_string_lossy().to_string();if !name.starts_with("session-")||!name.ends_with(".jsonl"){continue}
  let Ok(m)=e.metadata()else{continue};let bytes=m.len();let tail=std::fs::read(e.path()).map(|b|{let from=b.len().saturating_sub(2048);String::from_utf8_lossy(&b[from..]).to_string()}).unwrap_or_default();
  files.push(LogFile{started:0,error:file_is_error(&tail),bytes,name});}
 // The name starts with a sortable UTC stamp, so ordering by name is ordering by start time.
 files.sort_by(|a,b|a.name.cmp(&b.name));for (i,f) in files.iter_mut().enumerate(){f.started=i as u64}
 for name in plan_retention(&files,GLOBAL_CAP_BYTES).delete{let _=std::fs::remove_file(dir.join(name));}
}

impl JsonLog{
 pub fn closed()->Self{Self{log:None,frames:0,resets:0,skips:0,began:std::time::Instant::now()}}
 pub fn open(session:u64,flags:&str,config:&str)->Self{
  let mut me=Self::closed();let Some(dir)=dir()else{return me};if std::fs::create_dir_all(&dir).is_err(){return me}
  retention(&dir);
  let secs=SystemTime::now().duration_since(UNIX_EPOCH).map(|d|d.as_secs()).unwrap_or(0);
  let path=dir.join(session_file_name(secs,&format!("{session}")));
  let Ok(mut log)=SessionLog::open(&path,1)else{return me};
  let utc_ms=SystemTime::now().duration_since(UNIX_EPOCH).map(|d|d.as_millis() as u64).unwrap_or(0);
  let build=clear_mic::performance::BUILD;
  log.record("session_begin",|r|r.u("utc_ms",utc_ms).s("build",build).s("commit","").s("exe_sha256","").s("model_sha256","").s("flags",flags).s("config",config).s("system","windows"));
  me.log=Some(log);me
 }
 pub fn heartbeat(&mut self,cap_now:u64,render_bytes:u64,render_pkts:u64,ppm:i64){
  let (frames,skips,resets)=(self.frames,self.skips,self.resets);
  if let Some(l)=&mut self.log{l.record("heartbeat",|r|r.u("frames",frames).u("cap_now",cap_now).u("cap_max",cap_now).u("render_bytes",render_bytes).u("render_pkts",render_pkts).i("ppm",ppm).u("cpu_audio_us",0).u("pf_delta",0).u("handles",0).u("threads",0).u("ws_bytes",0).u("skips",skips).u("resets",resets).s("fg",""));}
 }
 #[allow(clippy::too_many_arguments)]
 pub fn stall(&mut self,wall:Duration,model:Duration,clock:Duration,render:Duration,requeue:Duration,cap_before:u64){
  let frame=self.frames;let us=|d:Duration|d.as_micros().min(u64::MAX as u128) as u64;
  if let Some(l)=&mut self.log{l.record("stall",|r|r.u("frame",frame).u("wall_us",us(wall)).u("total_us",us(wall)).u("model_us",us(model)).u("clock_us",us(clock)).u("render_us",us(render)).u("requeue_us",us(requeue)).u("cap_before",cap_before).u("cap_after",0).u("rq_pkts",0).u("thread_dt_us",0).u("pf_delta",0).u("timer_100ns",0).s("fg",""));}
 }
 /// Writes the terminal record. `result` is the audio session outcome.
 pub fn finish(&mut self,result:&Result<(),String>){
  let (frames,resets,skips)=(self.frames,self.resets,self.skips);let ms=self.began.elapsed().as_millis() as u64;
  let Some(l)=&mut self.log else{return};
  match result{
   Ok(())=>{l.record("stop",|r|r.u("code",0).s("text","Stopped by the member").s("stage","none").b("first_error",false).b("teardown_error",false).u("frames",frames).u("resets",resets).u("skips",skips).s("restart","none"));}
   Err(e)=>{let code=clear_mic::policy::StopReason::ALL.iter().find(|r|r.status()==*e).map(|r|r.code() as u64).unwrap_or(1);
    // Keep only text the app itself produced for known reasons; other error text is replaced.
    let text=clear_mic::policy::StopReason::ALL.iter().find(|r|r.status()==*e).map(|r|r.status()).unwrap_or_else(||"Stopped on an error".to_string());
    l.record("stop",|r|r.u("code",code).s("text",&text).s("stage","run").b("first_error",true).b("teardown_error",false).u("frames",frames).u("resets",resets).u("skips",skips).s("restart","none"));}
  }
  l.record("session_end",|r|r.u("frames",frames).u("duration_ms",ms).s("outcome",if result.is_ok(){"stopped"}else{"error"}).u("skipped_records",0));
 }
}
