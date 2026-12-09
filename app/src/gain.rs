#![allow(clippy::possible_missing_else, clippy::suspicious_assignment_formatting)] // legacy lints in frozen DSP code; see docs/lint-allow-list.md
//! User-selected extra gain before the unchanged approved+3dB/0.89limiter.
//! Provisional local UI range0..9dB, not a persisted preference. Default/reset0.
pub const MAX_EXTRA_DB:u32=9;
pub const RAMP_SAMPLES:u32=2400; //50ms at48kHz, only when target changes.
pub struct Gain{db:u32,current:f64,target:f64,step:f64,left:u32}
impl Default for Gain{fn default()->Self{Self{db:0,current:1.,target:1.,step:0.,left:0}}}
impl Gain{
 pub fn target(&mut self,db:u32)->Result<(),&'static str>{if db>MAX_EXTRA_DB{return Err("Extra gain outside supported range")}if db!=self.db{self.db=db;self.target=10f64.powf(db as f64/20.);self.left=RAMP_SAMPLES;self.step=(self.target-self.current)/RAMP_SAMPLES as f64;}Ok(())}
 pub fn process(&mut self,input:f32)->f32{if self.left>0{self.current+=self.step;self.left-=1;if self.left==0{self.current=self.target;}}if self.current==1.{input}else{(input as f64*self.current) as f32}}
 pub fn db(&self)->u32{self.db}
 pub fn settled(&self)->bool{self.left==0}
}
#[cfg(test)]mod tests{use super::*;
#[test]fn original_default_is_bit_identical_including_signed_zero(){let mut g=Gain::default();for x in [0.,-0.,f32::MIN_POSITIVE,-0.89,0.89,0.00001,3.,-3.]{assert_eq!(g.process(x).to_bits(),x.to_bits());}}
#[test]fn all_levels_ramp_and_settle_at_exact_target(){for db in 0..=9{let mut g=Gain::default();g.target(db).unwrap();let mut last=1.;for _ in 0..RAMP_SAMPLES{let v=g.process(1.) as f64;assert!(v>=last-1e-6);assert!(v<=10f64.powf(db as f64/20.)+1e-6);last=v;}assert!(g.settled());assert!((g.process(1.) as f64-10f64.powf(db as f64/20.)).abs()<1e-6);}}
#[test]fn invalid_target_is_not_clamped_or_applied(){let mut g=Gain::default();assert!(g.target(10).is_err());assert_eq!(g.process(0.1).to_bits(),0.1f32.to_bits());}
#[test]fn reset_ramps_to_exact_original(){let mut g=Gain::default();g.target(9).unwrap();for _ in 0..RAMP_SAMPLES{g.process(1.);}g.target(0).unwrap();for _ in 0..RAMP_SAMPLES{g.process(1.);}for x in [-0.2,0.,0.7]{assert_eq!(g.process(x).to_bits(),x.to_bits());}}
#[test]fn rapid_change_restarts_from_current_gain_without_jump(){let mut g=Gain::default();g.target(9).unwrap();for _ in 0..100{g.process(1.);}let before=g.process(1.);g.target(1).unwrap();let after=g.process(1.);assert!((before-after).abs()<0.002);}
}
