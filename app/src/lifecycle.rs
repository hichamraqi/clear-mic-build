//! Session lifecycle as a small pure state machine. The window asks it before a start or a stop, and reports
//! each worker end once. A repeated stop or a repeated end report is ignored, so teardown can run more than once
//! safely, and a session that ended with an error can be started again.
#[derive(Debug,Clone,Copy,PartialEq,Eq,Default)]
pub enum Phase{#[default]Idle,Running,Stopping}

#[derive(Debug,Default,Clone,Copy,PartialEq,Eq)]
pub struct Lifecycle{phase:Phase,pub starts:u32,pub failures:u32,pub last_failed:bool}
impl Lifecycle{
 pub fn phase(&self)->Phase{self.phase}
 /// Idle to Running. Returns false (and changes nothing) when a session is already running or stopping.
 pub fn start(&mut self)->bool{
  if self.phase!=Phase::Idle{return false}
  self.phase=Phase::Running;self.starts+=1;true
 }
 /// Running to Stopping. Returns false when there is nothing to stop or the stop was already requested.
 pub fn request_stop(&mut self)->bool{
  if self.phase!=Phase::Running{return false}
  self.phase=Phase::Stopping;true
 }
 /// Records that the worker has ended (by itself or after a stop) and returns to Idle.
 /// Returns false when no session was active, so a second report is ignored.
 pub fn worker_finished(&mut self,failed:bool)->bool{
  if self.phase==Phase::Idle{return false}
  self.phase=Phase::Idle;self.last_failed=failed;
  if failed{self.failures+=1}
  true
 }
}
#[cfg(test)]mod tests{use super::*;
 #[test]fn start_error_start_stop_sequence(){
  let mut l=Lifecycle::default();
  assert!(l.start());assert_eq!(l.phase(),Phase::Running);
  assert!(l.worker_finished(true));assert_eq!(l.phase(),Phase::Idle);assert!(l.last_failed);
  assert!(l.start(),"restart after an error must be allowed");assert_eq!(l.phase(),Phase::Running);
  assert!(l.request_stop());assert_eq!(l.phase(),Phase::Stopping);
  assert!(l.worker_finished(false));assert_eq!(l.phase(),Phase::Idle);
  assert!(!l.last_failed);assert_eq!(l.starts,2);assert_eq!(l.failures,1);
 }
 #[test]fn second_start_while_running_is_refused(){let mut l=Lifecycle::default();assert!(l.start());assert!(!l.start());assert_eq!(l.starts,1);assert_eq!(l.phase(),Phase::Running);}
 #[test]fn start_while_stopping_is_refused(){let mut l=Lifecycle::default();assert!(l.start());assert!(l.request_stop());assert!(!l.start());assert_eq!(l.phase(),Phase::Stopping);}
 #[test]fn stop_when_idle_or_twice_is_ignored(){let mut l=Lifecycle::default();assert!(!l.request_stop());assert_eq!(l.phase(),Phase::Idle);assert!(l.start());assert!(l.request_stop());assert!(!l.request_stop());assert_eq!(l.phase(),Phase::Stopping);}
 #[test]fn duplicate_end_report_is_ignored(){let mut l=Lifecycle::default();assert!(l.start());assert!(l.worker_finished(true));assert!(!l.worker_finished(false));assert_eq!(l.failures,1);assert!(l.last_failed);assert_eq!(l.phase(),Phase::Idle);}
 #[test]fn end_report_during_stop_returns_to_idle(){let mut l=Lifecycle::default();assert!(l.start());assert!(l.request_stop());assert!(l.worker_finished(false));assert_eq!(l.phase(),Phase::Idle);}
 #[test]fn repeated_teardown_is_safe(){let mut l=Lifecycle::default();for _ in 0..5{assert!(!l.request_stop());assert!(!l.worker_finished(false));}assert_eq!(l.starts,0);assert_eq!(l.failures,0);}
}
