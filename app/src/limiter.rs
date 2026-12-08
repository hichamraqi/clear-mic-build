#![allow(clippy::possible_missing_else, clippy::suspicious_assignment_formatting)] // legacy lints in frozen DSP code; see docs/lint-allow-list.md
// Mono fixed-parameter adaptation of FFmpeg n4.4.2 libavfilter/af_alimiter.c.
// Copyright (c) 2012-2021 the FFmpeg developers. LGPL-2.1-or-later.
// Original notice, source and license shipped with this project.
// Storage right-sized to fixed N=240: sample lookahead includes p+1<=240; index/delta rings use moduloN.
// +3 dB input, limit 0.89, attack 5 ms, release 80 ms, ASC off, auto-level off.
pub struct Limiter { buf:[f64;241], nextpos:[isize;240], nextdelta:[f64;240],pos:usize,att:f64,delta:f64,iter:usize,len:usize }
impl Default for Limiter {fn default()->Self{Self::new()}}
impl Limiter {
 pub fn new()->Self{Self{buf:[0.;241],nextpos:[-1;240],nextdelta:[0.;240],pos:0,att:1.,delta:0.,iter:0,len:0}}
 pub fn process(&mut self,input:f64)->f64 {
  const N:usize=240;const LIMIT:f64=0.89;
  let sample=(input as f32 * 10f32.powf(3./20.)) as f64;self.buf[self.pos]=sample;let peak=sample.abs();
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
