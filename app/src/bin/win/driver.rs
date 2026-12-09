// Driver producer client. Source candidate, no driver installation/default writes.
use std::{fs::{File,OpenOptions},io,mem::size_of,os::windows::{fs::OpenOptionsExt,io::AsRawHandle}};
const VERSION:u32=1;
const BEGIN:u32=(0x8000<<16)|(2<<14)|(0x800<<2);
const PACKET:u32=(0x8000<<16)|(2<<14)|(0x801<<2);
const STATUS:u32=(0x8000<<16)|(1<<14)|(0x802<<2);
#[repr(C)]#[derive(Clone,Copy,Default)]
pub struct Status {pub version:u32,pub bytes:u32,pub online:u32,pub capture:u32,pub active:u32,pub failed:u32,pub generation:u32,pub next_sequence:u32,pub queued_bytes:u32,pub underruns:u32,pub overflows:u32,pub fault:u32}
#[repr(C)]struct Packet{version:u32,bytes:u32,rate:u32,count:u32,generation:u32,sequence:u32,pcm:[i32;480]}
#[link(name="kernel32")]unsafe extern "system" {fn DeviceIoControl(h:*mut core::ffi::c_void,code:u32,input:*const core::ffi::c_void,input_len:u32,output:*mut core::ffi::c_void,output_len:u32,returned:*mut u32,overlapped:*mut core::ffi::c_void)->i32;}
pub struct Driver {file:File,generation:u32,sequence:u32}
impl Driver {
 pub fn open()->io::Result<Self>{Ok(Self{file:OpenOptions::new().read(true).write(true).share_mode(0).open(r"\\.\ClearMicCaptureControl")?,generation:0,sequence:0})}
 fn state(&self,code:u32)->io::Result<Status>{
  let mut s=Status::default();let mut returned=0;
  let success=unsafe{DeviceIoControl(self.file.as_raw_handle(),code,core::ptr::null(),0,&mut s as *mut _ as *mut _,size_of::<Status>() as u32,&mut returned,core::ptr::null_mut())};
  if success==0{return Err(io::Error::last_os_error())}
  if returned!=48||s.bytes!=48||s.version!=VERSION||s.online>1||s.capture>1||s.active>1||s.failed>1||s.queued_bytes>15360||s.queued_bytes%4!=0{return Err(io::Error::new(io::ErrorKind::InvalidData,"Invalid driver status"))}Ok(s)
 }
 pub fn status(&self)->io::Result<Status>{self.state(STATUS)}
 pub fn begin(&mut self)->io::Result<()> {let s=self.state(BEGIN)?;if s.online!=1||s.capture!=1||s.active!=1||s.failed!=0||s.next_sequence!=0{return Err(io::Error::new(io::ErrorKind::InvalidData,"Driver did not arm capture"))}self.generation=s.generation;self.sequence=0;Ok(())}
 pub fn send(&mut self,frame:&[f32;480])->io::Result<bool>{
  // Distinct finite/range errors; never hide corruption using a cast/clamp.
  if frame.iter().any(|x|!x.is_finite()){return Err(io::Error::new(io::ErrorKind::InvalidData,"Non-finite processed sample"))}
  if frame.iter().any(|x|x.abs()>0.890001){return Err(io::Error::new(io::ErrorKind::InvalidData,"Processed sample outside approved limiter ceiling"))}
  if self.sequence==u32::MAX{return Err(io::Error::new(io::ErrorKind::InvalidData,"Sequence exhausted"))}
  let mut p=Packet{version:VERSION,bytes:size_of::<Packet>() as u32,rate:48000,count:480,generation:self.generation,sequence:self.sequence,pcm:[0;480]};
  for (dst,&sample) in p.pcm.iter_mut().zip(frame){let scaled=(sample as f64*2147483648.).round() as i64;*dst=scaled.clamp(i32::MIN as i64,i32::MAX as i64) as i32;}
  let mut returned=0;
  let success=unsafe{DeviceIoControl(self.file.as_raw_handle(),PACKET,&p as *const _ as *const _,size_of::<Packet>() as u32,core::ptr::null_mut(),0,&mut returned,core::ptr::null_mut())};
  if success==0 {let error=io::Error::last_os_error();if error.raw_os_error()==Some(234){self.sequence+=1;return Ok(false)}return Err(error)}
  if returned!=0{return Err(io::Error::new(io::ErrorKind::InvalidData,"Unexpected packet reply"))}self.sequence+=1;Ok(true)
 }
}
const _:()=assert!(size_of::<Status>()==48&&size_of::<Packet>()==1944);
