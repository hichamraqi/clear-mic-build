#![allow(clippy::possible_missing_else, clippy::suspicious_assignment_formatting)] // legacy lints in frozen DSP code; see docs/lint-allow-list.md
// Mono fixed-parameter adaptation of FFmpeg n4.4.2 libavfilter/af_alimiter.c.
// Copyright (c) 2012-2021 the FFmpeg developers. LGPL-2.1-or-later.
// Original notice, source and license shipped with this project.
// Storage right-sized to fixed N=240: sample lookahead includes p+1<=240; index/delta rings use moduloN.
// +3 dB input, limit 0.89, attack 5 ms, release 80 ms, ASC off, auto-level off.
pub struct Limiter { buf:[f64;241], nextpos:[isize;240], nextdelta:[f64;240],pos:usize,att:f64,delta:f64,iter:usize,len:usize,makeup:f64,makeup_target:f64,makeup_step:f64,makeup_left:u32 }
impl Default for Limiter {fn default()->Self{Self::new()}}
impl Limiter {
 pub fn new()->Self{let m=10f64.powf(3./20.);Self{buf:[0.;241],nextpos:[-1;240],nextdelta:[0.;240],pos:0,att:1.,delta:0.,iter:0,len:0,makeup:m,makeup_target:m,makeup_step:0.,makeup_left:0}}
 /// Headroom-aware makeup: ramp the fixed +3 dB input boost toward `db` over `ramp` samples.
 /// Default stays the approved fixed +3 dB; callers that never call this get the frozen behavior.
 pub fn set_makeup_db(&mut self,db:f64,ramp:u32){let t=10f64.powf(db/20.);if (t-self.makeup_target).abs()>1e-12{self.makeup_target=t;self.makeup_left=ramp.max(1);self.makeup_step=(t-self.makeup)/self.makeup_left as f64;}}
 /// Current makeup gain (linear), after any in-flight ramp settles.
 pub fn makeup_db(&self)->f64{20.*self.makeup_target.log10()}
 pub fn process(&mut self,input:f64)->f64 {
  const N:usize=240;const LIMIT:f64=0.89;
  if self.makeup_left>0{self.makeup+=self.makeup_step;self.makeup_left-=1;if self.makeup_left==0{self.makeup=self.makeup_target;}}
  let sample=(input as f32 * self.makeup as f32) as f64;self.buf[self.pos]=sample;let peak=sample.abs();
  if peak>LIMIT {
   let patt=(LIMIT/peak).min(1.);let rdelta=(1.-patt)/(48000.*0.080);let delta=(LIMIT/peak-self.att)/N as f64;
   if delta<self.delta {self.delta=delta;self.nextpos[0]=self.pos as isize;self.nextpos[1]=-1;self.nextdelta[0]=rdelta;self.len=1;self.iter=0;}
   else {
    let mut found=None;
    for i in self.iter..self.iter+self.len {let j=i%N;let p=self.nextpos[j];if p<0{continue}let p=p as usize;
     // Matches FFmpeg's neighboring-sample peak test, including mono behavior.
     let pp=self.buf[p].abs().max(self.buf[p+1].abs());
     let pd=(LIMIT/peak-LIMIT/pp)/((N-p+self.pos)%N) as f64;
     if pd<self.nextdelta[j]{self.nextdelta[j]=pd;found=Some(i);break;}
    }
    if let Some(i)=found{self.len=i-self.iter+1;self.nextpos[(self.iter+self.len)%N]=self.pos as isize;self.nextdelta[(self.iter+self.len)%N]=rdelta;self.nextpos[(self.iter+self.len+1)%N]=-1;self.len+=1;}
   }
  }
  let delayed=self.buf[(self.pos+1)%N];let peak=delayed.abs();self.att+=self.delta;let value=delayed*self.att;
  if ((self.pos+1)%N) as isize==self.nextpos[self.iter]{self.delta=self.nextdelta[self.iter];self.att=LIMIT/peak;self.len-=1;self.nextpos[self.iter]=-1;self.iter=(self.iter+1)%N;}
  if self.att>1.{self.att=1.;self.delta=0.;self.iter=0;self.len=0;self.nextpos[0]=-1;}
  if self.att<=0.{self.att=1e-13;self.delta=(1.-self.att)/(48000.*0.080);}
  if self.att!=1. && 1.-self.att<1e-13{self.att=1.;}
  if self.delta!=0. && self.delta.abs()<1e-14{self.delta=0.;}
  self.pos=(self.pos+1)%N;value.clamp(-LIMIT,LIMIT)
 }
}
#[cfg(test)]mod tests{use super::*;#[test]fn bounded(){let mut l=Limiter::new();for n in 0..100000{let x=if n%7919==0{10.}else{(n as f64*0.23).sin()*0.8};assert!(l.process(x).abs()<=0.89);}}#[test]fn silence(){let mut l=Limiter::new();for _ in 0..1000{assert_eq!(l.process(0.),0.);}}}

