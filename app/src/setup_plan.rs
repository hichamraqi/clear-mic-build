//! Pure setup/rollback policy. No process launch, registry, network or device writes.
//! Fresh driver installation is deliberately not an available action in v8.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum ExistingCable{Absent,Unverified,VerifiedUnique}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Plan{Blocked(&'static str),UsePreexistingWithoutChangingDefaults}
pub fn plan(cable:ExistingCable,normal_user:bool)->Plan{
 if !normal_user{return Plan::Blocked("Audio and logs must run as the ordinary user, never elevated")}
 match cable{
  ExistingCable::Absent=>Plan::Blocked("Fresh setup disabled: default/NVDA protection, exact rollback, driver trust and distribution clearance are not verified"),
  ExistingCable::Unverified=>Plan::Blocked("Existing device identity/signature is not verified; no default or speaker fallback"),
  ExistingCable::VerifiedUnique=>Plan::UsePreexistingWithoutChangingDefaults,
 }
}
#[derive(Debug,PartialEq,Eq)]pub enum RollbackAction{StopAudio,KeepPreexistingCable,RemoveOwnedAppAfterStop,Blocked(&'static str)}
pub fn rollback(owns_app:bool,claims_driver_install:bool)->Vec<RollbackAction>{
 if claims_driver_install{return vec![RollbackAction::Blocked("v8 cannot install a driver; unexpected journal state requires review, never broad device deletion")]}
 let mut actions=vec![RollbackAction::StopAudio,RollbackAction::KeepPreexistingCable];
 if owns_app{actions.push(RollbackAction::RemoveOwnedAppAfterStop)}actions
}
#[cfg(test)]mod tests{use super::*;
 #[test]fn no_install_path(){for cable in [ExistingCable::Absent,ExistingCable::Unverified,ExistingCable::VerifiedUnique]{for admin in [false,true]{let p=plan(cable,!admin);assert!(matches!(p,Plan::Blocked(_))||cable==ExistingCable::VerifiedUnique&&!admin);}}}
 #[test]fn absent_never_suggests_manual_configuration(){assert!(matches!(plan(ExistingCable::Absent,true),Plan::Blocked(_)));}
 #[test]fn leaves_existing_driver_alone(){assert_eq!(rollback(true,false),vec![RollbackAction::StopAudio,RollbackAction::KeepPreexistingCable,RollbackAction::RemoveOwnedAppAfterStop]);}
 #[test]fn unowned_app_is_never_removed(){assert!(!rollback(false,false).contains(&RollbackAction::RemoveOwnedAppAfterStop));}
 #[test]fn unknown_install_state_fails_closed(){assert!(matches!(rollback(true,true).as_slice(),[RollbackAction::Blocked(_)]));}
}
