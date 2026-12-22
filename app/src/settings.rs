//! Remembered choices, so the app can come back the way it was left. Plain `key=value` text in %LOCALAPPDATA%\ClearMic\settings.txt.
//! Holds device and pack NAMES and numbers only: no audio, no secrets. A damaged or odd file never stops the app: bad values fall back to defaults.
pub const MAX_FILE:usize=16*1024;
const MAX_VALUE:usize=300;

#[derive(Debug,Clone,PartialEq)]
pub struct Settings{
 pub input_name:String,
 pub input_interface:String,
 /// 0 or 1, index in the route list.
 pub route:Option<u8>,
 pub gain_db:u32,
 pub music_on:bool,
 pub music_render:String,
 /// Empty means no headphone monitor.
 pub music_phones:String,
 pub call_db:i32,
 pub phones_db:i32,
 pub ducking:bool,
 /// Noise reduction before the audio is sent. On by default: it removes steady hum and hiss for little CPU.
 pub noise_reduction:bool,
 /// Which noise-reduction model runs when it is on. DFN3 is the default and the lightest; the DPDFNet
 /// models are stronger and cost more CPU. Applied at Start, never in the middle of a session.
 pub denoise_model:crate::denoise::Model,
 /// How much the model may take out of the voice, in dB. 0 disables the limit; 12 is the model's own default.
 pub attn_limit_db:u32,
 /// Self-monitor: plays the processed voice on this headphones device so the user hears themselves. Empty means off.
 pub monitor_device:String,
 pub monitor_on:bool,
 /// Monitor level, 0-100 percent.
 pub monitor_volume:u32,
 /// True once the first-run default for "start with Windows" was applied, so a later "off" is never undone.
 pub autostart_defaulted:bool,
 /// Pitch/formant voice changer (shift_params). Off by default: the normal voice.
 pub shift_on:bool,
 pub pitch_semitones:i32,
 pub formant_pct:i32,
 /// Audio-quality switches (see `clear_mic::quality`). Every one of them has its own key in the file,
 /// so a build that does not know a key leaves it at its default instead of losing the whole block.
 pub quality:crate::quality::Quality,
}
impl Default for Settings{fn default()->Self{Self{input_name:String::new(),input_interface:String::new(),route:None,gain_db:0,music_on:false,music_render:String::new(),music_phones:String::new(),call_db:-6,phones_db:0,ducking:false,noise_reduction:true,denoise_model:crate::denoise::Model::Dfn3,attn_limit_db:crate::denoise::DEFAULT_ATTN_LIMIT_DB,monitor_device:String::new(),monitor_on:false,monitor_volume:50,autostart_defaulted:false,shift_on:false,pitch_semitones:0,formant_pct:0,quality:crate::quality::Quality::default()}}}

/// A device name as Windows listed it. Trailing spaces are part of a truncated MME name (32-character
/// limit), so they are kept; only control characters are refused. Comparing two names is `same_name`.
fn name(v:&str)->Option<String>{
 let v=v.strip_suffix('\r').unwrap_or(v);
 if v.chars().count()>MAX_VALUE||v.chars().any(|c|c.is_control()){return None}
 Some(v.to_string())
}
/// True when a saved device name still names the live device: equal (ignoring trailing spaces and case), or
/// a prefix of the live name, which is exactly what an MME name cut at 31 characters looks like. The saved
/// music cable "Voicemeeter AUX Input (VB-Audio" is the live "Voicemeeter AUX Input (VB-Audio Voicemeeter VAIO)".
pub fn same_device(saved:&str,live:&str)->bool{
 let (a,b)=(saved.trim_end(),live.trim_end());
 if a.eq_ignore_ascii_case(b){return true}
 if a.is_empty()||a.len()>=b.len(){return false}
 b.get(..a.len()).is_some_and(|head|head.eq_ignore_ascii_case(a))
}
/// True when two device names mean the same endpoint. Windows cuts an MME name at 31 characters, so the
/// same microphone can be listed with and without a trailing space; case is not significant either.
pub fn same_name(a:&str,b:&str)->bool{a.trim_end().eq_ignore_ascii_case(b.trim_end())}
fn clean(v:&str)->Option<String>{let t=v.trim();if t.chars().count()>MAX_VALUE||t.chars().any(|c|c.is_control()){return None}Some(t.to_string())}
fn flag(v:&str)->Option<bool>{match v{"1"|"true"=>Some(true),"0"|"false"=>Some(false),_=>None}}

