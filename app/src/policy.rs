//! Pure safety policy shared by the audio loop and platform-independent tests.
/// Rolling window (ms) in which late frames are counted by `Budget`.
pub const BUDGET_WINDOW_MS:u64=1000;
/// Late frames inside `BUDGET_WINDOW_MS` that make `Budget` ask for recovery.
pub const BUDGET_LATE_LIMIT:usize=3;
/// Accumulated lateness (ms) after which `Debt` asks for recovery.
pub const DEBT_LIMIT_MS:f64=1000.0;
/// Consecutive late frames (about one wall second of 10 ms frames) after which `Debt` asks for recovery.
pub const DEBT_RUN_LIMIT:u32=100;
/// Nominal frame period in milliseconds (the `Budget` tick).
pub const FRAME_PERIOD_MS:u64=10;
#[derive(Default)]pub struct Budget { pub late:u64, tick:u64, recent:std::collections::VecDeque<u64> }
impl Budget {
 pub fn frame(&mut self,elapsed_ms:f64)->Result<(),&'static str>{self.tick+=1;self.frame_at(elapsed_ms,self.tick*FRAME_PERIOD_MS)}
 pub fn frame_at(&mut self,elapsed_ms:f64,monotonic_ms:u64)->Result<(),&'static str>{
  if !elapsed_ms.is_finite()||elapsed_ms<0.{return Err("Invalid processing time")}
  while self.recent.front().is_some_and(|&t|monotonic_ms.saturating_sub(t)>=BUDGET_WINDOW_MS){self.recent.pop_front();}
  if elapsed_ms>FRAME_BUDGET_MS{self.late+=1;self.recent.push_back(monotonic_ms);}
  if self.recent.len()>=BUDGET_LATE_LIMIT{Err("Three processing deadlines in rolling second; session recovery required")}else{Ok(())}
 }
}
/// v33 debt-based lateness policy: an isolated stall (for example one 80-90 ms Windows pause) is tolerated and
/// repaid by the following on-time frames; only sustained overrun stops the session.
#[derive(Default)]pub struct Debt { pub late:u64, debt_ms:f64, run:u32 }
impl Debt {
 pub fn frame(&mut self,elapsed_ms:f64)->Result<(),&'static str>{
  if !elapsed_ms.is_finite()||elapsed_ms<0.{return Err("Invalid processing time")}
  if elapsed_ms>FRAME_BUDGET_MS{self.late+=1;self.run+=1}else{self.run=0}
  self.debt_ms=(self.debt_ms+elapsed_ms-FRAME_BUDGET_MS).max(0.);
  if self.debt_ms>DEBT_LIMIT_MS{return Err("Accumulated processing lateness exceeded one second of debt; session recovery required")}
  if self.run>=DEBT_RUN_LIMIT{return Err("Processing lateness sustained beyond one wall second; session recovery required")}
  Ok(())
 }
}
/// Capture ring length in 10 ms frames (320 ms). A short stall is recovered from the buffer: the
/// backlog plays late instead of stopping the session or discarding audio. A safe reset starts above
/// SAFE_RESET_THRESHOLD (240 ms); only a backlog that large is cut to the newest frames.
pub const CAPTURE_RING:usize=32;
pub const SAFE_RESET_THRESHOLD:usize=24;
/// Newest completed frames kept on a safe reset; older completed frames are requeued unprocessed.
pub const KEEP_NEWEST:usize=2;
/// The fourth safe reset inside 30 s stops the session.
pub const STORM_RESETS_BEFORE_STOP:u32=3;
/// Render ring length in 10 ms blocks (120 ms).
pub const RENDER_BLOCKS:usize=12;
/// Consecutive skipped render packets before the render sink stops.
pub const RENDER_SKIP_LIMIT:u32=100;
/// Peak ceiling of the approved output limiter (linear). Checked by the self-test.
pub const PEAK_CEILING:f32=0.89;
/// Time budget of one processed 10 ms frame, in milliseconds.
pub const FRAME_BUDGET_MS:f64=10.0;

