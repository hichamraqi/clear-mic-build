#![allow(dead_code, clippy::needless_range_loop)] // legacy clock code, frozen; see docs/lint-allow-list.md
//! Source-only bounded asynchronous clock matching. Needs Windows audio validation.
//! Exact DFN3 first, this sinc stage next, unchanged approved gain/limiter last.
use rubato::{Resampler,SincFixedIn,SincInterpolationParameters,SincInterpolationType,WindowFunction};
use std::collections::VecDeque;
const FRAME:usize=480;
// Soft-pressure recovery is separate from the unchanged 8-packet driver and
// 4-packet software storage caps. At 1000ppm, draining one 10ms packet takes
// 10 seconds even without opposing device drift; a 2-second deadline cannot
// establish failure. Compare two 2-second means over each 20-second window.
// Require at least half a packet (5ms) of recovery and never wait >60 seconds.
// These are frame-count budgets, with the existing wall-time watchdog separate.
// v33: backlog is measured against 150 ms (the measured standing depth of the virtual cable is 50-80 ms),
// not the old 60 ms, which counted normal cable depth as backlog and ended sessions after ~20 s.
const SOFT_FILL:usize=FRAME*15;
#[derive(Default)]struct Recovery{frames:u32,first_sum:u64,last_sum:u64,failure:Option<&'static str>}
impl Recovery{
 fn update(&mut self,fill:usize)->Result<(),String>{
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
#[derive(Default)]struct Servo{ticks:u64,filtered:f64,integral:f64,correction:f64,recovery:Recovery}
impl Servo{
 fn update(&mut self,fill:usize)->Result<f64,String>{
  self.ticks+=1;
  // Startup prefill is intentional, not clock error. Do not wind up on it.
  if self.ticks<200{return Ok(1.)}
  self.recovery.update(fill)?;
  let error=1440.-fill as f64;
  self.filtered+=0.01*(error-self.filtered);
  self.integral=(self.integral+self.filtered*1e-9).clamp(-0.001,0.001);
  let wanted=(self.filtered*5e-7+self.integral).clamp(-0.001,0.001);
  self.correction+=(wanted-self.correction).clamp(-0.000002,0.000002);
  Ok(1.+self.correction)
 }
}
pub struct Clock{resampler:SincFixedIn<f32>,output:Vec<Vec<f32>>,pending:VecDeque<f32>,servo:Servo,limiter:clear_mic::limiter::Limiter,makeup:clear_mic::limiter::Makeup,gain:clear_mic::gain::Gain,gain_control:Option<std::sync::Arc<std::sync::atomic::AtomicU32>>,smart_boost:bool}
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
  Ok(Self{resampler,output,pending:VecDeque::with_capacity(FRAME*4),servo:Servo::default(),limiter:clear_mic::limiter::Limiter::new(),makeup:clear_mic::limiter::Makeup::default(),gain:clear_mic::gain::Gain::default(),gain_control,smart_boost})
 }
 pub fn push(&mut self,frame:&[f32;FRAME],driver_queued_samples:usize)->Result<(),String>{
  self.gain.target(self.gain_control.as_ref().map(|c|c.load(std::sync::atomic::Ordering::Relaxed)).unwrap_or(0)).map_err(str::to_string)?;
  if frame.iter().any(|x|!x.is_finite()){return Err("Non-finite DFN3 result before clock matching".into())}
  let ratio=self.servo.update(driver_queued_samples+self.pending.len())?;
  self.resampler.set_resample_ratio(ratio,true).map_err(|e|e.to_string())?;
  let (_,count)=self.resampler.process_into_buffer(&[&frame[..]],&mut self.output,None).map_err(|e|e.to_string())?;
  if self.pending.len()+count>FRAME*4{return Err("Clock packetizer exceeded fixed capacity".into())}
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
 pub fn extra_db(&self)->u32{self.gain.db()}
 pub fn ppm(&self)->i32{(self.servo.correction*1_000_000.).round() as i32}
}
#[cfg(test)]mod tests{use super::*;
 #[test]fn bounded_servo_tracks_small_clock_offsets(){for drift in [-0.0003,0.,0.0003]{let mut servo=Servo::default();let mut q=1312.;for n in 0..90000{let ratio=servo.update(q as usize).unwrap();q+=480.*(ratio-(1.+drift));assert!((300.0..2880.0).contains(&q),"drift {drift}, n {n}, q {q}");assert!((0.999..=1.001).contains(&ratio));}assert!((q-1440.).abs()<5.,"{q}");}}
 #[test]fn resampled_output_uses_approved_peak_ceiling(){let mut clock=Clock::new(true).unwrap();let mut out=[0.;480];let input=[3.;480];let mut packets=0;for _ in 0..400{clock.push(&input,1000).unwrap();while clock.pop(&mut out){packets+=1;assert!(out.iter().all(|v|v.is_finite()&&v.abs()<=0.890001));}}assert!(packets>390);}
 #[test]fn rejects_nonfinite_and_sustained_pressure(){let mut clock=Clock::new(true).unwrap();assert!(clock.push(&[f32::NAN;480],0).is_err());let mut servo=Servo::default();for _ in 0..2200{let _=servo.update(8000);}assert!(servo.update(8000).is_err());}
}
#[cfg(test)]mod recovery_regressions{
 use super::*;
 #[test]fn flat_or_increasing_pressure_is_rejected_in_finite_window(){for rising in [false,true]{let mut r=Recovery::default();for n in 0..1999{r.update((SOFT_FILL+480)+if rising{n/10}else{0}).unwrap();}assert!(r.update((SOFT_FILL+480)+if rising{200}else{0}).is_err());}}
 #[test]fn recovering_pressure_has_absolute_sixty_second_ceiling(){let mut r=Recovery::default();for n in 0..6000{r.update((SOFT_FILL+2320)-n/5).unwrap();}assert!(r.update(SOFT_FILL+800).unwrap_err().contains("sixty-second"));}
 #[test]fn failed_recovery_latches_until_new_instance(){let mut r=Recovery::default();for _ in 0..1999{r.update(SOFT_FILL+480).unwrap();}assert!(r.update(SOFT_FILL+480).is_err());assert!(r.update(1440).is_err());}
 #[test]fn recovery_resets_only_at_existing_soft_threshold(){let mut r=Recovery::default();for _ in 0..1900{r.update(SOFT_FILL+480).unwrap();}r.update(SOFT_FILL).unwrap();assert_eq!(r.frames,0);for _ in 0..1999{r.update(SOFT_FILL+480).unwrap();}assert!(r.update(SOFT_FILL+480).is_err());}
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
   assert!(clock.pending.len()<FRAME);assert!((0.999..=1.001).contains(&(1.+clock.servo.correction)));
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
