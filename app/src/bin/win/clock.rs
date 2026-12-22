#![allow(dead_code, clippy::needless_range_loop)] // legacy clock code, frozen; see docs/lint-allow-list.md
//! Source-only bounded asynchronous clock matching. Needs Windows audio validation.
//! Exact DFN3 first, this sinc stage next, unchanged approved gain/limiter last.
use rubato::{Resampler,SincFixedIn,SincInterpolationParameters,SincInterpolationType,WindowFunction};
use std::collections::VecDeque;
use clear_mic::clock_core::*;
pub struct Clock{last_depth:Option<usize>,resampler:SincFixedIn<f32>,output:Vec<Vec<f32>>,pending:VecDeque<f32>,servo:Servo,limiter:clear_mic::limiter::Limiter,makeup:clear_mic::limiter::Makeup,gain:clear_mic::gain::Gain,gain_control:Option<std::sync::Arc<std::sync::atomic::AtomicU32>>,smart_boost:bool,trimmed:u64,trims:u64}
impl Clock{
 /// `smart_boost` selects the owner-approved headroom-aware makeup rider. With it
 /// OFF the limiter keeps the frozen fixed +3 dB and output is bit-identical to
 /// approved v2.1; the equivalence guard runs in that mode.
 pub fn new(smart_boost:bool)->Result<Self,String>{Self::with_gain(None,smart_boost)}
 pub fn controlled(control:std::sync::Arc<std::sync::atomic::AtomicU32>,smart_boost:bool)->Result<Self,String>{Self::with_gain(Some(control),smart_boost)}
 fn with_gain(gain_control:Option<std::sync::Arc<std::sync::atomic::AtomicU32>>,smart_boost:bool)->Result<Self,String>{
  let params=SincInterpolationParameters{sinc_len:256,f_cutoff:0.95,oversampling_factor:128,interpolation:SincInterpolationType::Cubic,window:WindowFunction::BlackmanHarris2};
  let resampler=SincFixedIn::<f32>::new(1.,1.002,params,FRAME,1).map_err(|e|e.to_string())?;
  let output=resampler.output_buffer_allocate(true);
  Ok(Self{last_depth:None,resampler,output,pending:VecDeque::with_capacity(FRAME*4),servo:Servo::default(),limiter:clear_mic::limiter::Limiter::new(),makeup:clear_mic::limiter::Makeup::default(),gain:clear_mic::gain::Gain::default(),gain_control,smart_boost,trimmed:0,trims:0})
 }
 pub fn push(&mut self,frame:&[f32;FRAME],driver_queued_samples:usize)->Result<(),String>{
  self.gain.target(self.gain_control.as_ref().map(|c|c.load(std::sync::atomic::Ordering::Relaxed)).unwrap_or(0)).map_err(str::to_string)?;
  if frame.iter().any(|x|!x.is_finite()){return Err("Non-finite DFN3 result before clock matching".into())}
  // The depth is bounded by what the render ring can hold, and a rise is rate-limited: a driver that
  // refills its ring in one burst after a capture reset reports the whole ring at once, and that must not
  // be read as a queue error the servo then chases. A DROP is not rate-limited: an underrun is real, and
  // waiting to believe it would be the wrong way round.
  let raw=(driver_queued_samples+self.pending.len()).min(FRAME*clear_mic::policy::RENDER_BLOCKS);
  let depth=believe_depth(self.last_depth,raw);
  self.last_depth=Some(depth);
  let ratio=self.servo.update(depth)?;
  self.resampler.set_resample_ratio(ratio,true).map_err(|e|e.to_string())?;
  let (_,count)=self.resampler.process_into_buffer(&[&frame[..]],&mut self.output,None).map_err(|e|e.to_string())?;
  // The software packet queue never grows past its fixed capacity and never stops the session: under
  // pressure the OLDEST audio is dropped, because the newest is what the call needs to hear now. The
  // servo keeps steering the depth back to its target, so a trim is the last resort, not the plan.
  if self.pending.len()+count>FRAME*4{
   let excess=self.pending.len()+count-FRAME*4;
   for _ in 0..excess{self.pending.pop_front();}
   self.trimmed=self.trimmed.saturating_add(excess as u64);self.trims+=1;
  }
  // Headroom-aware makeup (owner-approved soft AGC, behind the smart-boost switch):
  // quiet speech keeps the +3 dB lift, loud speech is no longer squashed into the
  // ceiling. OFF leaves the frozen fixed +3 dB: bit-identical to approved v2.1.
  if self.smart_boost{
   let frame_peak=self.output[0][..count].iter().fold(0f64,|m,x|m.max((*x as f64).abs()));
   let db=self.makeup.frame(frame_peak);self.limiter.set_makeup_db(db,count.max(1) as u32);
  }
  for &sample in &self.output[0][..count]{if !sample.is_finite(){return Err("Non-finite clock-matched sample".into())}let limited=self.limiter.process(self.gain.process(sample) as f64) as f32;if !limited.is_finite()||limited.abs()>0.890001{return Err("Invalid approved limiter output".into())}self.pending.push_back(limited);}
  Ok(())
 }
 pub fn pop(&mut self,packet:&mut[f32;FRAME])->bool{clear_mic::packet_copy::pop(&mut self.pending,packet)}
 /// Samples waiting in the software packet queue. The servo steers on this plus the driver's blocks, so
 /// this is what a log has to report to describe the depth the loop actually saw.
 pub fn queued(&self)->usize{self.pending.len()}
 pub fn extra_db(&self)->u32{self.gain.db()}
 /// Samples dropped from the software packet queue under pressure (oldest first), and how many times.
 pub fn trimmed(&self)->(u64,u64){(self.trimmed,self.trims)}
 pub fn ppm(&self)->i32{(self.servo.correction*1_000_000.).round() as i32}
 /// True when the correction is sitting on its limit: the real mismatch is larger than the servo can
 /// follow, so the number it reports is a clamp and not a measurement.
 pub fn saturated(&self)->bool{self.servo.correction.abs()>=CORRECTION_LIMIT-1e-9}
 /// The device rate the render side measured, in ppm of the sample rate. It is applied through the same
 /// slew as the output, so a new estimate ramps in instead of stepping.
 pub fn feed_forward(&mut self,ppm:f64){self.servo.feed_forward(ppm)}
 /// The queue depth the loop steers to. Learned from the depth the device actually holds when the queue
 /// will not come down to the default target.
 /// Learn the queue depth the device actually holds when it refuses the 30 ms target. Bounded: at least
 /// three blocks, at most eight (80 ms), and learned once per session so a depth that only ever rises
 /// cannot leak latency.
 pub fn learn_target(&mut self,samples:u64){
  let (floor,ceiling)=(FRAME as u64*3,FRAME as u64*8);
  if self.servo.target>0.{return}
  if samples>=floor&&samples<=ceiling{self.servo.target=samples as f64}
 }
}

