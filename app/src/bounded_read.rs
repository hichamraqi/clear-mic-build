//! Bounded bulk read. Keeps original cap+1 sentinel to reject oversize files.
//! Caller retains path, handle, reparse and hard-link validation unchanged.
use std::io::{self,Read};
pub fn read(reader:impl Read,cap:u64)->io::Result<Vec<u8>>{let limit=cap.checked_add(1).ok_or_else(||io::Error::other("Invalid read cap"))?;let mut bytes=Vec::new();reader.take(limit).read_to_end(&mut bytes)?;Ok(bytes)}
#[cfg(test)]mod tests{use super::*;
#[test]fn exact_prefix_matches_original_for_every_boundary(){for n in [0,1,2,255,256,257,262143,262144,262145,262146,524288]{let input:Vec<u8>=(0..n).map(|n|(n%251) as u8).collect();let original=Read::bytes(Read::take(std::io::Cursor::new(&input),262145)).collect::<io::Result<Vec<_>>>().unwrap();let new=read(std::io::Cursor::new(&input),262144).unwrap();assert_eq!(new,original);assert!(new.len()<=262145);}}
struct ErrorAfter{left:usize}impl Read for ErrorAfter{fn read(&mut self,b:&mut[u8])->io::Result<usize>{if self.left==0{return Err(io::Error::new(io::ErrorKind::PermissionDenied,"test-error"))}let n=b.len().min(self.left).min(7);b[..n].fill(1);self.left-=n;Ok(n)}}
#[test]fn errors_propagate_without_partial_success(){assert_eq!(read(ErrorAfter{left:15},100).unwrap_err().kind(),io::ErrorKind::PermissionDenied);}
#[test]fn sentinel_stops_reading_before_later_error(){assert_eq!(read(ErrorAfter{left:101},100).unwrap().len(),101);}
#[test]fn overflow_rejected(){assert!(read(std::io::empty(),u64::MAX).is_err());}
}