/// Stable stop reasons. Codes are part of the user-facing "[R-<code>]" tag and must never be renumbered.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum StopReason{CaptureBacklog,CaptureStorm,OutputBacklog,DeviceRemoved}
impl StopReason{
 pub const ALL:[StopReason;4]=[StopReason::CaptureBacklog,StopReason::CaptureStorm,StopReason::OutputBacklog,StopReason::DeviceRemoved];
 pub fn code(self)->u32{match self{Self::CaptureBacklog=>10,Self::CaptureStorm=>11,Self::OutputBacklog=>12,Self::DeviceRemoved=>13}}
 pub fn from_code(code:u32)->Option<Self>{Self::ALL.into_iter().find(|r|r.code()==code)}
 pub fn text(self)->&'static str{match self{
  Self::CaptureBacklog=>"Capture backlog filled the 160ms ring; stopping rather than skipping or changing quality",
  Self::CaptureStorm=>"Capture backlog refilled repeatedly within 30s of safe resets; stopping rather than reset-churning",
  Self::OutputBacklog=>"Virtual output took no audio for 100 packets in a row (about one second); stopping rather than dropping audio longer",
  Self::DeviceRemoved=>"A microphone or output device was removed or reported an error; the session stopped cleanly and can be started again"}}
 /// Text shown to the member, ending with the stable code.
 pub fn status(self)->String{format!("{} [R-{}]",self.text(),self.code())}
}

/// A device-arrival/removal or WinMM error report ends the session with its own stable code. `removed` is true when the
/// device in use disappeared or a WinMM call returned an error code; unrelated device changes are ignored.
pub fn decide_device_event(in_use_removed_or_failed:bool)->Option<StopReason>{if in_use_removed_or_failed{Some(StopReason::DeviceRemoved)}else{None}}

/// A0 scheduling switches. Each is on by default and has a `--no-...` flag so the owner can A/B test it
/// (docs/stall-experiments.md). The Windows code that applies them lives in `bin/win/timing.rs`.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct TimingSwitches{pub timer_resolution:bool,pub power_throttle_optout:bool,pub event_capture:bool,pub mmcss_pro_audio:bool}
impl Default for TimingSwitches{fn default()->Self{Self{timer_resolution:true,power_throttle_optout:true,event_capture:true,mmcss_pro_audio:false}}}
impl TimingSwitches{
 pub fn from_args<I,S>(args:I)->Self where I:IntoIterator<Item=S>,S:AsRef<str>{
  let mut t=Self::default();
  for a in args{match a.as_ref(){"--no-timer-resolution"=>t.timer_resolution=false,"--no-power-throttle-optout"=>t.power_throttle_optout=false,"--no-event-capture"=>t.event_capture=false,"--mmcss-pro-audio"=>t.mmcss_pro_audio=true,_=>{}}}
  t
 }
 /// MMCSS task name for the audio thread. "Audio" stays the default; "Pro Audio" is an opt-in experiment.
 pub fn mmcss_task(&self)->&'static str{if self.mmcss_pro_audio{"Pro Audio"}else{"Audio"}}
 /// One line for the session log and the status text.
 pub fn describe(&self)->String{format!("timer_resolution_1ms={} power_throttle_optout={} event_capture={} mmcss_task={}",self.timer_resolution,self.power_throttle_optout,self.event_capture,self.mmcss_task())}
}

