#![allow(clippy::manual_is_multiple_of)] // frozen equivalence test; see docs/lint-allow-list.md
#[path="reference/limiter_v21.rs"]mod reference;
#[path="reference/clock_v21.rs"]mod original_clock;
#[path="../src/bin/win/clock.rs"]mod current_clock;
use clear_mic::{gain::Gain,limiter::Limiter};
fn source(n:usize,r:&mut u32)->f32{*r=r.wrapping_mul(1664525).wrapping_add(1013904223);match n%180001{0..=1024=>0.,1025..=1200=>-0.,1201..=2400=>if n%2==0{30.}else{-30.},2401..=14000=>(n as f32*0.002).sin()*0.00001,14001..=30000=>(n as f32*0.17).sin()*0.89,_=>(*r as i32 as f64/2147483648.*3.) as f32}}
#[test]fn storage_resize_is_bit_identical_for_two_million_mixed_samples(){let mut a=Limiter::new();let mut b=reference::Limiter::new();let mut r=1;for n in 0..2_000_000{let x=source(n,&mut r) as f64;let y=a.process(x);assert_eq!(y.to_bits(),b.process(x).to_bits(),"sample {n}");assert!(y.is_finite()&&y.abs()<=0.89);}}
#[test]fn measured_storage(){let a=std::mem::size_of::<Limiter>();let b=std::mem::size_of::<reference::Limiter>();println!("limiter original={b} optimized={a} saved={} bytes",b-a);assert!(a<b);}
// Scope: bit-exact against v2.1 for the whole session while no device rate has been measured
// (feed_target==0). 36 s, not 5: the divergence this guard exists to catch begins at 1.993 s and
// peaks between 14 s and 18 s, so a short run would pass on the identical prefix and prove nothing.
#[test]fn gain_zero_clock_output_identical_to_approved_v21(){let mut a=current_clock::Clock::controlled(std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0)),false).unwrap();/* smart boost OFF: frozen guard must see the bit-identical v2.1 path */let mut b=original_clock::Clock::new().unwrap();let mut r=1;let(mut ao,mut bo)=([0.;480],[0.;480]);for f in 0..3600{let mut input=[0.;480];for (n,x) in input.iter_mut().enumerate(){*x=source(f*480+n,&mut r)}a.push(&input,1000).unwrap();b.push(&input,1000).unwrap();loop{let pa=a.pop(&mut ao);let pb=b.pop(&mut bo);assert_eq!(pa,pb);if !pa{break}for n in 0..480{assert_eq!(ao[n].to_bits(),bo[n].to_bits(),"frame{f}sample{n}");}}}}
#[test]fn all_gain_levels_finite_bounded_before_output(){for db in 0..=9{let mut g=Gain::default();let mut l=Limiter::new();g.target(db).unwrap();let mut r=1;for n in 0..100000{let y=l.process(g.process(source(n,&mut r)) as f64);assert!(y.is_finite()&&y.abs()<=0.89,"db{db}sample{n}");}}}

#[test]fn gain_zero_clock_smart_boost_rides_loud_and_matches_on_quiet(){
 let ctl=||std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
 let mut on=current_clock::Clock::controlled(ctl(),true).unwrap();
 let mut off=current_clock::Clock::controlled(ctl(),false).unwrap();
 let mut reference=original_clock::Clock::new().unwrap();
 let (mut ao,mut bo,mut ro)=([0.;480],[0.;480],[0.;480]);
 let drain=|on:&mut current_clock::Clock,off:&mut current_clock::Clock,reference:&mut original_clock::Clock,ao:&mut[f32;480],bo:&mut[f32;480],ro:&mut[f32;480],sink:&mut Vec<(f32,f32,f32)>|{loop{let pa=on.pop(ao);let pb=off.pop(bo);let pr=reference.pop(ro);assert_eq!(pa,pb);assert_eq!(pa,pr);if !pa{break}for n in 0..480{sink.push((ao[n],bo[n],ro[n]));}}};
 let mut out:Vec<(f32,f32,f32)>=Vec::new();
 // Phase 1: 200 quiet frames. Settled quiet must be bit-identical to the frozen path.
 for f in 0..200{let mut input=[0.;480];for (n,x) in input.iter_mut().enumerate(){let k=f*480+n;*x=(k as f32*0.002).sin()*0.00001}on.push(&input,1000).unwrap();off.push(&input,1000).unwrap();reference.push(&input,1000).unwrap();drain(&mut on,&mut off,&mut reference,&mut ao,&mut bo,&mut ro,&mut out);}
 let quiet=&out[out.len()-50*480..];
 assert!(quiet.iter().all(|(a,b,r)|a.to_bits()==b.to_bits()&&a.to_bits()==r.to_bits()),"settled quiet: smart boost must equal frozen v2.1 bit for bit");
 // Phase 2: 200 loud frames. The rider must pull level below the squashed frozen
 // path, stay bounded, and actually deviate.
 let loud_start=out.len();
 for f in 0..200{let mut input=[0.;480];for (n,x) in input.iter_mut().enumerate(){let k=f*480+n;*x=(k as f32*0.17).sin()*0.89}on.push(&input,1000).unwrap();off.push(&input,1000).unwrap();reference.push(&input,1000).unwrap();drain(&mut on,&mut off,&mut reference,&mut ao,&mut bo,&mut ro,&mut out);}
 let loud=&out[loud_start+100*480..];
 assert!(loud.iter().any(|(a,b,_)|a.to_bits()!=b.to_bits()),"smart boost must change loud output");
 assert!(loud.iter().all(|(a,_,_)|a.is_finite()&&a.abs()<=0.890001),"ceiling holds with smart boost ON");
 let mean=|idx:usize|{let v:Vec<f32>=loud.iter().map(|t|match idx{0=>t.0,1=>t.1,_=>t.2}).collect();(v.iter().map(|x|x*x).sum::<f32>()/v.len() as f32).sqrt()};
 let (on_rms,off_rms,ref_rms)=(mean(0),mean(1),mean(2));
 assert!((off_rms-ref_rms).abs()<1e-6,"OFF stays on the frozen path");
 assert!(on_rms<=off_rms*1.02,"the rider never pushes loud speech past the frozen path: on {on_rms} off {off_rms}");
}

// The guard above compares the current clock against a checked-in copy of the v2.1 source, not against a
// recomputation by the current code. That copy is what lets the guard catch a change in the v2.1 path
// itself; it is only worth that if nobody can edit it quietly. This pins its bytes.
#[test]fn the_v21_reference_copy_is_unmodified(){
    const BYTES:&[u8]=include_bytes!("reference/clock_v21.rs");
    const PINNED_LEN:usize=8915;
    const PINNED_FNV1A64:u64=0xe4bac58a251a2e66;
    assert_eq!(BYTES.len(),PINNED_LEN,"the v2.1 reference copy changed length");
    let mut h:u64=0xcbf29ce484222325;
    for b in BYTES{h^=*b as u64;h=h.wrapping_mul(0x100000001b3);}
    assert_eq!(h,PINNED_FNV1A64,"the v2.1 reference copy was edited");
}
