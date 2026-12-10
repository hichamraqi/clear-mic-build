//! Stop-stall failsafe policy. There are no session timers: a session runs until Stop. This only decides when a Stop that
//! has hung (the worker did not finish releasing devices) forces the process out. No device/process actions here.
#[derive(Debug,Clone,Copy,PartialEq,Eq)]pub enum Action{Continue,ForceExit}
/// A requested Stop that has not finished after 5 seconds forces the exit. Nothing else ever does.
pub fn action_for(_mode:clear_mic::session::Mode,_elapsed:u64,stopping:Option<u64>,ended:bool)->Action{
 if ended{return Action::Continue}
 if stopping.is_some_and(|n|n>=5000){return Action::ForceExit}
 Action::Continue
}
#[cfg(test)]mod tests{use super::*;use clear_mic::session::Mode;
 #[test]fn a_session_runs_across_days_until_stop(){for t in [0,80_000,90_000,14_400_000,86_400_000,u64::MAX]{assert_eq!(action_for(Mode::Manual,t,None,false),Action::Continue);assert_eq!(action_for(Mode::Manual,t,Some(4999),false),Action::Continue);}}
 #[test]fn a_hung_stop_forces_exit_at_five_seconds(){assert_eq!(action_for(Mode::Manual,10,Some(5000),false),Action::ForceExit);assert_eq!(action_for(Mode::Manual,10,Some(4999),false),Action::Continue);}
 #[test]
 fn finished_worker_never_forces_exit(){assert_eq!(action_for(Mode::Manual,u64::MAX,Some(u64::MAX),true),Action::Continue);}
}