/// What the capture loop does with the completed-frame count it observed this pass.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum CaptureAction{Proceed,SafeReset{discard:usize},Stop(StopReason)}
/// Pure decision. `resets_before` is the number of safe resets already made inside the current 30 s window.
pub fn decide_capture_action(completed:usize,resets_before:u32)->CaptureAction{
 if completed>=CAPTURE_RING{return CaptureAction::Stop(StopReason::CaptureBacklog)}
 if completed<=SAFE_RESET_THRESHOLD{return CaptureAction::Proceed}
 if resets_before>=STORM_RESETS_BEFORE_STOP{return CaptureAction::Stop(StopReason::CaptureStorm)}
 CaptureAction::SafeReset{discard:completed-KEEP_NEWEST}
}
pub fn queues(captured_done:usize,output_in_use:bool)->Result<(),StopReason>{
 if captured_done>=CAPTURE_RING{return Err(StopReason::CaptureBacklog)}
 if output_in_use{return Err(StopReason::OutputBacklog)}
 Ok(())
}
/// One run of consecutive skipped render packets. Logged when it ends.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct SkipRun{pub start_ms:u64,pub len:u32,pub queued_start:u32,pub queued_last:u32}

/// Render-side skip accounting. A skipped packet is a 10 ms block dropped because the output ring is full.
/// Short runs happen under a brief stall; RENDER_SKIP_LIMIT skips in a row stop the session (OutputBacklog).
#[derive(Default,Debug)]
pub struct RenderSkips{pub total:u64,pub longest:u32,pub last_ms:Option<u64>,run:u32,run_start_ms:u64,queued_start:u32,queued_last:u32}
impl RenderSkips{
 /// Records one skipped packet at `now_ms` while the output queue holds `queued_bytes`.
 pub fn skipped(&mut self,now_ms:u64,queued_bytes:u32)->Result<(),StopReason>{
  if self.run==0{self.run_start_ms=now_ms;self.queued_start=queued_bytes;}
  self.run=self.run.saturating_add(1);self.queued_last=queued_bytes;
  self.total+=1;self.last_ms=Some(now_ms);self.longest=self.longest.max(self.run);
  if self.run>=RENDER_SKIP_LIMIT{Err(StopReason::OutputBacklog)}else{Ok(())}
 }
 /// Ends the current run, if any, and returns it for logging. Called when a packet is delivered and when stopping.
 pub fn close_run(&mut self)->Option<SkipRun>{
  if self.run==0{return None}
  let r=SkipRun{start_ms:self.run_start_ms,len:self.run,queued_start:self.queued_start,queued_last:self.queued_last};
  self.run=0;Some(r)
 }
}

