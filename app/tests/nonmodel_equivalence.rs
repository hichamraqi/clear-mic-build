#![allow(clippy::manual_is_multiple_of)] // frozen equivalence test; see docs/lint-allow-list.md
#[path="reference/limiter_v21.rs"]mod reference;
#[path="reference/clock_v21.rs"]mod original_clock;
#[path="../src/bin/win/clock.rs"]mod current_clock;
use clear_mic::{gain::Gain,limiter::Limiter};
fn source(n:usize,r:&mut u32)->f32{*r=r.wrapping_mul(1664525).wrapping_add(1013904223);match n%180001{0..=1024=>0.,1025..=1200=>-0.,1201..=2400=>if n%2==0{30.}else{-30.},2401..=14000=>(n as f32*0.002).sin()*0.00001,14001..=30000=>(n as f32*0.17).sin()*0.89,_=>(*r as i32 as f64/2147483648.*3.) as f32}}
#[test]fn storage_resize_is_bit_identical_for_two_million_mixed_samples(){let mut a=Limiter::new();let mut b=reference::Limiter::new();let mut r=1;for n in 0..2_000_000{let x=source(n,&mut r) as f64;let y=a.process(x);assert_eq!(y.to_bits(),b.process(x).to_bits(),"sample {n}");assert!(y.is_finite()&&y.abs()<=0.89);}}
#[test]fn measured_storage(){let a=std::mem::size_of::<Limiter>();let b=std::mem::size_of::<reference::Limiter>();println!("limiter original={b} optimized={a} saved={} bytes",b-a);assert!(a<b);}
#[test]fn gain_zero_clock_output_identical_to_approved_v21(){let mut a=current_clock::Clock::controlled(std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0))).unwrap();let mut b=original_clock::Clock::new().unwrap();let mut r=1;let(mut ao,mut bo)=([0.;480],[0.;480]);for f in 0..2400{let mut input=[0.;480];for (n,x) in input.iter_mut().enumerate(){*x=source(f*480+n,&mut r)}a.push(&input,1000).unwrap();b.push(&input,1000).unwrap();loop{let pa=a.pop(&mut ao);let pb=b.pop(&mut bo);assert_eq!(pa,pb);if !pa{break}for n in 0..480{assert_eq!(ao[n].to_bits(),bo[n].to_bits(),"frame{f}sample{n}");}}}}
#[test]fn all_gain_levels_finite_bounded_before_output(){for db in 0..=9{let mut g=Gain::default();let mut l=Limiter::new();g.target(db).unwrap();let mut r=1;for n in 0..100000{let y=l.process(g.process(source(n,&mut r)) as f64);assert!(y.is_finite()&&y.abs()<=0.89,"db{db}sample{n}");}}}

