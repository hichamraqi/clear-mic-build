//! Unfiltered music path (v34 task B). Pure logic only: the WinMM code in bin/win moves 10 ms blocks in and
//! out and nothing else. Music never enters DeepFilterNet, the voice gain, the voice limiter or the voice
//! clock servo. Each consumer (call route, headphones) owns its resampler and servo, so the music capture
//! clock, the call clock and the headphone clock stay independent.
use crate::transport::Route;
use rubato::{Resampler,SincFixedIn,SincInterpolationParameters,SincInterpolationType,WindowFunction};
use std::collections::VecDeque;

/// 48 kHz stereo frames, 10 ms per block.
pub const RATE:f32=48000.;
pub const BLOCK:usize=480;
/// Underrun fade length (5 ms) and gain-ramp length for level changes (10 ms).
pub const FADE:usize=240;
pub const RAMP:u32=480;
/// Standing fill each consumer aims for (40 ms). The servo steers the resampler ratio towards it.
pub const TARGET_FILL:usize=1920;
/// Hard bounds per consumer. Above these the oldest frames are dropped and counted (overrun).
pub const MAX_FILL:usize=BLOCK*8;
/// Final limiter ceiling: the same approved 0.89 as the voice limiter (about -1 dBFS). cable.rs refuses above 0.890001.
pub const CEILING:f32=0.89;
/// Final limiter look-ahead: 2 ms.
pub const LOOKAHEAD:usize=96;
/// Level range in dB for the call and the headphones.
pub const DB_MIN:i32=-30;
pub const DB_MAX:i32=30;
pub const CALL_DB_DEFAULT:i32=-6;
pub const PHONES_DB_DEFAULT:i32=0;
/// Ducking: -9 dB, 20 ms attack, 400 ms release, voice counted as active above -40 dBFS RMS.
pub const DUCK_DB:f32=-9.;
pub const DUCK_ATTACK_S:f32=0.020;
pub const DUCK_RELEASE_S:f32=0.400;
pub const VOICE_ACTIVE_DB:f32=-40.;
/// Limiter gain recovery time constant (50 ms).
const LIMITER_RELEASE_S:f32=0.050;

/// dB to linear gain for a level inside the supported range, otherwise an error and nothing applied.
pub fn level_gain(db:i32)->Result<f32,&'static str>{
 if (DB_MIN..=DB_MAX).contains(&db){Ok(10f32.powf(db as f32/20.))}else{Err("Music level outside supported range")}
}

/// Linear gain that moves to a new target over RAMP samples. Unchanged target means no movement.
#[derive(Clone,Copy,Debug)]
pub struct Ramp{cur:f32,target:f32,step:f32,left:u32}
impl Ramp{
 pub fn new(gain:f32)->Self{Self{cur:gain,target:gain,step:0.,left:0}}
 pub fn set(&mut self,gain:f32){if gain!=self.target{self.target=gain;self.left=RAMP;self.step=(gain-self.cur)/RAMP as f32;}}
 #[allow(clippy::should_implement_trait)] // legacy name, kept so callers do not change
 pub fn next(&mut self)->f32{
  if self.left>0{self.cur+=self.step;self.left-=1;if self.left==0{self.cur=self.target;}}
  self.cur
 }
}

/// Stereo peak limiter with a fixed look-ahead. The gain applied to a sample never exceeds the gain that
/// keeps that sample under the ceiling, so the output is bounded for every input. Gain returns towards 1
/// slowly; only the look-ahead window's minimum can lower it, so release never overshoots.
pub struct StereoLimiter{held:VecDeque<[f32;2]>,required:VecDeque<f32>,gain:f32,release:f32,pub hits:u64,pub invalid:u64}
impl Default for StereoLimiter{fn default()->Self{Self::new()}}
impl StereoLimiter{
 pub fn new()->Self{Self{held:VecDeque::with_capacity(LOOKAHEAD+2),required:VecDeque::with_capacity(LOOKAHEAD+2),gain:1.,release:1.-(-1./(LIMITER_RELEASE_S*RATE)).exp(),hits:0,invalid:0}}
 pub fn process(&mut self,input:[f32;2])->[f32;2]{
  if !input[0].is_finite()||!input[1].is_finite(){self.invalid+=1;return [0.;2]}
  let peak=input[0].abs().max(input[1].abs());
  let need=if peak>CEILING{self.hits+=1;CEILING/peak}else{1.};
  self.required.push_back(need);self.held.push_back(input);
  if self.required.len()>LOOKAHEAD+1{self.required.pop_front();}
  if self.held.len()<=LOOKAHEAD{return [0.;2]}
  let out=self.held.pop_front().unwrap_or([0.;2]);
  let limit=self.required.iter().copied().fold(1.,f32::min);
  self.gain=if limit<self.gain{limit}else{(self.gain+(1.-self.gain)*self.release).min(limit)};
  let v=[out[0]*self.gain,out[1]*self.gain];
  [v[0].clamp(-CEILING,CEILING),v[1].clamp(-CEILING,CEILING)]
 }
}

