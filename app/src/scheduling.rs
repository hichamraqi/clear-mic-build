//! Same-thread lifetime guard for multimedia scheduling registration.
pub trait Api{type Handle;fn register(&self)->Result<Self::Handle,u32>;fn revert(&self,handle:Self::Handle)->Result<(),u32>;}
pub struct Registration<A:Api>{api:A,handle:Option<A::Handle>,_same_thread:std::marker::PhantomData<std::rc::Rc<()>>}
impl<A:Api>Registration<A>{pub fn new(api:A)->Result<Self,u32>{let handle=api.register()?;Ok(Self{api,handle:Some(handle),_same_thread:std::marker::PhantomData})}pub fn finish(&mut self)->Result<(),u32>{if let Some(h)=self.handle.take(){self.api.revert(h)}else{Ok(())}}}
impl<A:Api>Drop for Registration<A>{fn drop(&mut self){let _=self.finish();}}
#[cfg(test)]mod tests{use super::*;use std::{cell::RefCell,rc::Rc};
struct Fake{calls:Rc<RefCell<Vec<&'static str>>>,fail:bool}impl Api for Fake{type Handle=u32;fn register(&self)->Result<u32,u32>{self.calls.borrow_mut().push("register");if self.fail{Err(5)}else{Ok(1)}}fn revert(&self,h:u32)->Result<(),u32>{assert_eq!(h,1);self.calls.borrow_mut().push("revert");Ok(())}}
#[test]fn drop_and_explicit_finish_revert_once(){for explicit in [false,true]{let c=Rc::new(RefCell::new(vec![]));{let mut g=Registration::new(Fake{calls:c.clone(),fail:false}).unwrap();if explicit{g.finish().unwrap();g.finish().unwrap();}}assert_eq!(*c.borrow(),vec!["register","revert"]);}}
#[test]fn failure_has_no_revert(){let c=Rc::new(RefCell::new(vec![]));assert!(Registration::new(Fake{calls:c.clone(),fail:true}).is_err());assert_eq!(*c.borrow(),vec!["register"]);}
#[test]fn panic_unwinds_guard(){let c=Rc::new(RefCell::new(vec![]));let _=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||{let _g=Registration::new(Fake{calls:c.clone(),fail:false}).unwrap();panic!("synthetic") }));assert_eq!(*c.borrow(),vec!["register","revert"]);}
}
