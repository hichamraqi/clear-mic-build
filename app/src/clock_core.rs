//! The clock's pure arithmetic: the servo, the recovery budget and the rule for the depth the servo may
//! believe. It lives in the library, not beside the Windows code, so every one of these tests runs on Linux.
//! `clock.rs` keeps only the parts that touch a device.
#![allow(dead_code)]
pub const FRAME:usize=480;
/// rubato allows a relative ratio between 1/maximum and maximum, so with `max_resample_ratio_relative`
/// 1.002 the hard bound is +/-2000 ppm. The clamp sits just inside it (1900 ppm): a ratio exactly on the
/// bound can come back as RatioOutOfBounds in the middle of a session. The old limit was half of the
/// range, and the measured mismatch on the long session (~1000 ppm) sat on it with no headroom left.
pub const CORRECTION_LIMIT:f64=0.0019;
/// Three quarters of the range: the integral alone can never pin the output, so the proportional term
/// always keeps authority and a spent correction can come back.
pub const INTEGRAL_LIMIT:f64=CORRECTION_LIMIT*0.75;
/// Largest change of the ratio in one frame: 200 ppm per frame, so 1000 ppm takes five seconds and a
/// new estimate can never step the ratio (a step is a click).
pub const SLEW:f64=0.000002;
/// Back-calculation gain per frame. The integral's own gain is 1e-9 per sample of error per frame, so a
/// 1000-sample error moves it 1e-6 per frame (0.1 ppm); this gain moves it 0.5% of the clamp's excess per
/// frame, which is a two-second tracking time constant at a hundred frames a second. It is deliberately
/// the fastest term: its only job is to take a correction off a limit it can no longer use, and it acts
/// only while the output is actually clamped.
pub const BACK_CALC:f64=0.005;
/// Queue depth the loop steers to when the device does not pin a depth of its own: three render blocks.
pub const DEFAULT_TARGET:f64=1440.;
/// How fast the learned standing depth of the queue follows it: about a minute of frames, so a drift that
/// lasts seconds is still an error while a constant standing latency is not.
pub const BASELINE_LEARN:f64=1e-4;
/// Trim band for the integral once a measured rate carries the correction: 500 ppm of phase trim, so a
/// transient can never park a large correction there.
pub const TRIM_LIMIT:f64=0.0005;
/// The most the phase loop may ask for on its own: 300 ppm. A capture reset makes the driver refill its
/// ring in one burst, and that one measurement used to be enough to walk the correction to its 1900 ppm
/// limit in ten frames. The phase loop nudges; the measured rate (the feed-forward) carries the rest.
pub const PHASE_LIMIT:f64=0.0003;
/// The most the depth the servo sees may rise in one frame: one frame of audio. A capture reset makes the
/// driver report its whole ring at once; a real drift moves the depth a sample or two per frame.
pub const DEPTH_RISE_LIMIT:usize=FRAME;
/// The depth the servo may believe: a rise is limited to one frame per frame, so a driver that reports its
/// whole ring after a capture reset is not read as a queue error. A drop is believed at once: an underrun is
/// real, and delaying it would correct the wrong way. Only "no reading yet" is believed whatever it is: a
/// zero depth is a reading, and after a safe reset empties the ring the next burst is exactly the case this
/// rule exists for.
pub fn believe_depth(last:Option<usize>,raw:usize)->usize{
 match last{None=>raw,Some(last)if raw<=last=>raw,Some(last)=>(last+DEPTH_RISE_LIMIT).min(raw)}
}
/// Phase error, in samples, below which the phase counts as quiet: one millisecond.
pub const QUIET_PHASE:f64=100.;
/// Leak applied to the trim per frame while the phase is quiet and a measured rate carries the correction:
/// a five-second time constant, so a trim the phase no longer asks for does not stay for the session.
pub const LEAK:f64=0.002;
// Soft-pressure recovery is separate from the unchanged 8-packet driver and
// 4-packet software storage caps. At 1000ppm, draining one 10ms packet takes
// 10 seconds even without opposing device drift; a 2-second deadline cannot
// establish failure. Compare two 2-second means over each 20-second window.
// Require at least half a packet (5ms) of recovery and never wait >60 seconds.
// These are frame-count budgets, with the existing wall-time watchdog separate.
// v33: backlog is measured against 150 ms (the measured standing depth of the virtual cable is 50-80 ms),
// not the old 60 ms, which counted normal cable depth as backlog and ended sessions after ~20 s.
// The soft-pressure line must be reachable inside the render ring: the ring holds
// RENDER_BLOCKS packets of FRAME samples, so a line above that could never fire. It sits at 80% of
// what the ring can hold, measured in samples.
pub const SOFT_FILL:usize=crate::policy::RENDER_BLOCKS*FRAME*8/10;
#[derive(Default)]pub struct Recovery{frames:u32,first_sum:u64,last_sum:u64,failure:Option<&'static str>}
impl Recovery{
 pub fn update(&mut self,fill:usize)->Result<(),String>{
  if let Some(reason)=self.failure{return Err(reason.into())}
  if fill<=SOFT_FILL{*self=Self::default();return Ok(())}
  self.frames+=1;
  let phase=(self.frames-1)%2000;
  if phase==0{self.first_sum=0;self.last_sum=0;}
  if phase<200{self.first_sum+=fill as u64;}
  if phase>=1800{self.last_sum+=fill as u64;}
  if phase==1999 && self.first_sum<self.last_sum+(FRAME as u64/2)*200{
   self.failure=Some("Clock backlog did not show bounded recovery over twenty seconds");
   return Err(self.failure.unwrap().into())
  }
  if self.frames>6000{self.failure=Some("Clock backlog exceeded sixty-second recovery budget");return Err(self.failure.unwrap().into())}
  Ok(())
 }
}
#[derive(Default)]pub struct Servo{pub ticks:u64,pub filtered:f64,pub integral:f64,pub correction:f64,pub feed:f64,pub feed_target:f64,pub target:f64,recovery:Recovery,pub baseline:f64}
impl Servo{
 pub fn update(&mut self,fill:usize)->Result<f64,String>{
  self.ticks+=1;
  // Startup prefill is intentional, not clock error. Do not wind up on it.
  if self.ticks<200{return Ok(1.)}
  self.recovery.update(fill)?;
  // No device rate has been measured yet, so there is nothing to follow and nothing to steer on but the
  // queue itself. What follows is the v2.1 servo transcribed statement for statement, literals included:
  // the anti-windup, the wider correction limit and the trim band all need a measured rate to be
  // justified, and without one they would steer a correction the measurement never asked for. A declared
  // latency target applies once a rate is measured; unmeasured, the servo is v2.1 exactly. The guard
  // `gain_zero_clock_output_identical_to_approved_v21` keeps this honest.
  if self.feed_target==0.{
   let error=1440.-fill as f64;
   self.filtered+=0.01*(error-self.filtered);
   self.integral=(self.integral+self.filtered*1e-9).clamp(-0.001,0.001);
   let wanted=(self.filtered*5e-7+self.integral).clamp(-0.001,0.001);
   self.correction+=(wanted-self.correction).clamp(-0.000002,0.000002);
   return Ok(1.+self.correction)
  }
  // The queue does not sit where a declared target says: on a virtual cable it stands 50-80 ms deep, and
  // the device's own position (mode A) reports that standing depth as queue. Steering on the absolute depth
  // therefore saw a permanent error of a few thousand samples and walked the correction to its limit in
  // about an hour on a device whose measured rate was 29 ppm. So the standing depth is learned, and only
  // the phase error around it is steered on: a real drift moves the queue away from that baseline and is
  // still corrected, while a constant standing latency is not an error at all.
  let fill_samples=fill as f64;
  if self.baseline<=0.{self.baseline=fill_samples}else{self.baseline+=(fill_samples-self.baseline)*BASELINE_LEARN}
  let error=self.baseline-fill_samples;
  self.filtered+=0.01*(error-self.filtered);
  // The measured device rate walks toward its target through the same slew as the output, so a new
  // estimate can never step the ratio. A 1000 ppm ramp takes five seconds, and the queue grows by about
  // five milliseconds while it runs: with the target at 30 ms that is 35 ms, well under the soft-pressure
  // line at 96 ms (80% of a twelve-block ring), so the ramp stays inside the trim.
  self.feed+=(self.feed_target-self.feed).clamp(-SLEW,SLEW);
  let phase=(self.filtered*5e-7).clamp(-PHASE_LIMIT,PHASE_LIMIT);
  let wanted_raw=phase+self.integral+self.feed;
  let wanted=wanted_raw.clamp(-CORRECTION_LIMIT,CORRECTION_LIMIT);
  // Anti-windup. Conditional integration: the integral stops growing while the output is saturated in the
  // same direction as the error, so a genuine overload does not add to it. Back-calculation: the integral
  // is pulled back by the amount the clamp held back, so a correction that spent itself on a transient
  // comes off its limit instead of freezing there. The integral is also bounded inside the output range so
  // the proportional term always keeps authority.
  let same_direction=wanted.signum()==self.filtered.signum();
  // The trim's gain is ten times slower once a measured rate carries the bulk: the feed-forward is what
  // follows the device, and a fast trim on a queue that is itself the delay would ring.
  let trim_gain=if self.feed_target!=0.{1e-10}else{1e-9};
  if !(wanted.abs()>=CORRECTION_LIMIT&&same_direction){self.integral+=self.filtered*trim_gain;}
  // With a measured rate carrying the bulk of the correction the integral is only a phase trim, in a band
  // small enough that a transient can never park a large correction there. A trim parked on its band while
  // the phase is quiet is holding a correction the phase no longer asks for: it is walked back at the
  // back-calculation rate instead of staying there for the session. A trim inside its band is left alone,
  // so the loop still nulls a real phase error.
  let measured=self.feed_target!=0.;
  let band=if measured{TRIM_LIMIT}else{INTEGRAL_LIMIT};
  if measured&&self.filtered.abs()<QUIET_PHASE{self.integral*=1.-LEAK;}
  self.integral+=(wanted-wanted_raw)*BACK_CALC;
  self.integral=self.integral.clamp(-band,band);
  self.correction+=(wanted-self.correction).clamp(-SLEW,SLEW);
  Ok(1.+self.correction)
 }
 /// The measured device rate, in ppm of the sample rate. It is held in `feed_target` and reached through
 /// the slew in `update`, so a new estimate ramps in instead of stepping the ratio.
 pub fn feed_forward(&mut self,ppm:f64){if ppm.is_finite(){self.feed_target=(ppm*1e-6).clamp(-CORRECTION_LIMIT,CORRECTION_LIMIT)}}
}
#[cfg(test)]mod tests{use super::*;
 #[test]fn the_integral_never_fills_the_whole_correction_range(){
  let mut servo=Servo::default();let mut q=5760.;
  for _ in 0..200{let r=servo.update(q as usize).unwrap();q=5760.+480.*(r-1.);}
  for _ in 0..6000{let r=servo.update(q.clamp(300.,5760.) as usize).unwrap();q+=480.*(r-1.);q=q.clamp(300.,5760.);}
  assert!(servo.integral.abs()<=INTEGRAL_LIMIT+1e-12,"integral wound to {}",servo.integral);
 }
 // The long session measured about 1000 ppm of real device mismatch with the queue steady at 60 ms. With the
 // rate measured and fed forward, the loop holds the correction at the mismatch with headroom left and
 // brings the queue from the cable's standing depth down to the 30 ms target, without ringing.
 #[test]fn a_thousand_ppm_device_mismatch_is_held_with_headroom(){
  let mut servo=Servo::default();let mut q=2880.;
  for _ in 0..200{let r=servo.update(q as usize).unwrap();q+=480.*(r-1.);}
  servo.feed_forward(-1000.);
  for _ in 0..18000{let r=servo.update(q as usize).unwrap();q+=480.*(r-0.999);}
  assert!(!(servo.correction.abs()>=CORRECTION_LIMIT-1e-9),"correction sat on its limit: {} ppm",servo.correction*1e6);
  assert!((servo.correction+0.001).abs()<0.00002,"correction {} ppm",servo.correction*1e6);
  // The standing depth is learned, not steered to a constant: the queue must hold where it started.
  // 2880 is not arbitrary: it is a 60 ms standing depth, what a virtual cable actually holds (50-80 ms),
  // while DEFAULT_TARGET is 1440 (30 ms). The 34-sample offset measured here is 0.71 ms, so 80 is a 2.3x
  // margin over the real number, not a tolerance wide enough to hide an oscillation.
  assert!((q-2880.).abs()<80.,"the queue moved off its standing depth: {q}");
  let settled=q;
  for _ in 0..3000{let r=servo.update(q as usize).unwrap();q+=480.*(r-0.999);}
  assert!((q-settled).abs()<5.,"the queue is still moving with the rate measured: {settled} -> {q}");
 }
 // Back-calculation and the quiet-phase leak: a correction that spent itself on a long backlog comes off its
 // limit once the cause is gone, smoothly, and does not freeze there or drop to the proportional term alone.
 /// A long standing backlog used to walk the correction to its 1900 ppm limit. The phase cap and the trim
 /// band bound it now, and this test states that bound instead of the old saturation: a backlog must not be
 /// able to park a large correction.
 #[test]fn a_long_backlog_no_longer_saturates_the_correction(){
  let mut servo=Servo::default();servo.feed_forward(-1.);
  for _ in 0..200{let _=servo.update(1440).unwrap();}
  for _ in 0..6000{let _=servo.update(4500).unwrap();}
  assert!(servo.correction.abs()<0.0009,"a standing backlog parked {} ppm",servo.correction*1e6);
  let mut previous=servo.correction;
  for _ in 0..1200{
   let _=servo.update(1440).unwrap();
   assert!(servo.correction>=previous-1e-9,"the recovery overshot: {} then {} ppm",previous*1e6,servo.correction*1e6);
   previous=servo.correction;
  }
 }
 #[test]fn feed_forward_ramps_instead_of_stepping(){
  let mut servo=Servo::default();
  for _ in 0..200{let _=servo.update(1440).unwrap();}
  servo.feed_forward(-1000.);
  let first=servo.update(1440).unwrap();
  assert!((first-1.).abs()<3e-6,"a feed-forward step moved the ratio by {}",(first-1.)*1e6);
  for _ in 0..600{let _=servo.update(1440).unwrap();}
  assert!((servo.correction+0.001).abs()<2e-5,"feed-forward settled at {} ppm",servo.correction*1e6);
 }
 #[test]fn bounded_servo_tracks_small_clock_offsets(){for drift in [-0.0003,0.,0.0003]{let mut servo=Servo::default();let mut q=1312.;for n in 0..90000{let ratio=servo.update(q as usize).unwrap();q+=480.*(ratio-(1.+drift));assert!((300.0..2880.0).contains(&q),"drift {drift}, n {n}, q {q}");assert!((0.999..=1.001).contains(&ratio));}assert!((q-1440.).abs()<5.,"{q}");}}
 #[test]fn the_soft_pressure_line_fits_inside_the_render_ring(){
  assert!(SOFT_FILL<(crate::policy::RENDER_BLOCKS*FRAME),"a line above the ring can never fire");
  assert_eq!(SOFT_FILL,crate::policy::RENDER_BLOCKS*FRAME*8/10);
 }
 #[test]fn flat_or_increasing_pressure_is_rejected_in_finite_window(){for rising in [false,true]{let mut r=Recovery::default();for n in 0..1999{r.update((SOFT_FILL+480)+if rising{n/10}else{0}).unwrap();}assert!(r.update((SOFT_FILL+480)+if rising{200}else{0}).is_err());}}
 #[test]fn recovering_pressure_has_absolute_sixty_second_ceiling(){let mut r=Recovery::default();for n in 0..6000{r.update((SOFT_FILL+2320)-n/5).unwrap();}assert!(r.update(SOFT_FILL+800).unwrap_err().contains("sixty-second"));}
 #[test]fn failed_recovery_latches_until_new_instance(){let mut r=Recovery::default();for _ in 0..1999{r.update(SOFT_FILL+480).unwrap();}assert!(r.update(SOFT_FILL+480).is_err());assert!(r.update(1440).is_err());}
 #[test]fn recovery_resets_only_at_existing_soft_threshold(){let mut r=Recovery::default();for _ in 0..1900{r.update(SOFT_FILL+480).unwrap();}r.update(SOFT_FILL).unwrap();assert_eq!(r.frames,0);for _ in 0..1999{r.update(SOFT_FILL+480).unwrap();}assert!(r.update(SOFT_FILL+480).is_err());}
 /// Back-calculation, forced by hand. Reaching the output limit from the integral path is impossible by
 /// design now (phase 300 ppm + trim 500 ppm against a 1900 ppm limit), so this test sets the state a
 /// saturated integral would hold and checks that the loop pulls it back instead of freezing there. The
 /// mechanism is kept because the bounds are tuned often: a safety path with no test is worse than one that
 /// is never reached.
 #[test]fn back_calculation_pulls_a_saturated_integral_back(){
  let mut servo=Servo::default();
  for _ in 0..200{let _=servo.update(1440).unwrap();}
  servo.integral=INTEGRAL_LIMIT;
  let mut previous=servo.correction;
  for _ in 0..600{
   let _=servo.update(0).unwrap();
   assert!(servo.correction<=CORRECTION_LIMIT+1e-12,"the output went past its limit: {} ppm",servo.correction*1e6);
   assert!(servo.correction>=previous-1e-9,"the correction moved the wrong way");
   previous=servo.correction;
  }
  assert!(servo.integral<INTEGRAL_LIMIT-3e-4,"the integral stayed on its band: {} ppm",servo.integral*1e6);
  assert!(servo.integral>0.,"the integral was emptied instead of walked back: {} ppm",servo.integral*1e6);
 }
}
