//! Arms the existing Stop-stall watchdog before device teardown on return or unwind.
/// Declare AFTER device ownership so reverse drop order arms Stop first.
pub struct StopOnExit<'a>(&'a std::sync::atomic::AtomicBool);
impl<'a>StopOnExit<'a>{pub fn new(flag:&'a std::sync::atomic::AtomicBool)->Self{Self(flag)}}
impl Drop for StopOnExit<'_>{fn drop(&mut self){self.0.store(true,std::sync::atomic::Ordering::Release);}}
#[cfg(test)]mod tests{use super::*;use std::sync::atomic::{AtomicBool,Ordering};
struct Device<'a>(&'a AtomicBool);impl Drop for Device<'_>{fn drop(&mut self){assert!(self.0.load(Ordering::Acquire),"Watchdog must be armed before device close");}}
#[test]fn early_error_arms_before_device_drop(){let flag=AtomicBool::new(false);let run=||->Result<(),()>{let _device=Device(&flag);let _arm=StopOnExit::new(&flag);Err(())};assert!(run().is_err());assert!(flag.load(Ordering::Acquire));}
#[test]fn panic_arms_before_device_drop(){let flag=AtomicBool::new(false);let r=std::panic::catch_unwind(||{let _device=Device(&flag);let _arm=StopOnExit::new(&flag);panic!("synthetic")});assert!(r.is_err());assert!(flag.load(Ordering::Acquire));}
#[test]fn normal_finish_and_existing_stop_are_idempotent(){for v in [false,true]{let flag=AtomicBool::new(v);{let _device=Device(&flag);let _arm=StopOnExit::new(&flag);}assert!(flag.load(Ordering::Acquire));}}
}

/// A worker that never launched cannot own devices. Retire its watchdog before
/// allowing another session, and leave Stop set. Call only on spawn failure.
pub fn launch_failed(stop:&std::sync::atomic::AtomicBool,ended:&std::sync::atomic::AtomicBool){stop.store(true,std::sync::atomic::Ordering::Release);ended.store(true,std::sync::atomic::Ordering::Release);}
#[cfg(test)]mod launch_tests{use super::*;use std::sync::atomic::{AtomicBool,Ordering};
#[test]fn failed_launch_stops_and_retires_watchdog(){for s in [false,true]{for e in [false,true]{let stop=AtomicBool::new(s);let ended=AtomicBool::new(e);launch_failed(&stop,&ended);assert!(stop.load(Ordering::Acquire));assert!(ended.load(Ordering::Acquire));}}}
#[test]fn failure_is_idempotent(){let s=AtomicBool::new(false);let e=AtomicBool::new(false);for _ in 0..10{launch_failed(&s,&e);}assert!(s.load(Ordering::Acquire)&&e.load(Ordering::Acquire));}
}