/// Ducking of the music by the voice level. Block RMS decides active/idle, per-sample envelope smooths it.
pub struct Ducker{enabled:bool,gain:f32,target:f32,attack:f32,release:f32}
impl Ducker{
 pub fn new(enabled:bool)->Self{Self{enabled,gain:1.,target:1.,attack:(-1./(DUCK_ATTACK_S*RATE)).exp(),release:(-1./(DUCK_RELEASE_S*RATE)).exp()}}
 /// Live toggle from the UI thread. Turning off releases the envelope back to unity instead of snapping.
 pub fn set_enabled(&mut self,on:bool){self.enabled=on}
 pub fn block(&mut self,voice:&[f32;BLOCK]){
  if !self.enabled{self.target=1.;return}
  let mean=voice.iter().map(|x|(*x as f64)*(*x as f64)).sum::<f64>()/BLOCK as f64;
  let db=10.*(mean+1e-20).log10();
  self.target=if db>VOICE_ACTIVE_DB as f64{10f32.powf(DUCK_DB/20.)}else{1.};
 }
 #[allow(clippy::should_implement_trait)] // legacy name, kept so callers do not change
 pub fn next(&mut self)->f32{
  if !self.enabled{self.gain=1.+(self.gain-1.)*self.release;return self.gain}
  let k=if self.target<self.gain{self.attack}else{self.release};
  self.gain=self.target+(self.gain-self.target)*k;
  self.gain
 }
}

/// Mixer for the call route: voice (mono, already approved) plus music (stereo), summed after the voice chain.
pub struct CallMixer{level:Ramp,ducker:Ducker,limiter:StereoLimiter}
impl CallMixer{
 pub fn new(gain:f32,ducking:bool)->Self{Self{level:Ramp::new(gain),ducker:Ducker::new(ducking),limiter:StereoLimiter::new()}}
 pub fn set_level(&mut self,gain:f32){self.level.set(gain)}
 pub fn set_ducking(&mut self,on:bool){self.ducker.set_enabled(on)}
 pub fn limiter_hits(&self)->u64{self.limiter.hits}
 pub fn mix(&mut self,voice:&[f32;BLOCK],music:&[[f32;2];BLOCK],out:&mut[[f32;2];BLOCK]){
  self.ducker.block(voice);
  for n in 0..BLOCK{
   let g=self.level.next()*self.ducker.next();
   let v=voice[n];
   out[n]=self.limiter.process([v+music[n][0]*g,v+music[n][1]*g]);
  }
 }
}

/// Headphone monitor: music only, its own level and its own limiter.
pub struct MonitorMixer{level:Ramp,limiter:StereoLimiter}
impl MonitorMixer{
 pub fn new(gain:f32)->Self{Self{level:Ramp::new(gain),limiter:StereoLimiter::new()}}
 pub fn set_level(&mut self,gain:f32){self.level.set(gain)}
 pub fn limiter_hits(&self)->u64{self.limiter.hits}
 pub fn mix(&mut self,music:&[[f32;2];BLOCK],out:&mut[[f32;2];BLOCK]){
  for n in 0..BLOCK{let g=self.level.next();out[n]=self.limiter.process([music[n][0]*g,music[n][1]*g]);}
 }
}

/// Counters that the logs and the status text read. Plain numbers, no audio.
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub struct Counters{pub underruns:u64,pub underrun_frames:u64,pub overruns:u64,pub resets:u64,pub ppm:i32}

/// Servo with the same gains and clamp as the voice clock (clock.rs), aimed at TARGET_FILL.
#[derive(Default)]
struct Servo{ticks:u64,filtered:f64,integral:f64,correction:f64}
impl Servo{
 fn update(&mut self,fill:usize)->f64{
  self.ticks+=1;
  if self.ticks<200{return 1.}
  let error=TARGET_FILL as f64-fill as f64;
  self.filtered+=0.01*(error-self.filtered);
  self.integral=(self.integral+self.filtered*1e-9).clamp(-0.001,0.001);
  let wanted=(self.filtered*5e-7+self.integral).clamp(-0.001,0.001);
  self.correction+=(wanted-self.correction).clamp(-0.000002,0.000002);
  1.+self.correction
 }
}