/// Headroom-aware makeup driver (soft AGC): the gain the limiter applies, from a peak
/// envelope of the signal entering the limiter. Quiet speech keeps the full +3 dB lift;
/// loud speech is held at the 0.89 ceiling by the rider instead of being squashed into it,
/// so the brickwall behind idles on loud passages. Keyed to peaks, not RMS. Envelope:
/// instant attack, ~227 ms half-life (per 10 ms frame). Owner-approved replacement for
/// the fixed makeup (Telegram, 2026-12-09).
pub struct Makeup{env:f64,db:f64}
impl Default for Makeup{fn default()->Self{Self{env:0.,db:Self::MAX_DB}}}
impl Makeup{
 /// Rider holds the peak envelope at the ceiling: full +3 dB lift whenever the
 /// envelope leaves room, gentle pull-down only as far as the ceiling demands,
 /// so the brickwall behind it idles on loud passages instead of pumping.
 pub const LIMIT:f64=0.89;
 pub const MAX_DB:f64=3.0;
 pub const MIN_DB:f64=-6.0;
 /// One 10 ms frame of limiter input went by; `peak` is its peak |sample|.
 /// Returns the makeup dB for the next frame.
 pub fn frame(&mut self,peak:f64)->f64{
  self.env=(self.env*0.97).max(peak); // ~227 ms half-life at 10 ms frames
  let target=(20.*(Self::LIMIT/self.env).log10()).clamp(Self::MIN_DB,Self::MAX_DB);
  let k=if target<self.db{1.0}else{0.08}; // catch loud bursts in one frame, recover over ~125 ms
  self.db+=(target-self.db)*k;
  self.db
 }
}
#[cfg(test)]mod soft_tests{use super::*;
 #[test]fn default_limiter_keeps_fixed_3db(){let l=Limiter::new();assert!((l.makeup_db()-3.).abs()<1e-9);}
 #[test]fn makeup_ramps_and_lands_exactly(){let mut l=Limiter::new();l.set_makeup_db(0.,240);for _ in 0..240{let before=l.makeup_db();l.process(0.);assert!(l.makeup_db()<=before+1e-9);}assert!((l.makeup_db()-0.).abs()<1e-9);for _ in 0..10000{assert!(l.process(1.).abs()<=0.89);}assert!(l.process(1.)>0.85);}
 #[test]fn ceiling_holds_at_zero_makeup(){let mut l=Limiter::new();l.set_makeup_db(0.,10);for _ in 0..10{l.process(0.);}for _ in 0..100000{assert!(l.process(1.5).abs()<=0.89);}}
 #[test]fn quiet_gets_full_lift_loud_pulls_down(){let mut m=Makeup::default();for _ in 0..200{let _=m.frame(0.05);}assert!((m.frame(0.05)-3.).abs()<1e-6);let mut m=Makeup::default();for _ in 0..400{let _=m.frame(1.4);}assert!((m.frame(1.4)-(-3.9)).abs()<0.2,"peaks at ceiling, got {}",m.frame(1.4));let mut m=Makeup::default();for _ in 0..400{let _=m.frame(0.3);}assert!(m.frame(0.3)>2.5,"normal speech keeps the lift");}
 #[test]fn makeup_catches_bursts_fast_recovers_slowly(){let mut m=Makeup::default();let d=m.frame(1.5);assert!((d-(-4.5)).abs()<0.15,"burst caught in one frame at the ceiling, got {d}");let mut n=0;while m.frame(0.2)<2.9{n+=1;assert!(n<2000,"recover took {n} frames");}assert!(n>20,"recovery rides slowly, took {n} frames");}
 #[test]fn pull_down_is_capped(){let mut m=Makeup::default();for _ in 0..1000{let _=m.frame(4.0);}assert!(m.frame(4.0)>=Makeup::MIN_DB-1e-9);assert!(m.frame(4.0)< -5.9);}
}