#[cfg(test)]mod tests{use super::*;
 #[test]fn under_budget_stays_running(){let mut b=Budget::default();for _ in 0..10000{assert!(b.frame(1.5).is_ok());}assert_eq!(b.late,0);}
 #[test]fn third_late_stops(){let mut b=Budget::default();assert!(b.frame(11.).is_ok());assert!(b.frame(1.).is_ok());assert!(b.frame(12.).is_ok());assert!(b.frame(20.).is_err());}
 #[test]fn old_late_frames_expire(){let mut b=Budget::default();for _ in 0..10{assert!(b.frame(11.).is_ok());for _ in 0..101{assert!(b.frame(1.).is_ok());}}assert_eq!(b.late,10);}
 #[test]fn exact_deadline_not_late(){let mut b=Budget::default();assert!(b.frame(10.).is_ok());assert_eq!(b.late,0);}
 #[test]fn invalid_timing_rejected(){assert!(Budget::default().frame(f64::NAN).is_err());assert!(Budget::default().frame(-1.).is_err());}
 #[test]fn debt_tolerates_single_long_stall_and_repays(){let mut d=Debt::default();for _ in 0..500{assert!(d.frame(2.).is_ok());}assert!(d.frame(90.).is_ok());for _ in 0..500{assert!(d.frame(2.).is_ok());}assert_eq!(d.late,1);}
 #[test]fn debt_tolerates_scattered_spikes(){let mut d=Debt::default();for n in 0..100_000u32{let ms=if n%200==0{40.}else{2.};assert!(d.frame(ms).is_ok());}}
 #[test]fn debt_stops_sustained_one_second_of_late_frames(){let mut d=Debt::default();let mut stopped=None;for n in 0..200{if d.frame(10.5).is_err(){stopped=Some(n);break;}}assert_eq!(stopped,Some(99));}
 #[test]fn debt_stops_large_accumulated_overrun(){let mut d=Debt::default();let mut stopped=false;for n in 0..2000{let ms=if n%2==0{40.}else{2.};if d.frame(ms).is_err(){stopped=true;break;}}assert!(stopped);}
 #[test]fn debt_exact_deadline_not_late_and_invalid_rejected(){let mut d=Debt::default();assert!(d.frame(10.).is_ok());assert_eq!(d.late,0);assert!(Debt::default().frame(f64::NAN).is_err());assert!(Debt::default().frame(-1.).is_err());}
 #[test]fn queue_boundaries(){assert!(queues(31,false).is_ok());assert_eq!(queues(32,false),Err(StopReason::CaptureBacklog));assert_eq!(queues(0,true),Err(StopReason::OutputBacklog));}
 #[test]fn stop_codes_are_stable_and_round_trip(){assert_eq!(StopReason::CaptureBacklog.code(),10);assert_eq!(StopReason::CaptureStorm.code(),11);assert_eq!(StopReason::OutputBacklog.code(),12);for r in StopReason::ALL{assert_eq!(StopReason::from_code(r.code()),Some(r));assert!(r.status().ends_with(&format!("[R-{}]",r.code())));}assert_eq!(StopReason::from_code(0),None);assert_eq!(StopReason::from_code(99),None);}
 #[test]fn normal_jitter_never_resets(){for n in 0..=SAFE_RESET_THRESHOLD{assert_eq!(decide_capture_action(n,0),CaptureAction::Proceed);}}
 #[test]fn stall_280ms_resets_once_and_keeps_two_newest(){
  // A 280 ms processing stall lets about 28 frames complete (10 ms each), past the 240 ms reset line.
  let completed=28;assert_eq!(decide_capture_action(completed,0),CaptureAction::SafeReset{discard:26});
  // After discarding 26 frames, only the 2 newest remain and the session continues.
  assert_eq!(decide_capture_action(KEEP_NEWEST,0),CaptureAction::Proceed);}
 #[test]fn stall_30ms_requeue_x6(){for _ in 0..6{assert_eq!(decide_capture_action(5,0),CaptureAction::Proceed);}}
 #[test]fn reset_storm_4_in_30s(){assert_eq!(decide_capture_action(25,0),CaptureAction::SafeReset{discard:23});assert_eq!(decide_capture_action(25,2),CaptureAction::SafeReset{discard:23});assert_eq!(decide_capture_action(25,3),CaptureAction::Stop(StopReason::CaptureStorm));}
 #[test]fn full_ring_stops_even_without_resets(){assert_eq!(decide_capture_action(CAPTURE_RING,0),CaptureAction::Stop(StopReason::CaptureBacklog));}
 #[test]fn render_ring_and_skip_limits_are_bounded(){assert!((12..=16).contains(&RENDER_BLOCKS));assert_eq!(RENDER_SKIP_LIMIT,100);}
 #[test]fn scenario_stall_25ms_every_500ms_never_resets(){let mut d=Debt::default();for _ in 0..200{for f in 0..50{let ms=if f==0{25.}else{2.};assert!(d.frame(ms).is_ok());}
  // A 25 ms stall leaves 2-3 completed capture frames: normal jitter, no safe reset.
  assert_eq!(decide_capture_action(3,0),CaptureAction::Proceed);}assert_eq!(d.late,200);}
 #[test]fn scenario_freeze_120ms_is_buffered_not_reset(){let mut d=Debt::default();assert!(d.frame(120.).is_ok());
  // A 120 ms stall leaves ~12 completed frames: under the 240 ms reset line the backlog plays late, nothing is discarded.
  assert_eq!(decide_capture_action(12,0),CaptureAction::Proceed);
  // 110 ms of debt at 8 ms repaid per on-time frame clears within 20 frames.
  for _ in 0..20{assert!(d.frame(2.).is_ok());}assert_eq!(d.frame(2.).map(|_|d.debt_ms),Ok(0.));}
 #[test]fn scenario_freeze_800ms_stops_on_full_capture_ring(){assert!(Debt::default().frame(800.).is_ok());assert_eq!(decide_capture_action(CAPTURE_RING,0),CaptureAction::Stop(StopReason::CaptureBacklog));}
 #[test]fn scenario_timer_15ms_arrivals_keep_up(){let mut d=Debt::default();for _ in 0..1000{assert!(d.frame(2.).is_ok());assert_eq!(decide_capture_action(1,0),CaptureAction::Proceed);}assert_eq!(d.late,0);}
 #[test]fn render_jam_300ms_is_tolerated(){let mut s=RenderSkips::default();for n in 0..30u64{assert!(s.skipped(1000+n*10,4000).is_ok());}assert_eq!(s.close_run(),Some(SkipRun{start_ms:1000,len:30,queued_start:4000,queued_last:4000}));assert_eq!(s.total,30);assert_eq!(s.longest,30);}
 #[test]fn render_jam_1200ms_stops_as_output_backlog(){let mut s=RenderSkips::default();let mut stopped=None;for n in 0..120u64{if let Err(r)=s.skipped(n*10,0){stopped=Some((n,r));break;}}assert_eq!(stopped,Some((99,StopReason::OutputBacklog)));assert_eq!(s.close_run().map(|r|r.len),Some(100));assert_eq!(StopReason::OutputBacklog.code(),12);}
 #[test]fn delivered_packet_ends_run_and_resets_count(){let mut s=RenderSkips::default();for n in 0..50u64{assert!(s.skipped(n,1).is_ok());}assert_eq!(s.close_run().map(|r|r.len),Some(50));assert_eq!(s.close_run(),None);for n in 0..99u64{assert!(s.skipped(100+n,2).is_ok());}assert_eq!(s.longest,99);assert_eq!(s.total,149);assert_eq!(s.last_ms,Some(198));}

 #[test]fn device_removed_stops_with_reason_and_session_restarts(){
  assert_eq!(StopReason::DeviceRemoved.code(),13);
  assert_eq!(decide_device_event(false),None);
  let r=decide_device_event(true).unwrap();assert!(r.status().ends_with("[R-13]"));
  let mut l=crate::lifecycle::Lifecycle::default();assert!(l.start());assert!(l.worker_finished(true));
  assert!(l.start(),"app stays usable after a device removal");
 }
 #[test]fn scenario_timer_resolution_15ms_loop_keeps_deadlines(){
  // Worst case of the default 15.6 ms Windows timer tick: the loop wakes every 15.6 ms, so up to 2 new 10 ms frames are
  // completed per wake and all are processed in that wake (about 2 ms each). The backlog never reaches the reset line.
  let mut d=Debt::default();let mut backlog=0usize;let mut owed_ms=0.0f64;
  for _ in 0..5000{owed_ms+=15.6;let new=(owed_ms/10.) as usize;owed_ms-=new as f64*10.;backlog+=new;
   assert_eq!(decide_capture_action(backlog,0),CaptureAction::Proceed,"backlog {backlog}");
   while backlog>0{assert!(d.frame(2.).is_ok());backlog-=1;}}
 }

 #[test]fn timing_switches_default_on_and_flags_turn_each_off(){
  assert_eq!(TimingSwitches::from_args(Vec::<String>::new()),TimingSwitches::default());
  let a=TimingSwitches::from_args(["x","--no-timer-resolution"]);assert!(!a.timer_resolution&&a.power_throttle_optout);
  let b=TimingSwitches::from_args(["--no-power-throttle-optout"]);assert!(b.timer_resolution&&!b.power_throttle_optout);
  assert_eq!(TimingSwitches::from_args(["--mmcss-pro-audio"]).mmcss_task(),"Pro Audio");
  assert!(!TimingSwitches::from_args(["--no-event-capture"]).event_capture);
  assert_eq!(TimingSwitches::default().describe(),"timer_resolution_1ms=true power_throttle_optout=true event_capture=true mmcss_task=Audio");
 }
}
