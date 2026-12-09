#[path="../tests/reference/clock_v23.rs"]mod original;
#[path="../src/bin/win/clock.rs"]mod candidate;
use std::{hint::black_box,time::Instant};
fn run_original(n:usize)->u128{let mut c=original::Clock::new().unwrap();let mut out=[0.;480];let frame=std::array::from_fn(|n|(n as f32*0.023).sin()*0.1);let t=Instant::now();for _ in 0..n{c.push(black_box(&frame),1440).unwrap();while c.pop(black_box(&mut out)){black_box(out[0]);}}t.elapsed().as_nanos()}
fn run_candidate(n:usize)->u128{let mut c=candidate::Clock::new(false).unwrap();let mut out=[0.;480];let frame=std::array::from_fn(|n|(n as f32*0.023).sin()*0.1);let t=Instant::now();for _ in 0..n{c.push(black_box(&frame),1440).unwrap();while c.pop(black_box(&mut out)){black_box(out[0]);}}t.elapsed().as_nanos()}
fn main(){run_original(1000);run_candidate(1000);for i in 0..11{let(a,b)=if i%2==0{(run_original(10000),run_candidate(10000))}else{let b=run_candidate(10000);(run_original(10000),b)};println!("{i},{a},{b}");}}
