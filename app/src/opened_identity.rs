//! Pure fail-closed adapter for WinMM opened-handle -> device-ID queries.
//! The platform caller obtains the ID with waveInGetID/waveOutGetID first.
#[derive(Debug, PartialEq, Eq)]
pub enum ResolveError { GetIdFailed(u32), InvalidId, InterfaceUnavailable }
pub fn resolve<T>(result:u32, id:u32, count:u32, query:impl FnOnce(u32)->Option<T>)->Result<T,ResolveError>{
 if result!=0{return Err(ResolveError::GetIdFailed(result))}
 if id>=count{return Err(ResolveError::InvalidId)}
 query(id).ok_or(ResolveError::InterfaceUnavailable)
}
#[cfg(test)]mod tests{use super::*;
 #[test]fn output_handle_is_not_used_as_device_id(){assert_eq!(resolve(0,3,8,Some),Ok(3));}
 #[test]fn failed_getid_does_not_query_or_fallback(){assert_eq!(resolve::<u32>(5,0,8,|_|panic!("must not query")),Err(ResolveError::GetIdFailed(5)));}
 #[test]fn mapper_rejected(){assert_eq!(resolve::<u32>(0,u32::MAX,8,|_|panic!("mapper")),Err(ResolveError::InvalidId));}
 #[test]fn stale_index_rejected(){assert_eq!(resolve::<u32>(0,8,8,|_|panic!("stale")),Err(ResolveError::InvalidId));}
 #[test]fn absent_device_rejected(){assert_eq!(resolve::<u32>(0,0,0,|_|panic!("absent")),Err(ResolveError::InvalidId));}
 #[test]fn lookup_failure_not_identity_change(){assert_eq!(resolve::<u32>(0,3,8,|_|None),Err(ResolveError::InterfaceUnavailable));}
 #[test]fn exact_identity_retained(){assert_eq!(resolve(0,2,8,|id|Some((id,"interface","devnode",true))),Ok((2,"interface","devnode",true)));}
}