impl Settings{
 /// Parses the file text. Unknown keys and bad values are ignored (that key keeps its default).
 pub fn parse(text:&str)->Settings{
  let mut s=Settings::default();
  if text.len()>MAX_FILE{return s}
  for line in text.lines(){
   // Only leading spaces are dropped: a truncated MME device name ends in a space that belongs to it.
   let line=line.trim_start();if line.is_empty()||line.starts_with('#'){continue}
   let Some((k,v))=line.split_once('=')else{continue};let k=k.trim();let t=v.trim();
   match k{
    "input_name"=>if let Some(x)=name(v){s.input_name=x},
    "input_interface"=>if let Some(x)=clean(t){s.input_interface=x},
    "route"=>if let Ok(n)=t.parse::<u8>(){if n<=1{s.route=Some(n)}},
    "gain_db"=>if let Ok(n)=t.parse::<u32>(){s.gain_db=n.min(crate::gain::MAX_EXTRA_DB)},
    "music_on"=>if let Some(b)=flag(t){s.music_on=b},
    "music_render"=>if let Some(x)=clean(t){s.music_render=x},
    "music_phones"=>if let Some(x)=clean(t){s.music_phones=x},
    "call_db"=>if let Ok(n)=t.parse::<i32>(){if (-30..=30).contains(&n){s.call_db=n}},
    "phones_db"=>if let Ok(n)=t.parse::<i32>(){if (-30..=30).contains(&n){s.phones_db=n}},
    "ducking"=>if let Some(b)=flag(t){s.ducking=b},
    "noise_reduction"=>if let Some(b)=flag(t){s.noise_reduction=b},
    // Older files wrote this under a voice-changer name; the value still means the same switch.
    "denoise_before_voice"=>if let Some(b)=flag(t){s.noise_reduction=b},
    "denoise_model"=>if let Some(m)=crate::denoise::Model::parse(t){s.denoise_model=m},
    "attn_limit_db"=>if let Ok(n)=t.parse::<u32>(){s.attn_limit_db=n.min(crate::denoise::MAX_ATTN_LIMIT_DB)},
    "monitor_device"=>if let Some(x)=clean(t){s.monitor_device=x},
    "monitor_on"=>if let Some(b)=flag(t){s.monitor_on=b},
    "monitor_volume"=>if let Ok(n)=t.parse::<u32>(){s.monitor_volume=n.min(100)},
    "shift_on"=>if let Some(b)=flag(t){s.shift_on=b},
    "pitch_semitones"=>if let Ok(n)=t.parse::<i32>(){s.pitch_semitones=crate::shift_params::clamp_pitch(n)},
    "formant_pct"=>if let Ok(n)=t.parse::<i32>(){s.formant_pct=crate::shift_params::clamp_formant(n)},
    "autostart_defaulted"=>if let Some(b)=flag(t){s.autostart_defaulted=b},
    "quality_atten"=>if let Ok(n)=t.parse::<u8>(){s.quality.atten=crate::quality::AttenLim::from_code(n)},
    "quality_model"=>if let Ok(n)=t.parse::<u8>(){s.quality.model=crate::quality::Model::from_code(n)},
    "quality_dehum"=>if let Some(b)=flag(t){s.quality.dehum=b},
    "quality_spectral"=>if let Some(b)=flag(t){s.quality.spectral=b},
    "quality_hum_preset"=>if let Some(v)=crate::quality::HumPreset::from_key(t){s.quality.hum_preset=v},
    "quality_hum_filter"=>if let Some(b)=flag(t){s.quality.hum_filter=b},
    // The high-pass after the model, in Hz. 0 is off. It only applies to a model that needs it
    // (the FastEnhancer family), so a DeepFilterNet3 session ignores it rather than changing
    // under the member's feet.
    "quality_hp_hz"=>if let Ok(n)=t.parse::<u32>(){s.quality.hp_hz=n.min(400)},
    "quality_presence_eq"=>if let Some(b)=flag(t){s.quality.presence_eq=b},
    "quality_level_target"=>if let Some(b)=flag(t){s.quality.level_target=b},
    "quality_post_filter"=>if let Ok(n)=t.parse::<u8>(){s.quality.post_filter=n.min(2)},
    "quality_mask_mean"=>if let Some(b)=flag(t){s.quality.mask_mean=b},
    "quality_dry_wet"=>if let Some(b)=flag(t){s.quality.dry_wet=b},
    "quality_comfort_noise"=>if let Some(b)=flag(t){s.quality.comfort_noise=b},
    _=>{}
   }
  }
  s
 }
 /// What a hand-written file got wrong, in plain words, so the app can repair it and say so instead of
 /// silently using something else: a key the app does not know, a value it refused, a key that was missing.
 pub fn repairs(text:&str)->Vec<String>{
  let parsed=Self::parse(text);
  let canonical=parsed.to_text();
  let norm=|v:&str|{let t=v.trim();match t.to_ascii_lowercase().as_str(){"true"=>"1".to_string(),"false"=>"0".to_string(),_=>t.to_string()}};
  let mut known:Vec<(String,String)>=Vec::new();
  for line in canonical.lines(){let l=line.trim_start();if l.is_empty()||l.starts_with('#'){continue}if let Some((k,v))=l.split_once('='){known.push((k.trim().to_string(),v.trim().to_string()));}}
  let mut seen:Vec<String>=Vec::new();
  let mut out:Vec<String>=Vec::new();
  for line in text.lines(){
   let line=line.trim_start();if line.is_empty()||line.starts_with('#'){continue}
   let Some((k,v))=line.split_once('=')else{continue};
   let k=k.trim().to_string();let v=norm(v);
   seen.push(k.clone());
   match known.iter().find(|(ck,_)|*ck==k){
    None=>out.push(format!("{k}: not a setting this build knows, dropped")),
    Some((_,cv))=>if norm(cv)!=v{out.push(format!("{k}: {v} was not accepted, {cv} is used"))},
   }
  }
  for (k,_) in &known{if !seen.contains(k){out.push(format!("{k}: was missing, added with its default"));}}
  out
 }
 pub fn to_text(&self)->String{
  let b=|x:bool|if x{"1"}else{"0"};
  let one=|v:&str|v.chars().filter(|c|!c.is_control()).collect::<String>();
  format!("# Clear Mic remembered choices. Names and numbers only. Safe to delete.\ninput_name={}\ninput_interface={}\nroute={}\ngain_db={}\nmusic_on={}\nmusic_render={}\nmusic_phones={}\ncall_db={}\nphones_db={}\nducking={}\nnoise_reduction={}\ndenoise_model={}\nattn_limit_db={}\nmonitor_device={}\nmonitor_on={}\nmonitor_volume={}\nautostart_defaulted={}\nshift_on={}\npitch_semitones={}\nformant_pct={}\nquality_atten={}\nquality_model={}\nquality_dehum={}\nquality_spectral={}\nquality_hum_preset={}\nquality_hum_filter={}\nquality_presence_eq={}\nquality_level_target={}\nquality_post_filter={}\nquality_mask_mean={}\nquality_dry_wet={}\nquality_comfort_noise={}\n",
   one(&self.input_name),one(&self.input_interface),self.route.map(|r|r.to_string()).unwrap_or_default(),self.gain_db,b(self.music_on),one(&self.music_render),one(&self.music_phones),self.call_db,self.phones_db,b(self.ducking),b(self.noise_reduction),self.denoise_model.key(),self.attn_limit_db,one(&self.monitor_device),b(self.monitor_on),self.monitor_volume,b(self.autostart_defaulted),b(self.shift_on),self.pitch_semitones,self.formant_pct,self.quality.atten.code(),self.quality.model.code(),b(self.quality.dehum),b(self.quality.spectral),self.quality.hum_preset.key(),b(self.quality.hum_filter),b(self.quality.presence_eq),b(self.quality.level_target),self.quality.post_filter,b(self.quality.mask_mean),b(self.quality.dry_wet),b(self.quality.comfort_noise))
 }
 /// True when there is enough to resume a session without asking: a remembered microphone and route.
 pub fn can_resume(&self)->bool{!self.input_name.is_empty()&&self.route.is_some()}
}

