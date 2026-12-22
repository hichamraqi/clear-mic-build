//! Session mode. There is one mode: it runs until the user presses Stop or the app exits. No session timers, no diagnostic window.
#[derive(Debug,Clone,Copy,PartialEq,Eq,Default)]pub enum Mode{#[default]Manual}
impl Mode{
 pub fn stop_ms(self)->Option<u64>{None}
 pub fn hard_ms(self)->Option<u64>{None}
 pub fn label(self)->String{"Runs until you press Stop. There is NO timed session cutoff.".into()}
 /// Kept at 2 so the timing-report field "session_mode_0_diag_1_timed_2_manual" keeps its meaning in old and new reports.
 pub fn code(self)->u32{2}
}
#[cfg(test)]mod tests{use super::*;
#[test]fn the_only_mode_has_no_deadline(){let m=Mode::default();assert_eq!(m,Mode::Manual);assert_eq!(m.stop_ms(),None);assert_eq!(m.hard_ms(),None);assert!(m.label().contains("NO timed session cutoff"));assert_eq!(m.code(),2);}
}
