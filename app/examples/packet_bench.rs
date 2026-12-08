use std::{collections::VecDeque,hint::black_box,time::Instant};
#[inline(never)]fn old(q:&mut VecDeque<f32>,out:&mut[f32;480])->bool{if q.len()<480{return false}for x in out{*x=q.pop_front().unwrap();}true}
#[inline(never)]fn new(q:&mut VecDeque<f32>,out:&mut[f32;480])->bool{clear_mic::packet_copy::pop(q,out)}
fn run(f:fn(&mut VecDeque<f32>,&mut[f32;480])->bool,n:usize)->u128{let mut q=VecDeque::with_capacity(1920);let mut out=[0.;480];q.extend([0.1;967]);let start=Instant::now();for _ in 0..n{q.extend(black_box([0.2;480]));black_box(f(black_box(&mut q),black_box(&mut out)));black_box(out[0]);}start.elapsed().as_nanos()}
fn main(){run(old,10000);run(new,10000);for i in 0..9{let(a,b)=if i%2==0{(run(old,100000),run(new,100000))}else{let b=run(new,100000);(run(old,100000),b)};println!("{i},{a},{b}");}}