/// One consumer of the music stream: input FIFO -> sinc resampler (ratio from the servo) -> output FIFO.
/// Silence before the first block, a 5 ms fade on underrun and a 5 ms fade-in on recovery.
/// Never an error: music trouble must not stop the voice session.
pub struct Consumer{
 input:VecDeque<[f32;2]>,output:VecDeque<[f32;2]>,resampler:SincFixedIn<f32>,obuf:Vec<Vec<f32>>,
 servo:Servo,primed:bool,underrunning:bool,fade:usize,recover:usize,hold:[f32;2],counters:Counters,
}
impl Consumer{
 pub fn new()->Result<Self,String>{
  let params=SincInterpolationParameters{sinc_len:256,f_cutoff:0.95,oversampling_factor:128,interpolation:SincInterpolationType::Cubic,window:WindowFunction::BlackmanHarris2};
  let resampler=SincFixedIn::<f32>::new(1.,1.002,params,BLOCK,2).map_err(|e|e.to_string())?;
  let obuf=resampler.output_buffer_allocate(true);
  Ok(Self{input:VecDeque::with_capacity(MAX_FILL*2),output:VecDeque::with_capacity(MAX_FILL*2),resampler,obuf,servo:Servo::default(),primed:false,underrunning:false,fade:FADE,recover:FADE,hold:[0.;2],counters:Counters::default()})
 }
 /// Drop everything and start over. Used when the music source stops or restarts.
 pub fn reset(&mut self){
  self.input.clear();self.output.clear();self.resampler.reset();self.servo=Servo::default();self.primed=false;
  self.underrunning=false;self.fade=FADE;self.recover=0;self.hold=[0.;2];self.counters.resets+=1;self.counters.ppm=0;
 }
 pub fn counters(&self)->Counters{self.counters}
 pub fn fill(&self)->usize{self.input.len()+self.output.len()}
 pub fn push(&mut self,block:&[[f32;2]]){
  for f in block{if self.input.len()>=MAX_FILL{self.input.pop_front();self.counters.overruns+=1;}self.input.push_back(*f);}
 }
 pub fn pull(&mut self,out:&mut[[f32;2];BLOCK]){
  if !self.primed{
   if self.fill()<TARGET_FILL{out.fill([0.;2]);return}
   self.primed=true;
  }
  let ratio=self.servo.update(self.fill());
  self.counters.ppm=((ratio-1.)*1e6).round() as i32;
  if self.resampler.set_resample_ratio(ratio,true).is_ok(){
   let mut left=Vec::with_capacity(BLOCK);let mut right=Vec::with_capacity(BLOCK);
   while self.input.len()>=BLOCK{
    left.clear();right.clear();
    for f in self.input.drain(..BLOCK){left.push(f[0]);right.push(f[1]);}
    if let Ok((_,n))=self.resampler.process_into_buffer(&[&left[..],&right[..]],&mut self.obuf,None){
     for i in 0..n{self.output.push_back([self.obuf[0][i],self.obuf[1][i]]);}
    }else{self.counters.resets+=1;break}
   }
  }
  while self.fill()>MAX_FILL{self.output.pop_front();self.counters.overruns+=1;}
  for frame in out.iter_mut(){
   match self.output.pop_front(){
    Some(s)=>{
     if self.underrunning{self.underrunning=false;self.recover=0;}
     let g=if self.recover<FADE{self.recover+=1;self.recover as f32/FADE as f32}else{1.};
     *frame=[s[0]*g,s[1]*g];self.hold=s;
    }
    None=>{
     if !self.underrunning{self.underrunning=true;self.fade=0;self.counters.underruns+=1;}
     self.counters.underrun_frames+=1;
     let g=if self.fade<FADE{1.-self.fade as f32/FADE as f32}else{0.};
     self.fade=(self.fade+1).min(FADE);
     *frame=[self.hold[0]*g,self.hold[1]*g];
    }
   }
  }
 }
}

