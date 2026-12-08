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
 /// Voice pack folder; empty means Off.
 pub voice_folder:String,
 /// Milliseconds of converted audio buffered before it reaches the render stream. The price of a converter that must never block the audio thread.
 pub voice_latency_ms:u32,
 /// Run DeepFilter before the voice changer. On by default: denoised input converts cleaner (fewer gross pitch errors, less hum in pauses) for little CPU.
 pub denoise_before_voice:bool,
 /// True once the first-run default for "start with Windows" was applied, so a later "off" is never undone.
 pub autostart_defaulted:bool,
}
impl Default for Settings{fn default()->Self{Self{input_name:String::new(),route:None,gain_db:0,music_on:false,music_render:String::new(),music_phones:String::new(),call_db:-6,phones_db:0,ducking:false,voice_folder:String::new(),voice_latency_ms:500,denoise_before_voice:true,autostart_defaulted:false}}}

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
    "voice_folder"=>if let Some(x)=clean(v){if crate::voicepack::safe_rel_path(&x)&&!x.contains('/'){s.voice_folder=x}},
    "voice_latency_ms"=>if let Ok(n)=v.parse::<u32>(){if (100..=1500).contains(&n){s.voice_latency_ms=n}},
    "denoise_before_voice"=>if let Some(b)=flag(v){s.denoise_before_voice=b},
    "autostart_defaulted"=>if let Some(b)=flag(v){s.autostart_defaulted=b},
    _=>{}
   }
  }
  s
 }
 pub fn to_text(&self)->String{
  let b=|x:bool|if x{"1"}else{"0"};
  let one=|v:&str|v.chars().filter(|c|!c.is_control()).collect::<String>();
  format!("# Clear Mic remembered choices. Names and numbers only. Safe to delete.\ninput_name={}\nroute={}\ngain_db={}\nmusic_on={}\nmusic_render={}\nmusic_phones={}\ncall_db={}\nphones_db={}\nducking={}\nvoice_folder={}\nvoice_latency_ms={}\ndenoise_before_voice={}\nautostart_defaulted={}\n",
   one(&self.input_name),self.route.map(|r|r.to_string()).unwrap_or_default(),self.gain_db,b(self.music_on),one(&self.music_render),one(&self.music_phones),self.call_db,self.phones_db,b(self.ducking),one(&self.voice_folder),self.voice_latency_ms,b(self.denoise_before_voice),b(self.autostart_defaulted))
 }
 /// True when there is enough to resume a session without asking: a remembered microphone and route.
 pub fn can_resume(&self)->bool{!self.input_name.is_empty()&&self.route.is_some()}
}

#[cfg(test)]mod tests{use super::*;
 #[test]fn round_trip(){
  let s=Settings{input_name:"Headset (USB Audio)".into(),route:Some(1),gain_db:4,music_on:true,music_render:"CABLE-B Input".into(),music_phones:"Headphones".into(),call_db:-9,phones_db:2,ducking:true,voice_folder:"hicham-quality".into(),voice_latency_ms:800,denoise_before_voice:false,autostart_defaulted:true};
  assert_eq!(Settings::parse(&s.to_text()),s);
 }
 #[test]fn defaults_for_empty_junk_and_oversize(){
  assert_eq!(Settings::parse(""),Settings::default());assert_eq!(Settings::parse("\u{0}\u{1}garbage\n=\n==x"),Settings::default());
  assert_eq!(Settings::parse(&"input_name=x\n".repeat(5000)),Settings::default());
 }
 #[test]fn bad_values_keep_defaults_good_ones_stay(){
  let s=Settings::parse("route=2\ngain_db=999\ncall_db=40\nphones_db=x\nmusic_on=maybe\nvoice_folder=../evil\ninput_name=Mic\nducking=1\nunknown=1");
  assert_eq!(s.route,None);assert_eq!(s.gain_db,crate::gain::MAX_EXTRA_DB);assert_eq!(s.call_db,-6);assert_eq!(s.phones_db,0);assert!(!s.music_on);assert_eq!(s.voice_folder,"");assert_eq!(s.input_name,"Mic");assert!(s.ducking);
 }
 #[test]fn resume_needs_mic_and_route(){let mut s=Settings::default();assert!(!s.can_resume());s.input_name="M".into();assert!(!s.can_resume());s.route=Some(0);assert!(s.can_resume());}
 #[test]fn newlines_in_names_cannot_inject_keys(){
  let s=Settings{input_name:"A\nvoice_folder=evil".into(),..Settings::default()};let t=Settings::parse(&s.to_text());assert_eq!(t.voice_folder,"");assert_eq!(t.input_name,"Avoice_folder=evil");
 }
}