#[cfg(test)]mod tests{use super::*;
 #[test]fn round_trip(){
  let s=Settings{input_name:"Headset (USB Audio)".into(),input_interface:"\\\\?\\swd#mmdevapi#{0.0.0.00000000}.{dev1}".into(),route:Some(1),gain_db:4,music_on:true,music_render:"CABLE-B Input".into(),music_phones:"Headphones".into(),call_db:-9,phones_db:2,ducking:true,noise_reduction:false,denoise_model:crate::denoise::Model::Dpdfnet2,attn_limit_db:18,monitor_device:"Headphones".into(),monitor_on:true,monitor_volume:70,autostart_defaulted:true,shift_on:true,pitch_semitones:-3,formant_pct:0,quality:crate::quality::Quality{hp_hz:0,model:crate::quality::Model::None,atten:crate::quality::AttenLim::Limit20,hum_filter:false,presence_eq:true,level_target:false,post_filter:2,mask_mean:true,dry_wet:true,comfort_noise:true,dehum:true,hum_preset:crate::quality::HumPreset::Deep,spectral:false}};
  assert_eq!(Settings::parse(&s.to_text()),s);
 }
 #[test]fn a_truncated_mme_name_keeps_its_trailing_space(){
  // Windows cuts an MME name at 31 characters, so "Microphone externe (Realtek(R) Audio)" is listed as
  // "Microphone externe (Realtek(R) " with a trailing space. Saving must not lose it, and matching must
  // work with the trimmed form too, so an older settings file keeps working.
  let n="Microphone externe (Realtek(R) ";
  let s=Settings{input_name:n.into(),input_interface:"\\?\\swd#mmdevapi#{0.0.0.00000000}.{abc}".into(),route:Some(0),..Settings::default()};
  let t=Settings::parse(&s.to_text());
  assert_eq!(t.input_name,n,"the trailing space is part of the name");
  assert_eq!(t.input_interface,s.input_interface);
  assert!(same_name(n,"Microphone externe (Realtek(R)"));
  assert!(same_name(n,n.trim_end()));
  assert!(same_name("Headset (USB Audio)","headset (usb audio)"));
  assert!(!same_name("Microphone externe (Realtek(R)","Microphone interne (Realtek(R)"));
 }
 #[test]fn defaults_for_empty_junk_and_oversize(){
  assert_eq!(Settings::parse(""),Settings::default());assert_eq!(Settings::parse("\u{0}\u{1}garbage\n=\n==x"),Settings::default());
  assert_eq!(Settings::parse(&"input_name=x\n".repeat(5000)),Settings::default());
 }
 #[test]fn bad_values_keep_defaults_good_ones_stay(){
  let s=Settings::parse("route=2\ngain_db=999\ncall_db=40\nphones_db=x\nmusic_on=maybe\ninput_name=Mic\nducking=1\nunknown=1");
  assert_eq!(s.route,None);assert_eq!(s.gain_db,crate::gain::MAX_EXTRA_DB);assert_eq!(s.call_db,-6);assert_eq!(s.phones_db,0);assert!(!s.music_on);assert_eq!(s.input_name,"Mic");assert!(s.ducking);
 }
 /// The route a person writes in the file is the route the app opens: `route=0` is VB-CABLE, and only 0 and 1
 /// are a route at all. This is the check for a settings.txt placed by hand before the first Start.
 #[test]fn a_saved_route_is_read_from_the_file(){
  assert_eq!(Settings::parse("route=0\n").route,Some(0),"route=0 must select the first route, VB-CABLE");
  assert_eq!(Settings::parse("route=1\n").route,Some(1));
  assert_eq!(Settings::parse("route=\n").route,None,"an empty value remembers nothing");
  assert_eq!(Settings::parse("route=2\n").route,None,"there is no third route");
  assert_eq!(Settings::parse("route = 0\r\n").route,Some(0),"spaces around the value and a CRLF line are fine");
  assert_eq!(Settings::parse("route=0\n").route,Settings{route:Some(0),..Settings::default()}.route);
 }
 /// A file that is wrong in any way is repaired and the repairs are named: nothing is used in secret.
 #[test]fn a_hand_written_file_says_exactly_what_was_repaired(){
  let r=Settings::repairs("route=7\nquality_hum_filter=maybe\nnoise_reduction=0\nmade_up_key=1\n");
  assert!(r.iter().any(|m|m.starts_with("route:")&&m.contains("not accepted")),"route out of range: {r:?}");
  assert!(r.iter().any(|m|m.starts_with("quality_hum_filter:")),"a refused flag: {r:?}");
  assert!(r.iter().any(|m|m.starts_with("made_up_key:")&&m.contains("dropped")),"an unknown key: {r:?}");
  assert!(r.iter().any(|m|m.starts_with("input_name:")&&m.contains("missing")),"a missing key: {r:?}");
  // A value that is right is never reported, whatever its spelling.
  assert!(Settings::repairs("noise_reduction=true\nroute = 0\r\n").iter().all(|m|!m.starts_with("noise_reduction:")&&!m.starts_with("route:")),"no false repair");
  // A file the app wrote itself is never repaired.
  assert_eq!(Settings::repairs(&Settings::default().to_text()),Vec::<String>::new());
 }
 #[test]fn resume_needs_mic_and_route(){let mut s=Settings::default();assert!(!s.can_resume());s.input_name="M".into();assert!(!s.can_resume());s.route=Some(0);assert!(s.can_resume());}
 #[test]
 fn quality_keys_are_separate_and_bad_values_keep_defaults(){
  let q=crate::quality::Quality::default();
  let s=Settings::parse("quality_atten=20\nquality_model=0\nquality_dehum=0\nquality_spectral=0\nquality_presence_eq=1\nquality_post_filter=9\nquality_hum_filter=maybe");
  assert_eq!(s.quality.atten,crate::quality::AttenLim::Limit20);
  assert_eq!(s.quality.model,crate::quality::Model::None);
  assert!(!s.quality.dehum && !s.quality.spectral,"both saved off here, and off is what comes back");
  assert_eq!(s.quality.post_filter,2,"a value above the last beta reads as the last beta");
  assert!(!s.quality.hum_filter,"a bad flag keeps the default (off since the notch left the chain), it never turns a stage on or off by itself");
  assert!(!s.quality.level_target);
  // A file from before the quality switches existed keeps every default.
  assert_eq!(Settings::parse("input_name=Mic\n").quality,q);
 }
 #[test]fn newlines_in_names_cannot_inject_keys(){
  let s=Settings{input_name:"A\nnoise_reduction=evil".into(),..Settings::default()};let t=Settings::parse(&s.to_text());assert_eq!(t.input_name,"Anoise_reduction=evil");assert!(t.noise_reduction);
 }

 #[test]
 fn a_name_cut_at_31_characters_still_names_its_device(){
  let live="Voicemeeter AUX Input (VB-Audio Voicemeeter VAIO)";
  let cut="Voicemeeter AUX Input (VB-Audio";
  assert_eq!(cut.len(),31);
  assert!(same_device(cut,live),"the truncated saved name still names the live device");
  assert!(same_device(live,cut)==false,"the rule is about the saved name being the shorter one");
  assert!(same_device("Voicemeeter AUX Input (VB-Audio ",live));
  assert!(!same_device("Voicemeeter VAIO3 Input (VB-Audio",live));
  assert!(same_device("CABLE Input (VB-Audio Virtual Cable)","CABLE Input (VB-Audio Virtual Cable)"));
 }
}