#[cfg(test)]
mod servo_standing_depth_tests{
 use super::*;
 /// The owner's evidence: the correction crept -200 ppm per second (exactly the slew) for an hour on a
 /// device whose measured rate was 29 ppm, until it sat on -1900 ppm and the queue filled. With the
 /// standing depth learned, a constant rate plus a constant (deep) queue must leave the correction alone.
 #[test] fn a_constant_29_ppm_and_a_deep_standing_queue_do_not_wind_the_correction(){
  let mut s=Servo::default();
  s.feed_forward(29.0);
  // One hour of 10 ms frames with the queue standing at 4000 samples (83 ms): deeper than the declared
  // target, which is exactly what a virtual cable reports in mode A.
  for _ in 0..3600*100 { let _=s.update(4000).unwrap(); }
  let ppm=s.correction*1e6;
  assert!((ppm-29.0).abs()<100.0,"correction settled at {ppm:.1} ppm, expected about 29");
  assert!(s.correction.abs()<CORRECTION_LIMIT*0.5,"the correction must not sit near its limit: {:.0} ppm",ppm);
 }
 /// A capture reset makes the driver refill its ring in one burst. That measurement must not latch the
 /// correction on its limit: the phase loop is bounded, so the correction stays near where it was.
 #[test] fn a_queue_burst_after_a_reset_does_not_latch_the_correction(){
  let mut s=Servo::default();
  s.feed_forward(29.0);
  for _ in 0..600 { let _=s.update(4000).unwrap(); }
  let before=s.correction;
  // The burst: the ring edge for a hundred frames, then back to the standing depth.
  for _ in 0..100 { let _=s.update(5760).unwrap(); }
  for _ in 0..600 { let _=s.update(4000).unwrap(); }
  let after=s.correction;
  assert!((after-before).abs()<0.00005,"a reset burst left the correction {:.0} ppm away from where it was",(after-before)*1e6);
  assert!(after.abs()<CORRECTION_LIMIT*0.5,"the correction must not sit on its limit: {:.0} ppm",after*1e6);
 }
 /// A trim left on its band must be walked back, not parked for the session. This is the reviewer's
 /// question about the phase cap: every bound the loop adds has to have a way out, and the way out is the
 /// leak plus back-calculation, exercised here with the trim set where a transient would have left it.
 #[test] fn a_trim_parked_on_its_band_is_walked_back(){
  let mut s=Servo::default();
  s.feed_forward(29.0);
  for _ in 0..1200 { let _=s.update(4000).unwrap(); }
  s.integral=TRIM_LIMIT;
  let parked=s.correction;
  // A measured rate carries the bulk of the correction, so the trim only shifts it: the correction must move
  // off the parked trim, and then it must come back to the device rate instead of staying where the trim held
  // it. Asserting the end state alone would call a walked-back trim "no movement", which is the good outcome.
  let mut furthest=0f64;
  for _ in 0..9000 { let _=s.update(4000).unwrap(); furthest=furthest.max((s.correction-parked).abs()); }
  assert!(s.integral.abs()<TRIM_LIMIT*0.2,"the trim stayed at {:.0} ppm",s.integral*1e6);
  assert!(furthest>0.0003,"the correction never came off the parked trim: it moved {:.0} ppm at most",furthest*1e6);
  assert!((s.correction-s.feed).abs()<0.00001,"the correction settled at {:.0} ppm while the measured rate is {:.0} ppm, so the trim is still holding it",s.correction*1e6,s.feed*1e6);
 }
 /// The other side of the same rule: a real underrun must be believed at once. If the rise limit were applied
 /// to drops too, the loop would sit out an underrun it should be correcting.
 #[test] fn an_underrun_is_believed_at_once(){
  assert_eq!(believe_depth(Some(4000),2880),2880,"a drop must pass");
  assert_eq!(believe_depth(Some(4000),5760),4000+DEPTH_RISE_LIMIT,"a burst must be limited to one frame");
  assert_eq!(believe_depth(None,5760),5760,"the first reading must be believed");
  let mut s=Servo::default();
  s.feed_forward(29.0);
  for _ in 0..1200 { let _=s.update(4000).unwrap(); }
  let before=s.correction;
  for _ in 0..200 { let _=s.update(4000-960).unwrap(); }
  assert!(s.correction-before>0.0001,"an underrun must be corrected, moved only {:.0} ppm",(s.correction-before)*1e6);
 }
 /// A real drift still has to be corrected: the queue moving away from its learned depth must move the
 /// correction away from the measured rate.
 #[test] fn a_queue_that_keeps_growing_is_still_corrected(){
  let mut s=Servo::default();
  s.feed_forward(0.0);
  for _ in 0..600 { let _=s.update(4000).unwrap(); }
  let settled=s.correction;
  for i in 0..600 { let _=s.update(4000+i*2).unwrap(); }
  assert!(s.correction<settled-0.00005,"a growing queue must pull the correction down: {:.0} ppm -> {:.0} ppm",settled*1e6,s.correction*1e6);
 }
}
#[cfg(test)]mod tests{use super::*;
 // The integral may fill only part of the correction range, so the output can never be held on its limit
 // by the integral alone: a spent correction always has room to come back.
 #[test]fn resampled_output_uses_approved_peak_ceiling(){let mut clock=Clock::new(true).unwrap();let mut out=[0.;480];let input=[3.;480];let mut packets=0;for _ in 0..400{clock.push(&input,1000).unwrap();while clock.pop(&mut out){packets+=1;assert!(out.iter().all(|v|v.is_finite()&&v.abs()<=0.890001));}}assert!(packets>390);}
 #[test]fn rejects_nonfinite_and_sustained_pressure(){let mut clock=Clock::new(true).unwrap();assert!(clock.push(&[f32::NAN;480],0).is_err());let mut servo=Servo::default();for _ in 0..2200{let _=servo.update(8000);}assert!(servo.update(8000).is_err());}
 #[test]fn pressure_trims_the_oldest_audio_and_never_grows_or_stops(){
  // Nothing drains the queue here, so every push after the first four hits the capacity.
  let mut clock=Clock::new(true).unwrap();
  for _ in 0..200{clock.push(&[0.25;480],0).unwrap();assert!(clock.pending.len()<=FRAME*4,"queue grew past its capacity");}
  let (samples,trims)=clock.trimmed();
  assert!(trims>0&&samples>0,"pressure must be counted, not ignored");
  // Still producing packets: a trim never ends the session.
  let mut out=[0.;480];let mut packets=0;
  for _ in 0..10{clock.push(&[0.1;480],0).unwrap();while clock.pop(&mut out){packets+=1;}}
  assert!(packets>0);
 }
}
#[cfg(test)]mod recovery_regressions{
 use super::*;
 #[test]fn small_noisy_decrease_is_not_mistaken_for_recovery(){let mut r=Recovery::default();for n in 0..1999{r.update((SOFT_FILL+480)-(n%2)*200).unwrap();}assert!(r.update(SOFT_FILL+280).is_err());}
 // Driver model: completed packets are released only after their last sample
 // plays. At every 10ms capture tick, use actual SincFixedIn output lengths,
 // actual software packetization, and the same 8-packet fail-closed rule.
 fn packets(initial:usize,drift:f64,stall:bool,seconds:usize)->Result<(f64,usize),String>{
  let mut clock=Clock::new(true).unwrap();let mut remaining=initial as f64;let mut high=initial;let mut out=[0.;FRAME];
  for _ in 0..seconds*100{
   if !stall{remaining=(remaining-FRAME as f64*(1.+drift)).max(0.);}
   let queued=(remaining/FRAME as f64).ceil() as usize*FRAME;
   clock.push(&[0.;FRAME],queued)?;
   while clock.pop(&mut out){if (remaining/FRAME as f64).ceil() as usize>=8{return Err("physical capacity".into())}remaining+=FRAME as f64;}
   high=high.max(remaining.ceil() as usize);
   assert!(clock.pending.len()<FRAME);assert!((1.-CORRECTION_LIMIT..=1.+CORRECTION_LIMIT).contains(&(1.+clock.servo.correction)));
  }
  Ok((remaining,high))
 }
 #[test]fn actual_resampler_recovers_quantized_seventy_ms_at_minus300ppm(){let(q,high)=packets(3360,-0.0003,false,90).unwrap();assert!(q<2880.);assert!(high<=3840);}
 #[test]fn actual_resampler_recovers_bounded_eighty_ms_at_nominal_clock(){let(q,high)=packets(3840,0.,false,90).unwrap();assert!(q<2880.);assert!(high<=3840);}
 #[test]fn actual_resampler_nominal_drift_cases_remain_supported(){for d in [-0.0003,0.,0.0003]{let(q,high)=packets(1440,d,false,90).unwrap();assert!(q>0.&&q<2880.);assert!(high<=3840);}}
 #[test]fn stopped_or_excess_mismatch_is_not_unbounded(){assert_eq!(packets(3360,0.,true,90).unwrap_err(),"physical capacity");assert_eq!(packets(3360,-0.003,false,90).unwrap_err(),"physical capacity");}
 #[test]fn scheduler_jitter_and_repeated_bounded_bursts_do_not_skip_audio(){
  for drift in [-0.0003,0.,0.0003]{
   let mut c=Clock::new(true).unwrap();let mut q=1920f64;let mut capture=0f64;let mut produced=0usize;let mut submitted=0usize;let mut out=[0.;FRAME];
   let pauses=[8f64,12.,10.,25.,5.,10.,14.,6.,10.,10.];
   for n in 0..9000{
    let elapsed=pauses[n%pauses.len()];capture+=elapsed;
    q=(q-elapsed*48.*(1.+drift)).max(0.);
    let ready=(capture/10.).floor() as usize;assert!(ready<=3);capture-=ready as f64*10.;
    for _ in 0..ready{
     let queued=(q/FRAME as f64).ceil() as usize*FRAME;c.push(&[0.;FRAME],queued).unwrap();produced+=1;
     while c.pop(&mut out){assert!((q/FRAME as f64).ceil()<8.,"fixed physical cap");q+=FRAME as f64;submitted+=1;}
     assert!(c.pending.len()<FRAME);
    }
   }
   let expected=(9000/pauses.len())*(pauses.iter().sum::<f64>()/10.) as usize;assert_eq!(produced,expected);assert!(submitted.abs_diff(produced)<=produced/1000+2);assert!(q<2880.);
  }
 }

}