/// Feedback guard. A music cable must be a virtual cable, must not be the voice route itself, and its
/// capture end must not be the voice route's loopback. The headphones must not be any virtual cable.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum GuardRefusal{NotACable,SameAsVoiceRoute,NoCapturePair,CaptureIsVoiceLoopback,HeadphonesAreCable,SameCableFamily}
impl GuardRefusal{
 pub fn text(self)->&'static str{match self{
  Self::NotACable=>"The music device is not a virtual cable. Choose the cable your player outputs to.",
  Self::SameAsVoiceRoute=>"The music cable is the same cable as the call route. Choose the other cable.",
  Self::NoCapturePair=>"No matching capture end was found for this cable. Music is not started.",
  Self::CaptureIsVoiceLoopback=>"The music capture end is the call route loopback. Music is not started.",
  Self::SameCableFamily=>"The music cable is another input of the same VB-CABLE as the call route. It is not a second cable and would mix music with the voice path. Music needs a separate cable from a different product, for example VB-Audio HiFi Cable. Music is not started.",
  Self::HeadphonesAreCable=>"The headphones device is a virtual cable. Choose your real headphones or speakers.",
 }}
}
/// First output that is not a virtual cable. A cue beep fallback must never enter the call route,
/// and waveOut cannot name the default device, so the safe fallback is the first non-cable output.
pub fn first_non_cable(outputs:&[String])->Option<usize>{outputs.iter().position(|n|!looks_like_cable(n))}
/// MME (waveIn/waveOut) device names are cut to 31 characters. True when the cut name is the start of the full name.
pub fn mme_name_matches(full:&str,mme:&str)->bool{
 let cut:String=full.chars().take(31).collect();
 cut==mme
}
/// True for names of virtual cables this app knows (VB-CABLE family and the VAC line device).
pub fn looks_like_cable(name:&str)->bool{
 let l=name.to_ascii_lowercase();
 l.contains("cable")||l.starts_with("line ")||l.contains("voicemeeter")
}
/// Music uses only the 16-channel VB-CABLE pair. MME names are cut to 31 characters, so pairing uses the
/// stable prefix: render "CABLE In 16ch ..." pairs with the capture end "CABLE Output 16ch ...".
pub fn capture_prefix(render_name:&str)->Option<&'static str>{
 if render_name.starts_with("CABLE In 16ch"){Some("CABLE Output 16ch")}else{None}
}
/// Capture-end name prefixes for a music render device. VB-CABLE 16ch has one; Voicemeeter AUX Input
/// (strip fed to bus B2) and VAIO3 Input (bus B3) have the current driver name and the older one.
/// Voicemeeter "Input" (B1) is deliberately not accepted: it is the usual Windows sound device.
pub fn capture_prefixes(render_name:&str)->Option<&'static [&'static str]>{
 let l=render_name.to_ascii_lowercase();
 if l.starts_with("cable in 16ch"){return Some(&["CABLE Output 16ch"])}
 if l.starts_with("voicemeeter aux input"){return Some(&["Voicemeeter Out B2","Voicemeeter Aux Output"])}
 if l.starts_with("voicemeeter vaio3 input"){return Some(&["Voicemeeter Out B3","Voicemeeter VAIO3 Output"])}
 None
}
/// Only VB-CABLE capture ends are checked against the VB hardware id; Voicemeeter's are matched by name alone.
pub fn needs_vb_cable_identity(prefixes:&[&str])->bool{prefixes.iter().any(|p|p.starts_with("CABLE Output"))}
/// Decides whether an opened music capture identity is acceptable. `identity`
/// is None when the driver identity could not be confirmed. VB-CABLE routes
/// keep the strict cable check; other routes (e.g. Voicemeeter, whose
/// recording end has no VB-CABLE hardware id) only refuse Clear Mic's own
/// capture. The device was already chosen by a unique name match.
pub fn opened_identity_ok(vb_only:bool, identity:Option<(bool,bool)>)->bool{
 match (vb_only,identity){
  (true,None)=>false,
  (true,Some((cable,_)))=>cable,
  (false,None)=>true,
  (false,Some((_,own)))=>!own,
 }
}
/// Live music level changes are clamped to the level combo's range (-30..=+30 dB).
pub fn clamp_level_db(db:i32)->i32{db.clamp(-30,30)}
/// Index of the one capture name matching any prefix (case-insensitive). Zero or several hits: refuse, never guess.
pub fn unique_capture_any(prefixes:&[&str],names:&[String])->Option<usize>{
 let hits:Vec<usize>=names.iter().enumerate().filter(|(_,n)|{let l=n.to_ascii_lowercase();prefixes.iter().any(|p|l.starts_with(&p.to_ascii_lowercase()))}).map(|(i,_)|i).collect();
 if hits.len()==1{Some(hits[0])}else{None}
}
/// Index of the one capture name that starts with the prefix. Zero or several matches: refuse, never guess.
pub fn unique_capture(prefix:&str,names:&[String])->Option<usize>{
 let hits:Vec<usize>=names.iter().enumerate().filter(|(_,n)|n.starts_with(prefix)).map(|(i,_)|i).collect();
 if hits.len()==1{Some(hits[0])}else{None}
}
pub fn music_cable_check(render_name:&str,voice:Route)->Result<&'static [&'static str],GuardRefusal>{
 if !looks_like_cable(render_name){return Err(GuardRefusal::NotACable)}
 if voice.accepts_render_label(render_name){return Err(GuardRefusal::SameAsVoiceRoute)}
 // VB-CABLE's "CABLE In 16ch" is the same cable as "CABLE Input" (one driver, one pipe); both cannot be used at once.
 if voice==Route::VbCable&&render_name.to_ascii_lowercase().starts_with("cable in"){return Err(GuardRefusal::SameCableFamily)}
 let prefixes=capture_prefixes(render_name).ok_or(GuardRefusal::NoCapturePair)?;
 if prefixes.iter().any(|p|p.eq_ignore_ascii_case(voice.recording_label())){return Err(GuardRefusal::CaptureIsVoiceLoopback)}
 Ok(prefixes)
}
pub fn headphones_check(name:&str,music_render:Option<&str>)->Result<(),GuardRefusal>{
 if looks_like_cable(name){return Err(GuardRefusal::HeadphonesAreCable)}
 if music_render.is_some_and(|m|m.eq_ignore_ascii_case(name)){return Err(GuardRefusal::HeadphonesAreCable)}
 Ok(())
}

#[cfg(test)]
mod tests{
 use super::*;

 #[test]
 fn first_non_cable_picks_the_first_real_output(){
  assert_eq!(first_non_cable(&["CABLE Input (VB-Audio Virtual Cable)".into(),"Headphones (Realtek)".into()]),Some(1));
  assert_eq!(first_non_cable(&["Headphones (Realtek)".into(),"CABLE Input (VB-Audio Virtual Cable)".into()]),Some(0));
  assert_eq!(first_non_cable(&["CABLE Input (VB-Audio Virtual Cable)".into()]),None);
  assert_eq!(first_non_cable(&[]),None);
 }

 fn tone(freq:f32,amp:f32,start:usize,n:usize)->Vec<[f32;2]>{(start..start+n).map(|i|{let v=amp*(2.*std::f32::consts::PI*freq*i as f32/RATE).sin();[v,v]}).collect()}

