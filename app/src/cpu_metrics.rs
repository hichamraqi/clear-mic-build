//! Fixed-capacity, audio-free 1Hz telemetry. CPU units are permille, not percent.
use std::collections::VecDeque;
pub const MAX_CORES:usize=128;pub const MAX_SAMPLES:usize=100;
#[derive(Clone)]pub struct Sample{pub elapsed_ms:u64,pub process_one_core_permille:Option<u32>,pub logical_core_permille:Vec<(u16,u16,u16)>,pub audiodg_machine_permille:Option<u32>,pub system_machine_permille:Option<u32>,pub collection_us:u64}
#[derive(Default)]pub struct History{samples:VecDeque<Sample>,session_utc_ms:u64}
pub fn process_rate(previous:u64,current:u64,wall_us:u64)->Option<u32>{if wall_us==0||current<previous{return None}Some(((current-previous) as u128*100/(wall_us as u128)).min(u32::MAX as u128) as u32)}
impl History{
 pub fn session(&mut self,stamp:u64){self.session_utc_ms=stamp;}
 pub fn push(&mut self,mut s:Sample){s.logical_core_permille.truncate(MAX_CORES);if self.samples.len()==MAX_SAMPLES{self.samples.pop_front();}self.samples.push_back(s);}
 pub fn json(&self)->String{
  let mut s=format!("{{\"session_utc_ms\":{},",self.session_utc_ms)+&String::from("\"schema\":1,\"build\":\"v27-explicit-finalization\",\"interval_ms\":1000,\"max_logical_cores\":128,\"max_samples\":100,\"core_unit\":\"permille_0_to_1000\",\"process_unit\":\"permille_of_one_logical_core; audiodg/system use the same unit\",\"audio_saved\":false,\"samples\":[");
  for(i,p)in self.samples.iter().enumerate(){if i>0{s.push(',')}s+=&format!("{{\"elapsed_ms\":{},\"process\":{},\"audiodg\":{},\"system\":{},\"collection_us\":{},\"cores\":[",p.elapsed_ms,p.process_one_core_permille.map(|x|x.to_string()).unwrap_or("null".into()),p.audiodg_machine_permille.map(|x|x.to_string()).unwrap_or("null".into()),p.system_machine_permille.map(|x|x.to_string()).unwrap_or("null".into()),p.collection_us);for(j,(g,c,v))in p.logical_core_permille.iter().enumerate(){if j>0{s.push(',')}s+=&format!("[{g},{c},{v}]");}s+="]}";}s+="]}\n";s
 }
}
#[cfg(test)]mod tests{use super::*;
 #[test]fn process_units_and_invalid_deltas(){assert_eq!(process_rate(0,10_000_000,1_000_000),Some(1000));assert_eq!(process_rate(0,20_000_000,1_000_000),Some(2000));assert_eq!(process_rate(2,1,1000),None);assert_eq!(process_rate(0,1,0),None);}
 #[test]fn bounded_history_and_unknown_fields(){let mut h=History::default();for n in 0..200{h.push(Sample{elapsed_ms:n,process_one_core_permille:None,logical_core_permille:vec![(0,0,1000);200],audiodg_machine_permille:Some(125),system_machine_permille:None,collection_us:10});}assert_eq!(h.samples.len(),100);assert!(h.samples.iter().all(|s|s.logical_core_permille.len()==128));assert!(h.json().len()<262144);assert!(h.json().contains("\"process\":null"));assert!(h.json().contains("\"audiodg\":125"));assert!(h.json().contains("\"system\":null"));}
}
