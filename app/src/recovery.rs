//! Source-only recovery planning. No setter, driver removal, process launch, or I/O.
//! A plan is NOT evidence that Windows restored anything.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow { Render, Capture }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role { Console, Multimedia, Communications }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DefaultSlot { pub flow: Flow, pub role: Role, pub endpoint: String }
#[derive(Clone, Debug)]
pub struct Baseline { pub machine: String, pub transaction: String, pub slots: Vec<DefaultSlot> }
#[derive(Clone, Debug)]
pub struct Endpoint { pub id: String, pub active: bool, pub preexisting: bool }
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    NoChange,
    // An executor would still need authority and a tested Windows mechanism.
    ProposeRestore(Vec<DefaultSlot>),
    Blocked(&'static str),
}
fn complete(slots: &[DefaultSlot]) -> bool {
    slots.len()==6 && [Flow::Render,Flow::Capture].iter().all(|f|
        [Role::Console,Role::Multimedia,Role::Communications].iter().all(|r|
            slots.iter().filter(|s|s.flow==*f && s.role==*r && !s.endpoint.is_empty()).count()==1))
}
/// Only propose restoring a changed slot if it currently names an endpoint
/// attributed to this transaction. Never overwrite an unrelated user's change.
/// The target must be the exact active preexisting endpoint, never a name match.
pub fn plan_restore(base: &Baseline, machine: &str, transaction: &str,
    current: &[DefaultSlot], endpoints: &[Endpoint], introduced: &[String]) -> Decision {
    if base.machine.is_empty() || base.transaction.is_empty() || base.machine!=machine || base.transaction!=transaction {
        return Decision::Blocked("Baseline machine/transaction mismatch");
    }
    if !complete(&base.slots) || !complete(current) { return Decision::Blocked("Incomplete or duplicate six-role baseline/current state"); }
    if endpoints.iter().any(|e| e.id.is_empty() || endpoints.iter().filter(|x|x.id==e.id).count()!=1) {
        return Decision::Blocked("Ambiguous endpoint identity");
    }
    let mut restore=Vec::new();
    for original in &base.slots {
        let now=current.iter().find(|s|s.flow==original.flow && s.role==original.role).unwrap();
        if now.endpoint==original.endpoint {continue;}
        if !introduced.contains(&now.endpoint) {return Decision::Blocked("Unrelated default change requires user decision");}
        if introduced.contains(&original.endpoint) {return Decision::Blocked("Baseline target is not preexisting");}
        if !endpoints.iter().any(|e|e.id==original.endpoint && e.active && e.preexisting) {
            return Decision::Blocked("Original endpoint unavailable; no device fallback");
        }
        restore.push(original.clone());
    }
    if restore.is_empty(){Decision::NoChange}else{Decision::ProposeRestore(restore)}
}
/// Success must be based on a fresh complete read after attempted restoration.
/// A successful setter return is deliberately not accepted as proof.
pub fn restoration_verified(base:&Baseline, fresh:&[DefaultSlot])->bool {
    complete(&base.slots) && complete(fresh) && base.slots.iter().all(|s|fresh.contains(s))
}
#[cfg(test)] mod tests {
    use super::*;
    fn fixture()->(Baseline,Vec<Endpoint>){
        let slots=[Flow::Render,Flow::Capture].into_iter().flat_map(|f|
            [Role::Console,Role::Multimedia,Role::Communications].into_iter().map(move |r|
                DefaultSlot{flow:f,role:r,endpoint:if f==Flow::Render{"physical-out"}else{"physical-in"}.into()})).collect();
        (Baseline{machine:"m".into(),transaction:"t".into(),slots},vec![
            Endpoint{id:"physical-out".into(),active:true,preexisting:true},
            Endpoint{id:"physical-in".into(),active:true,preexisting:true},
            Endpoint{id:"owned-cable".into(),active:true,preexisting:false}])
    }
    fn run(b:&Baseline,c:&[DefaultSlot],e:&[Endpoint])->Decision {plan_restore(b,"m","t",c,e,&["owned-cable".into()])}
    #[test]fn unchanged_is_no_change(){let(b,e)=fixture();assert_eq!(run(&b,&b.slots,&e),Decision::NoChange);}
    #[test]fn only_changed_slot_is_proposed(){let(b,e)=fixture();let mut c=b.slots.clone();c[0].endpoint="owned-cable".into();assert_eq!(run(&b,&c,&e),Decision::ProposeRestore(vec![b.slots[0].clone()]));}
    #[test]fn exact_role_preserved(){let(b,e)=fixture();let mut c=b.slots.clone();c[2].endpoint="owned-cable".into();assert_eq!(run(&b,&c,&e),Decision::ProposeRestore(vec![b.slots[2].clone()]));}
    #[test]fn unrelated_change_not_overwritten(){let(b,e)=fixture();let mut c=b.slots.clone();c[0].endpoint="other-headset".into();assert!(matches!(run(&b,&c,&e),Decision::Blocked(_)));}
    #[test]fn mixed_conflict_blocks_entire_plan(){let(b,e)=fixture();let mut c=b.slots.clone();c[0].endpoint="owned-cable".into();c[2].endpoint="other".into();assert!(matches!(run(&b,&c,&e),Decision::Blocked(_)));}
    #[test]fn absent_original_no_fallback(){let(b,mut e)=fixture();e.remove(0);let mut c=b.slots.clone();c[0].endpoint="owned-cable".into();assert!(matches!(run(&b,&c,&e),Decision::Blocked(_)));}
    #[test]fn inactive_original_refused(){let(b,mut e)=fixture();e[0].active=false;let mut c=b.slots.clone();c[0].endpoint="owned-cable".into();assert!(matches!(run(&b,&c,&e),Decision::Blocked(_)));}
    #[test]fn not_preexisting_refused(){let(b,mut e)=fixture();e[0].preexisting=false;let mut c=b.slots.clone();c[0].endpoint="owned-cable".into();assert!(matches!(run(&b,&c,&e),Decision::Blocked(_)));}
    #[test]fn duplicate_ids_refused(){let(b,mut e)=fixture();e.push(e[0].clone());assert!(matches!(run(&b,&b.slots,&e),Decision::Blocked(_)));}
    #[test]fn wrong_machine_refused(){let(b,e)=fixture();assert!(matches!(plan_restore(&b,"other","t",&b.slots,&e,&[]),Decision::Blocked(_)));}
    #[test]fn wrong_transaction_refused(){let(b,e)=fixture();assert!(matches!(plan_restore(&b,"m","other",&b.slots,&e,&[]),Decision::Blocked(_)));}
    #[test]fn missing_slot_refused(){let(b,e)=fixture();assert!(matches!(run(&b,&b.slots[..5],&e),Decision::Blocked(_)));}
    #[test]fn duplicate_role_refused(){let(b,e)=fixture();let mut c=b.slots.clone();c[5]=c[4].clone();assert!(matches!(run(&b,&c,&e),Decision::Blocked(_)));}
    #[test]fn full_fresh_read_required(){let(b,_)=fixture();assert!(restoration_verified(&b,&b.slots));assert!(!restoration_verified(&b,&b.slots[..5]));}
    #[test]fn changed_role_is_not_verified(){let(b,_)=fixture();let mut c=b.slots.clone();c[1].endpoint="other".into();assert!(!restoration_verified(&b,&c));}
    #[test]fn order_does_not_matter(){let(b,e)=fixture();let mut c=b.slots.clone();c.reverse();assert_eq!(run(&b,&c,&e),Decision::NoChange);assert!(restoration_verified(&b,&c));}
}