 #[test]
 fn level_range_is_checked_and_gains_are_exact(){
  assert!((level_gain(0).unwrap()-1.).abs()<1e-6);
  assert!((level_gain(-6).unwrap()-0.501187).abs()<1e-5);
  assert_eq!(level_gain(-31),Err("Music level outside supported range"));
  assert!(level_gain(31).is_err());
  assert!(level_gain(30).is_ok()&&level_gain(-30).is_ok());
  // The UI clamp and the gain table must agree across the whole combo range.
  for x in -40..=40{let c=clamp_level_db(x);assert!((level_gain(c).unwrap()-10f32.powf(c as f32/20.)).abs()<1e-5,"level_gain(clamp_level_db({x}))");}
 }

 #[test]
 fn ramp_moves_in_ten_ms_and_lands_exactly(){
  let mut r=Ramp::new(1.);r.set(0.5);let mut last=1.;
  for _ in 0..RAMP{let v=r.next();assert!(v<=last+1e-6&&v>=0.5-1e-6);last=v;}
  assert_eq!(r.next().to_bits(),0.5f32.to_bits());
  let mut same=Ramp::new(0.25);same.set(0.25);assert_eq!(same.next().to_bits(),0.25f32.to_bits());
 }

 #[test]
 fn limiter_is_transparent_below_ceiling_after_delay(){
  let mut l=StereoLimiter::new();let x:Vec<[f32;2]>=tone(997.,0.5,0,4800);let mut y=Vec::new();
  for s in &x{y.push(l.process(*s));}
  for i in LOOKAHEAD..x.len(){assert_eq!(y[i][0].to_bits(),x[i-LOOKAHEAD][0].to_bits(),"sample {i}");}
  assert_eq!(l.hits,0);
 }

 #[test]
 fn limiter_bounds_full_scale_input_and_counts_reductions(){
  let mut l=StereoLimiter::new();let mut max=0f32;
  for n in 0..48000{let v=if n%500<250{2.0}else{-2.0};let y=l.process([v,v*0.5]);max=max.max(y[0].abs()).max(y[1].abs());assert!(y.iter().all(|s|s.is_finite()));}
  assert!(max<=CEILING+1e-6,"max {max}");
  assert!(l.hits>40000);
 }

 #[test]
 fn limiter_rejects_non_finite_without_nan(){let mut l=StereoLimiter::new();let y=l.process([f32::NAN,0.]);assert_eq!(y,[0.,0.]);assert_eq!(l.invalid,1);}

 #[test]
 fn music_at_plus_six_with_full_scale_voice_never_exceeds_ceiling(){
  let mut m=CallMixer::new(level_gain(6).unwrap(),false);
  let mut out=[[0f32;2];BLOCK];let music=[[1.0f32,1.0f32];BLOCK];
  for b in 0..100{let voice=[if b%2==0{0.89f32}else{-0.89};BLOCK];m.mix(&voice,&music,&mut out);for f in out.iter(){assert!(f[0].abs()<=CEILING+1e-6&&f[1].abs()<=CEILING+1e-6);}}
  assert!(m.limiter_hits()>0);
 }

 #[test]
 fn music_path_is_not_attenuated_by_a_noise_model(){
  // A tone only on the music input must come out at the configured level within 0.1 dB (no DeepFilterNet here).
  let gain=level_gain(-6).unwrap();let mut c=Consumer::new().unwrap();let mut m=CallMixer::new(gain,false);
  let src=tone(1000.,0.1,0,48000*2);let mut out_rms=0f64;let mut in_rms=0f64;let mut count=0usize;
  let zeros=[0f32;BLOCK];let mut mixed=[[0f32;2];BLOCK];let mut pulled=[[0f32;2];BLOCK];
  for (bi,chunk) in src.chunks(BLOCK).enumerate(){if chunk.len()<BLOCK{break}c.push(chunk);c.pull(&mut pulled);m.mix(&zeros,&pulled,&mut mixed);
   if bi>=40{for (i,f) in mixed.iter().enumerate(){let _=i;out_rms+=(f[0] as f64).powi(2);count+=1;}}
  }
  // Compare with the input in the same steady window (allow the resampler and the servo's small drift).
  for f in src.iter().skip(40*BLOCK).take(count){in_rms+=(f[0] as f64).powi(2);}
  let db=10.*(out_rms/in_rms).log10();let expected=-6.02;
  assert!((db-expected).abs()<0.1,"music gain {db:.3} dB, expected {expected} dB");
 }

 #[test]
 fn voice_only_has_no_music_content(){
  let mut m=CallMixer::new(1.,false);let mut out=[[0f32;2];BLOCK];let music=[[0f32;2];BLOCK];let voice=[0.1f32;BLOCK];
  for _ in 0..5{m.mix(&voice,&music,&mut out);}
  // Voice passes unchanged (after the 2 ms delay) when music is silent.
  assert!(out.iter().skip(LOOKAHEAD).all(|f|(f[0]-0.1).abs()<1e-6));
 }

