//! Bounded same-directory replacement. Never writes from the audio-frame loop.
use std::{io::{self,Write},path::Path};
pub fn replace(path:&Path,bytes:&[u8],limit:usize)->io::Result<()>{if bytes.len()>limit{return Err(io::Error::other("Diagnostic report exceeds fixed bound"))}let tmp=path.with_extension("json.pending");{let mut f=std::fs::File::create(&tmp)?;f.write_all(bytes)?;f.flush()?;}commit(&tmp,path)}
#[cfg(not(windows))]fn commit(tmp:&Path,path:&Path)->io::Result<()>{std::fs::rename(tmp,path)}
#[cfg(windows)]fn commit(tmp:&Path,path:&Path)->io::Result<()>{use std::os::windows::ffi::OsStrExt;use windows_sys::Win32::Storage::FileSystem::{MoveFileExW,MOVEFILE_REPLACE_EXISTING};let a:Vec<u16>=tmp.as_os_str().encode_wide().chain(Some(0)).collect();let b:Vec<u16>=path.as_os_str().encode_wide().chain(Some(0)).collect();if unsafe{MoveFileExW(a.as_ptr(),b.as_ptr(),MOVEFILE_REPLACE_EXISTING)}==0{Err(io::Error::last_os_error())}else{Ok(())}}
#[cfg(test)]mod tests{use super::*;
#[test]fn oversize_preserves_prior_completed_report(){let p=std::env::temp_dir().join(format!("clear-mic-atomic-bound-{}.json",std::process::id()));replace(&p,b"old",10).unwrap();assert!(replace(&p,b"too large for bound",10).is_err());assert_eq!(std::fs::read(&p).unwrap(),b"old");std::fs::remove_file(p).unwrap();}
#[test]fn incomplete_session_replaces_old_and_completed_replaces_incomplete(){let p=std::env::temp_dir().join(format!("clear-mic-atomic-session-{}.json",std::process::id()));for v in [b"old".as_slice(),b"current-incomplete",b"current-complete"]{replace(&p,v,100).unwrap();assert_eq!(std::fs::read(&p).unwrap(),v);assert!(!p.with_extension("json.pending").exists());}std::fs::remove_file(p).unwrap();}
#[test]fn failed_directory_write_does_not_claim_success(){let p=std::env::temp_dir().join(format!("clear-mic-nonexistent-{}",std::process::id())).join("report.json");assert!(replace(&p,b"x",10).is_err());}
}
