//! A0: timer resolution and power-throttling opt-out for the whole process. Each part has an off switch
//! (`policy::TimingSwitches`). Nothing here changes audio samples. Not yet tested on real Windows.
use clear_mic::policy::TimingSwitches;
use windows_sys::Win32::{Media::{timeBeginPeriod,timeEndPeriod},System::Threading::{GetCurrentProcess,SetProcessInformation,ProcessPowerThrottling,PROCESS_POWER_THROTTLING_CURRENT_VERSION,PROCESS_POWER_THROTTLING_EXECUTION_SPEED,PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,PROCESS_POWER_THROTTLING_STATE}};

/// Result of applying the switches; dropping it ends the 1 ms timer request.
pub struct Applied{timer_period:bool,pub timer_ok:bool,pub throttle_ok:bool,pub switches:TimingSwitches}
static BITS:std::sync::atomic::AtomicU32=std::sync::atomic::AtomicU32::new(0);
/// Bits for the session log (event 36): 1 timer requested, 2 timer applied, 4 throttle opt-out requested, 8 applied.
pub fn bits()->u32{BITS.load(std::sync::atomic::Ordering::Relaxed)}
impl Applied{
 fn publish(&self){let b=self.switches.timer_resolution as u32|(self.timer_ok as u32)<<1|(self.switches.power_throttle_optout as u32)<<2|(self.throttle_ok as u32)<<3;BITS.store(b,std::sync::atomic::Ordering::Relaxed);}
 pub fn describe(&self)->String{format!("{}; timer_applied={} power_throttle_applied={}",self.switches.describe(),self.timer_ok,self.throttle_ok)}
}
impl Drop for Applied{fn drop(&mut self){if self.timer_period{unsafe{timeEndPeriod(1);}}}}

pub fn apply(switches:TimingSwitches)->Applied{
 let mut a=Applied{timer_period:false,timer_ok:false,throttle_ok:false,switches};
 unsafe{
  if switches.timer_resolution{a.timer_ok=timeBeginPeriod(1)==0;a.timer_period=a.timer_ok;}
  if switches.power_throttle_optout{
   // ControlMask selects what we control, StateMask 0 turns the throttling OFF for those items.
   let state=PROCESS_POWER_THROTTLING_STATE{Version:PROCESS_POWER_THROTTLING_CURRENT_VERSION,ControlMask:PROCESS_POWER_THROTTLING_EXECUTION_SPEED|PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,StateMask:0};
   a.throttle_ok=SetProcessInformation(GetCurrentProcess(),ProcessPowerThrottling,&state as *const _ as *const core::ffi::c_void,core::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32)!=0;
  }
 }
 a.publish();
 a
}
