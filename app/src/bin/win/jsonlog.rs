//! Writes the structured session log (docs/log-schema.md) from the audio loop.
//! Records go through a bounded queue and never block audio. Any failure here only closes the log:
//! audio keeps running. Contains no audio and no text from outside the app.
use clear_mic::session_log::{file_is_error,plan_retention,session_file_name,LogFile,SessionLog,GLOBAL_CAP_BYTES};
use std::{path::PathBuf,time::{Duration,SystemTime,UNIX_EPOCH}};

pub struct JsonLog{log:Option<SessionLog>,pub frames:u64,pub resets:u64,pub skips:u64,began:std::time::Instant}
/// One second of voice-path instrumentation for the `voice` record. RMS/peak are x1e6 fixed point.
#[derive(Default)]
pub struct VoiceRec{pub frames:u64,pub gate_permille:u64,pub gate_open:bool,pub gate_floor_e6:u64,pub gate_rms_e6:u64,pub raw_rms_e6:u64,pub raw_peak_e6:u64,pub den_rms_e6:u64,pub den_peak_e6:u64,pub cin_rms_e6:u64,pub cin_peak_e6:u64,pub cout_rms_e6:u64,pub cout_peak_e6:u64,pub out_rms_e6:u64,pub out_peak_e6:u64,pub chunks:u64,pub late:u64,pub starves:u64,pub alive:bool,pub warming:bool,pub in_drop:u64,pub out_drop:u64,pub vq_samples:u64,pub inq_samples:u64,pub outq_samples:u64}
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
 /// One per-second voice-path instrumentation record. Levels are aggregates, never samples.
 pub fn voice(&mut self,v:&VoiceRec){
  if let Some(l)=&mut self.log{l.record("voice",|r|r.u("frames",v.frames).u("gate_permille",v.gate_permille).b("gate_open",v.gate_open).u("gate_floor_e6",v.gate_floor_e6).u("gate_rms_e6",v.gate_rms_e6).u("raw_rms_e6",v.raw_rms_e6).u("raw_peak_e6",v.raw_peak_e6).u("den_rms_e6",v.den_rms_e6).u("den_peak_e6",v.den_peak_e6).u("cin_rms_e6",v.cin_rms_e6).u("cin_peak_e6",v.cin_peak_e6).u("cout_rms_e6",v.cout_rms_e6).u("cout_peak_e6",v.cout_peak_e6).u("out_rms_e6",v.out_rms_e6).u("out_peak_e6",v.out_peak_e6).u("chunks",v.chunks).u("late",v.late).u("starves",v.starves).b("alive",v.alive).b("warming",v.warming).u("in_drop",v.in_drop).u("out_drop",v.out_drop).u("vq_samples",v.vq_samples).u("inq_samples",v.inq_samples).u("outq_samples",v.outq_samples));}
 }
 /// The voice status note text, written when it changes (the screen line is not NVDA-readable in time).
 pub fn status_note(&mut self,text:&str){
  if let Some(l)=&mut self.log{l.record("status_note",|r|r.s("text",text));}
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
