//! Copy a complete packet from bounded clock queue without per-sample deque pops.
//! Same order and bits, with exact original short-queue behavior.
use std::collections::VecDeque;
pub fn pop<const N:usize>(q:&mut VecDeque<f32>,out:&mut[f32;N])->bool{
 if q.len()<N{return false}
 let (a,b)=q.as_slices();let first=a.len().min(N);
 out[..first].copy_from_slice(&a[..first]);
 if first<N{out[first..].copy_from_slice(&b[..N-first]);}
 drop(q.drain(..N));true
}
#[cfg(test)]mod tests{use super::*;
#[test]fn wrapped_and_contiguous_keep_exact_bits_and_tail(){for cap in [480,512,960,1920]{for shift in [0,1,239,479,480,511,960]{let mut q=VecDeque::with_capacity(cap);for n in 0..shift{q.push_back(n as f32);}q.clear();for n in 0..960{q.push_back(f32::from_bits((n as u32).wrapping_mul(104729)));}for _ in 0..shift.min(960){q.pop_front();}let mut original=q.clone();let mut a=[-0.;480];let mut b=a;let expected=if original.len()<480{false}else{for x in &mut b{*x=original.pop_front().unwrap()}true};assert_eq!(pop(&mut q,&mut a),expected);assert_eq!(a.map(f32::to_bits),b.map(f32::to_bits));assert_eq!(q.iter().map(|v|v.to_bits()).collect::<Vec<_>>(),original.iter().map(|v|v.to_bits()).collect::<Vec<_>>());}}}
#[test]fn empty_and_short_leave_destination_unchanged(){let mut q=VecDeque::from([1.;479]);let mut out=[7.;480];assert!(!pop(&mut q,&mut out));assert_eq!(out,[7.;480]);assert_eq!(q.len(),479);}
}