 #[test]
 fn drift_sweep_plus_minus_800_ppm_has_no_underrun_and_stays_bounded(){
  for ppm in [-800f64,0.,800.]{
   let mut c=Consumer::new().unwrap();let mut out=[[0f32;2];BLOCK];let mut produced=0f64;let mut pulls=0usize;
   // 60 s of pulls at the nominal 100 Hz; producer runs at (1+ppm) of nominal.
   let mut next_block=0usize;
   for step in 0..3000usize{
    produced+=BLOCK as f64*(1.+ppm*1e-6);
    while (next_block as f64)*(BLOCK as f64)+(BLOCK as f64)<=produced{
     let block:Vec<[f32;2]>=(0..BLOCK).map(|i|{let t=(next_block*BLOCK+i) as f32/RATE;let v=0.2*(2.*std::f32::consts::PI*440.*t).sin();[v,v]}).collect();
     c.push(&block);next_block+=1;
    }
    c.pull(&mut out);pulls+=1;
    if step>300{assert!(out.iter().all(|f|f[0].is_finite()));}
    assert!(c.fill()<=MAX_FILL);
    assert!(c.counters().ppm.abs()<=1000,"ppm {}",c.counters().ppm);
   }
   assert_eq!(pulls,3000);
   let ct=c.counters();
   assert_eq!(ct.underruns,0,"ppm {ppm}: {ct:?}");
   assert_eq!(ct.overruns,0,"ppm {ppm}: {ct:?}");
  }
 }

 #[test]
 fn underrun_fades_to_silence_without_a_step(){
  let mut c=Consumer::new().unwrap();let mut out=[[0f32;2];BLOCK];
  // Prime with a steady 0.5 tone, then stop the source.
  for next in 0..80usize{let block:Vec<[f32;2]>=(0..BLOCK).map(|i|{let t=(next*BLOCK+i) as f32/RATE;let v=0.5*(2.*std::f32::consts::PI*300.*t).sin();[v,v]}).collect();c.push(&block);c.pull(&mut out);}
  let mut prev=out[BLOCK-1][0];let mut max_step=0f32;let mut frames=Vec::new();
  // About 4 blocks were buffered, so the source runs dry during these 8 pulls.
  for _ in 0..8{c.pull(&mut out);for f in out.iter(){frames.push(f[0]);}}
  for f in &frames{max_step=max_step.max((f-prev).abs());prev = *f;}
  assert!(max_step<0.06,"largest step {max_step}");
  assert!(frames[frames.len()-BLOCK..].iter().all(|v|v.abs()<1e-6));
  assert!(c.counters().underruns>=1);
 }

 #[test]
 fn silent_source_never_errors_and_counts_as_underrun_only_after_start(){
  let mut c=Consumer::new().unwrap();let mut out=[[1f32;2];BLOCK];
  for _ in 0..50{c.pull(&mut out);assert!(out.iter().all(|f|*f==[0.,0.]));}
  assert_eq!(c.counters().underruns,0);
  assert_eq!(c.counters().overruns,0);
 }

 #[test]
 fn overrun_drops_oldest_and_is_counted(){
  let mut c=Consumer::new().unwrap();for _ in 0..40{let block=vec![[0.1f32;2];BLOCK];c.push(&block);}
  assert!(c.input.len()<=MAX_FILL);assert!(c.counters().overruns>0);
 }

 #[test]
 fn two_consumers_are_independent(){
  let mut a=Consumer::new().unwrap();let mut b=Consumer::new().unwrap();let mut oa=[[0f32;2];BLOCK];let mut ob=[[0f32;2];BLOCK];
  for n in 0..200{let block=vec![[0.3f32;2];BLOCK];a.push(&block);if n%2==0{b.push(&block);}a.pull(&mut oa);b.pull(&mut ob);}
  assert_eq!(a.counters().underruns,0);
  assert!(b.counters().underruns>0);
 }

 #[test]
 fn ducking_lowers_music_quickly_and_releases_slowly(){
  let mut d=Ducker::new(true);let loud=[0.3f32;BLOCK];let quiet=[0.0001f32;BLOCK];
  let mut g=1.;for _ in 0..10{d.block(&loud);for _ in 0..BLOCK{g=d.next();}}
  let target=10f32.powf(DUCK_DB/20.);assert!((g-target).abs()<0.02,"ducked gain {g}");
  d.block(&quiet);for _ in 0..(BLOCK*10){g=d.next();} // 100 ms: release is 400 ms, so well under half is back
  assert!(g<target+0.3*(1.-target),"released too fast: {g}");
  for _ in 0..(BLOCK*200){d.block(&quiet);for _ in 0..BLOCK{g=d.next();}}
  assert!((g-1.).abs()<0.01,"not released: {g}");
  let off=Ducker::new(false);let mut o=off;let mut v=0.;for _ in 0..10{o.block(&loud);v=o.next();}assert_eq!(v,1.);
  let mut live=Ducker::new(true);for _ in 0..10{live.block(&loud);for _ in 0..BLOCK{live.next();}}assert!(live.gain<0.9,"ducked, gain {}",live.gain);
  live.set_enabled(false);let mut back=0.;for _ in 0..200{live.block(&loud);for _ in 0..BLOCK{back=live.next();}}assert!((back-1.).abs()<0.01,"released to unity after live toggle off, got {back}");
 }

