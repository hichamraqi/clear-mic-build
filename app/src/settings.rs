//! Remembered choices, so the app can come back the way it was left. Plain `key=value` text in %LOCALAPPDATA%\ClearMic\settings.txt.
//! Holds device and pack NAMES and numbers only: no audio, no secrets. A damaged or odd file never stops the app: bad values fall back to defaults.
pub const MAX_FILE:usize=16*1024;
const MAX_VALUE:usize=300;

#[derive(Debug,Clone,PartialEq)]
pub struct Settings{
 pub input_name:String,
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
}
impl Default for Settings{fn default()->Self{Self{input_name:String::new(),route:None,gain_db:0,music_on:false,music_render:String::new(),music_phones:String::new(),call_db:-6,phones_db:0,ducking:false,noise_reduction:true,monitor_device:String::new(),monitor_on:false,monitor_volume:50,autostart_defaulted:false,shift_on:false,pitch_semitones:0,formant_pct:0}}}

fn clean(v:&str)->Option<String>{let t=v.trim();if t.chars().count()>MAX_VALUE||t.chars().any(|c|c.is_control()){return None}Some(t.to_string())}
fn flag(v:&str)->Option<bool>{match v{"1"|"true"=>Some(true),"0"|"false"=>Some(false),_=>None}}

impl Settings{
 /// Parses the file text. Unknown keys and bad values are ignored (that key keeps its default).
 pub fn parse(text:&str)->Settings{
  let mut s=Settings::default();
  if text.len()>MAX_FILE{return s}
  for line in text.lines(){
   let line=line.trim();if line.is_empty()||line.starts_with('#'){continue}
   let Some((k,v))=line.split_once('=')else{continue};let (k,v)=(k.trim(),v.trim());
   match k{
    "input_name"=>if let Some(x)=clean(v){s.input_name=x},
    "route"=>if let Ok(n)=v.parse::<u8>(){if n<=1{s.route=Some(n)}},
    "gain_db"=>if let Ok(n)=v.parse::<u32>(){s.gain_db=n.min(crate::gain::MAX_EXTRA_DB)},
    "music_on"=>if let Some(b)=flag(v){s.music_on=b},
    "music_render"=>if let Some(x)=clean(v){s.music_render=x},
    "music_phones"=>if let Some(x)=clean(v){s.music_phones=x},
    "call_db"=>if let Ok(n)=v.parse::<i32>(){if (-30..=30).contains(&n){s.call_db=n}},
    "phones_db"=>if let Ok(n)=v.parse::<i32>(){if (-30..=30).contains(&n){s.phones_db=n}},
    "ducking"=>if let Some(b)=flag(v){s.ducking=b},
    "noise_reduction"=>if let Some(b)=flag(v){s.noise_reduction=b},
    // Older files wrote this under a voice-changer name; the value still means the same switch.
    "denoise_before_voice"=>if let Some(b)=flag(v){s.noise_reduction=b},
    "monitor_device"=>if let Some(x)=clean(v){s.monitor_device=x},
    "monitor_on"=>if let Some(b)=flag(v){s.monitor_on=b},
    "monitor_volume"=>if let Ok(n)=v.parse::<u32>(){s.monitor_volume=n.min(100)},
    "shift_on"=>if let Some(b)=flag(v){s.shift_on=b},
    "pitch_semitones"=>if let Ok(n)=v.parse::<i32>(){s.pitch_semitones=crate::shift_params::clamp_pitch(n)},
    "formant_pct"=>if let Ok(n)=v.parse::<i32>(){s.formant_pct=crate::shift_params::clamp_formant(n)},
    "autostart_defaulted"=>if let Some(b)=flag(v){s.autostart_defaulted=b},
    _=>{}
   }
  }
  s
 }
 pub fn to_text(&self)->String{
  let b=|x:bool|if x{"1"}else{"0"};
  let one=|v:&str|v.chars().filter(|c|!c.is_control()).collect::<String>();
  format!("# Clear Mic remembered choices. Names and numbers only. Safe to delete.\ninput_name={}\nroute={}\ngain_db={}\nmusic_on={}\nmusic_render={}\nmusic_phones={}\ncall_db={}\nphones_db={}\nducking={}\nnoise_reduction={}\nmonitor_device={}\nmonitor_on={}\nmonitor_volume={}\nautostart_defaulted={}\nshift_on={}\npitch_semitones={}\nformant_pct={}\n",
   one(&self.input_name),self.route.map(|r|r.to_string()).unwrap_or_default(),self.gain_db,b(self.music_on),one(&self.music_render),one(&self.music_phones),self.call_db,self.phones_db,b(self.ducking),b(self.noise_reduction),one(&self.monitor_device),b(self.monitor_on),self.monitor_volume,b(self.autostart_defaulted),b(self.shift_on),self.pitch_semitones,self.formant_pct)
 }
 /// True when there is enough to resume a session without asking: a remembered microphone and route.
 pub fn can_resume(&self)->bool{!self.input_name.is_empty()&&self.route.is_some()}
}

#[cfg(test)]mod tests{use super::*;
 #[test]fn round_trip(){
  let s=Settings{input_name:"Headset (USB Audio)".into(),route:Some(1),gain_db:4,music_on:true,music_render:"CABLE-B Input".into(),music_phones:"Headphones".into(),call_db:-9,phones_db:2,ducking:true,noise_reduction:false,monitor_device:"Headphones".into(),monitor_on:true,monitor_volume:70,autostart_defaulted:true,shift_on:true,pitch_semitones:-3,formant_pct:0};
  assert_eq!(Settings::parse(&s.to_text()),s);
 }
 #[test]fn defaults_for_empty_junk_and_oversize(){
  assert_eq!(Settings::parse(""),Settings::default());assert_eq!(Settings::parse("\u{0}\u{1}garbage\n=\n==x"),Settings::default());
  assert_eq!(Settings::parse(&"input_name=x\n".repeat(5000)),Settings::default());
 }
 #[test]fn bad_values_keep_defaults_good_ones_stay(){
  let s=Settings::parse("route=2\ngain_db=999\ncall_db=40\nphones_db=x\nmusic_on=maybe\ninput_name=Mic\nducking=1\nunknown=1");
  assert_eq!(s.route,None);assert_eq!(s.gain_db,crate::gain::MAX_EXTRA_DB);assert_eq!(s.call_db,-6);assert_eq!(s.phones_db,0);assert!(!s.music_on);assert_eq!(s.input_name,"Mic");assert!(s.ducking);
 }
 #[test]fn resume_needs_mic_and_route(){let mut s=Settings::default();assert!(!s.can_resume());s.input_name="M".into();assert!(!s.can_resume());s.route=Some(0);assert!(s.can_resume());}
 #[test]fn newlines_in_names_cannot_inject_keys(){
  let s=Settings{input_name:"A\nnoise_reduction=evil".into(),..Settings::default()};let t=Settings::parse(&s.to_text());assert_eq!(t.input_name,"Anoise_reduction=evil");assert!(t.noise_reduction);
 }
}