 #[test]
 fn guard_truth_table_for_music_cable(){
  let v=Route::VbCable;
  // 16ch is the same VB-CABLE as the voice route: never a second cable. Its render name now matches the
  // route endpoint itself (spaces and the driver suffix are normalised), so the refusal names the route.
  assert_eq!(music_cable_check("CABLE In 16ch (VB-Audio Virtual Cable)",v),Err(GuardRefusal::SameAsVoiceRoute));
  assert_eq!(music_cable_check("CABLE In 16ch (VB-Audio Virtua",v),Err(GuardRefusal::SameAsVoiceRoute));
  // A partial name that is not the route endpoint still names the cable family.
  assert_eq!(music_cable_check("CABLE In",v),Err(GuardRefusal::SameCableFamily));
  assert!(GuardRefusal::SameCableFamily.text().contains("HiFi"));
  assert_eq!(music_cable_check("CABLE Input (VB-Audio Virtual Cable)",v),Err(GuardRefusal::SameAsVoiceRoute));
  assert_eq!(music_cable_check("CABLE Input",v),Err(GuardRefusal::SameAsVoiceRoute));
  assert_eq!(music_cable_check("Microphone (USB Headset)",v),Err(GuardRefusal::NotACable));
  assert_eq!(music_cable_check("Speakers (Realtek)",v),Err(GuardRefusal::NotACable));
    assert_eq!(music_cable_check("Line 1 (Virtual Audio Cable)",v),Err(GuardRefusal::NoCapturePair));
  assert_eq!(music_cable_check("CABLE In 16ch (VB-Audio Virtual Cable)",Route::Vac471Lite),Ok(&["CABLE Output 16ch"][..]));
 }

 #[test]
 fn voicemeeter_aux_is_an_independent_music_cable(){
  for v in [Route::VbCable,Route::Vac471Lite]{
   assert_eq!(music_cable_check("Voicemeeter AUX Input (VB-Audio Voicemeeter VAIO)",v),Ok(&["Voicemeeter Out B2","Voicemeeter Aux Output"][..]));
   assert!(music_cable_check("Voicemeeter AUX Input (VB-Audio",v).is_ok());
   assert_eq!(music_cable_check("Voicemeeter VAIO3 Input (VB-Audio Voicemeeter VAIO)",v),Ok(&["Voicemeeter Out B3","Voicemeeter VAIO3 Output"][..]));
   // B1 / main Voicemeeter Input is not accepted (it is the usual system sound device).
   assert_eq!(music_cable_check("Voicemeeter Input (VB-Audio Voicemeeter VAIO)",v),Err(GuardRefusal::NoCapturePair));
   assert_eq!(music_cable_check("Voicemeeter In 1 (VB-Audio Voicemeeter VAIO)",v),Err(GuardRefusal::NoCapturePair));
  }
  // Still never the voice route itself.
  assert_eq!(music_cable_check("CABLE Input (VB-Audio Virtual Cable)",Route::VbCable),Err(GuardRefusal::SameAsVoiceRoute));
  // Voicemeeter devices are never accepted as headphones or monitor.
  assert_eq!(headphones_check("Voicemeeter Input (VB-Audio Voicemeeter VAIO)",None),Err(GuardRefusal::HeadphonesAreCable));
  assert_eq!(headphones_check("Voicemeeter AUX Input (VB-Audio Voicemeeter VAIO)",None),Err(GuardRefusal::HeadphonesAreCable));
  assert!(headphones_check("Speakers (Realtek(R) Audio)",Some("Voicemeeter AUX Input (VB-Audio Voicemeeter VAIO)")).is_ok());
 }
 #[test]
 fn voicemeeter_capture_is_matched_by_name_exactly_once(){
  let p=["Voicemeeter Out B2","Voicemeeter Aux Output"];
  let caps:Vec<String>=["Voicemeeter Out B1 (VB-Audio Voi","Voicemeeter Out B2 (VB-Audio Voi","CABLE Output (VB-Audio Virtual ","Microphone (USB Headset)"].iter().map(|s|s.to_string()).collect();
  assert_eq!(unique_capture_any(&p,&caps),Some(1));
  let old:Vec<String>=["Voicemeeter Output (VB-Audio Voic","Voicemeeter Aux Output (VB-Audio V"].iter().map(|s|s.to_string()).collect();
  assert_eq!(unique_capture_any(&p,&old),Some(1));
  // both names present or none: refuse, never guess.
  let both=vec![caps[1].clone(),old[1].clone()];
  assert_eq!(unique_capture_any(&p,&both),None);
  assert_eq!(unique_capture_any(&p,&caps[2..]),None);
  assert!(!needs_vb_cable_identity(&p));assert!(needs_vb_cable_identity(&["CABLE Output 16ch"]));
 }

 #[test]
 fn opened_identity_truth_table(){
  assert!(!opened_identity_ok(true,None));
  assert!(opened_identity_ok(true,Some((true,false))));
  assert!(opened_identity_ok(true,Some((true,true))));
  assert!(!opened_identity_ok(true,Some((false,false))));
  assert!(!opened_identity_ok(true,Some((false,true))));
  assert!(opened_identity_ok(false,None));
  assert!(opened_identity_ok(false,Some((true,false))));
  assert!(opened_identity_ok(false,Some((false,false))));
  assert!(!opened_identity_ok(false,Some((false,true))));
  assert!(!opened_identity_ok(false,Some((true,true))));
 }
 #[test]fn clamp_level_db_stays_in_combo_range(){
  assert_eq!(clamp_level_db(-30),-30);
  assert_eq!(clamp_level_db(30),30);
  assert_eq!(clamp_level_db(-31),-30);
  assert_eq!(clamp_level_db(31),30);
  assert_eq!(clamp_level_db(-9),-9);
 }

 #[test]
 fn guard_truth_table_for_headphones(){
  assert!(headphones_check("Headphones (USB Audio)",None).is_ok());
  assert!(headphones_check("Speakers (Realtek)",Some("CABLE In 16ch (VB-Audio Virtual Cable)")).is_ok());
  assert_eq!(headphones_check("CABLE Input (VB-Audio Virtual Cable)",None),Err(GuardRefusal::HeadphonesAreCable));
  assert_eq!(headphones_check("CABLE In 16ch (VB-Audio Virtual Cable)",Some("CABLE In 16ch (VB-Audio Virtual Cable)")),Err(GuardRefusal::HeadphonesAreCable));
  assert_eq!(headphones_check("Line 1 (Virtual Audio Cable)",None),Err(GuardRefusal::HeadphonesAreCable));
 }

 #[test]
 fn capture_is_chosen_only_when_exactly_one_matches(){
  let captures:Vec<String>=["CABLE Output (VB-Audio Virtual Cable)","CABLE Output 16ch (VB-Audio Vir","Microphone (USB Headset)"].iter().map(|s|s.to_string()).collect();
  assert_eq!(unique_capture("CABLE Output 16ch",&captures),Some(1));
  assert_eq!(unique_capture("CABLE Output (",&captures),Some(0));
  assert_eq!(unique_capture("CABLE Output 16ch (VB-Audio Virtual",&[]),None);
  let twice=vec![captures[1].clone(),captures[1].clone()];
  assert_eq!(unique_capture("CABLE Output 16ch",&twice),None);
 }

 #[test]
 fn mme_truncated_names_match_only_their_full_name(){
  let full="CABLE Output 16ch (VB-Audio Virtual Cable)";
  let cut="CABLE Output 16ch (VB-Audio Vir";
  assert_eq!(cut.chars().count(),31);
  assert!(mme_name_matches(full,cut));
  assert!(!mme_name_matches(full,"CABLE Output 16ch (VB-Audio Virtuel"));
  assert!(!mme_name_matches("CABLE Output (VB-Audio Virtual Cable)","CABLE Output 16ch (VB-Audio Vir"));
  assert!(mme_name_matches("Speakers (Realtek)","Speakers (Realtek)"));
 }

 #[test]
 fn voice_route_is_unaffected_when_music_source_is_empty(){
  // Isolation: the voice side produces exactly one packet per call whatever the music consumer does.
  let mut c=Consumer::new().unwrap();let mut m=CallMixer::new(1.,true);let mut music=[[0f32;2];BLOCK];let voice=[0.2f32;BLOCK];
  let mut out=[[0f32;2];BLOCK];let mut packets=0;
  for _ in 0..500{c.pull(&mut music);m.mix(&voice,&music,&mut out);packets+=1;}
  assert_eq!(packets,500);
  assert!(out.iter().all(|f|f[0].is_finite()&&f[0].abs()<=CEILING+1e-6));
 }
 #[test]
 fn consumer_fades_to_silence_on_a_stall_and_recovers_when_audio_returns(){
  let mut c=Consumer::new().unwrap();let block=tone(440.,0.5,0,BLOCK);
  for _ in 0..8{c.push(&block);}
  let mut out=[[0f32;2];BLOCK];
  for _ in 0..4{c.pull(&mut out);}
  assert_eq!(c.counters().underruns,0,"primed with the target fill: no underrun yet");
  // The music source stops: the output must reach exact silence, never hold one sample forever.
  for _ in 0..6{c.pull(&mut out);}
  assert!(c.counters().underruns>=1);
  assert!(out.iter().all(|f|f[0]==0.&&f[1]==0.),"a stalled consumer is silent");
  // The source comes back: the fade-in restores the level and no new underrun is counted.
  let underruns=c.counters().underruns;
  for _ in 0..8{c.push(&block);}
  let mut peak=0f32;
  for _ in 0..6{c.pull(&mut out);for f in out.iter(){peak=peak.max(f[0].abs());}}
  assert_eq!(c.counters().underruns,underruns,"no underrun once the source is back");
  assert!(peak>0.4,"the music is audible again: {peak}");
 }

 #[test]
 fn consumer_drops_the_oldest_when_the_source_floods_it(){
  let mut c=Consumer::new().unwrap();let block=tone(440.,0.25,0,BLOCK);
  for _ in 0..40{c.push(&block);}
  assert!(c.fill()<=MAX_FILL,"the backlog stays bounded: {}",c.fill());
  assert!(c.counters().overruns>0,"the oldest frames were dropped and counted");
  let mut out=[[0f32;2];BLOCK];c.pull(&mut out);
  assert!(out.iter().any(|f|f[0].abs()>0.1),"the newest music still plays");
 }
}
