//! Voice pack loading rules (v35, see voice/VOICE-PACK.md). Pure logic, no network, no audio on disk.
//! No new dependencies: a small SHA-256 and a small JSON reader live here and are covered by tests.
//! Nothing here touches the voice path. With no pack selected `Selection::Off` is the only state.
use std::collections::BTreeMap;

pub const FORMAT:i64=0;
pub const MAX_MANIFEST:u64=65536;

// ---- SHA-256 (FIPS 180-4) ----
const K:[u32;64]=[0x428a2f98,0x71374491,0xb5c0fbcf,0xe9b5dba5,0x3956c25b,0x59f111f1,0x923f82a4,0xab1c5ed5,0xd807aa98,0x12835b01,0x243185be,0x550c7dc3,0x72be5d74,0x80deb1fe,0x9bdc06a7,0xc19bf174,0xe49b69c1,0xefbe4786,0x0fc19dc6,0x240ca1cc,0x2de92c6f,0x4a7484aa,0x5cb0a9dc,0x76f988da,0x983e5152,0xa831c66d,0xb00327c8,0xbf597fc7,0xc6e00bf3,0xd5a79147,0x06ca6351,0x14292967,0x27b70a85,0x2e1b2138,0x4d2c6dfc,0x53380d13,0x650a7354,0x766a0abb,0x81c2c92e,0x92722c85,0xa2bfe8a1,0xa81a664b,0xc24b8b70,0xc76c51a3,0xd192e819,0xd6990624,0xf40e3585,0x106aa070,0x19a4c116,0x1e376c08,0x2748774c,0x34b0bcb5,0x391c0cb3,0x4ed8aa4a,0x5b9cca4f,0x682e6ff3,0x748f82ee,0x78a5636f,0x84c87814,0x8cc70208,0x90befffa,0xa4506ceb,0xbef9a3f7,0xc67178f2];
/// Incremental SHA-256 for files too large to hold in memory.
pub struct Hasher{h:[u32;8],buf:[u8;64],n:usize,len:u64}
impl Default for Hasher{fn default()->Self{Self{h:[0x6a09e667,0xbb67ae85,0x3c6ef372,0xa54ff53a,0x510e527f,0x9b05688c,0x1f83d9ab,0x5be0cd19],buf:[0;64],n:0,len:0}}}
impl Hasher{
 fn block(h:&mut [u32;8],c:&[u8]){
  let mut w=[0u32;64];
  for i in 0..16{w[i]=u32::from_be_bytes([c[4*i],c[4*i+1],c[4*i+2],c[4*i+3]]);}
  for i in 16..64{let s0=w[i-15].rotate_right(7)^w[i-15].rotate_right(18)^(w[i-15]>>3);let s1=w[i-2].rotate_right(17)^w[i-2].rotate_right(19)^(w[i-2]>>10);w[i]=w[i-16].wrapping_add(s0).wrapping_add(w[i-7]).wrapping_add(s1);}
  let mut v=*h;
  for i in 0..64{
   let s1=v[4].rotate_right(6)^v[4].rotate_right(11)^v[4].rotate_right(25);let ch=(v[4]&v[5])^(!v[4]&v[6]);
   let t1=v[7].wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
   let s0=v[0].rotate_right(2)^v[0].rotate_right(13)^v[0].rotate_right(22);let mj=(v[0]&v[1])^(v[0]&v[2])^(v[1]&v[2]);
   let t2=s0.wrapping_add(mj);
   v=[t1.wrapping_add(t2),v[0],v[1],v[2],v[3].wrapping_add(t1),v[4],v[5],v[6]];
  }
  for i in 0..8{h[i]=h[i].wrapping_add(v[i]);}
 }
 pub fn update(&mut self,mut d:&[u8]){
  self.len+=d.len() as u64;
  if self.n>0{let take=(64-self.n).min(d.len());self.buf[self.n..self.n+take].copy_from_slice(&d[..take]);self.n+=take;d=&d[take..];if self.n==64{let b=self.buf;Self::block(&mut self.h,&b);self.n=0;}}
  while d.len()>=64{Self::block(&mut self.h,&d[..64]);d=&d[64..];}
  if !d.is_empty(){self.buf[..d.len()].copy_from_slice(d);self.n=d.len();}
 }
 pub fn finish(mut self)->[u8;32]{
  let bits=self.len*8;let mut pad=vec![0x80u8];while (self.n+pad.len())%64!=56{pad.push(0);}pad.extend_from_slice(&bits.to_be_bytes());
  let len=self.len;self.update(&pad);self.len=len;
  let mut out=[0u8;32];for i in 0..8{out[4*i..4*i+4].copy_from_slice(&self.h[i].to_be_bytes());}out
 }
}
pub fn sha256(data:&[u8])->[u8;32]{let mut h=Hasher::default();h.update(data);h.finish()}
pub fn hex(b:&[u8])->String{b.iter().map(|x|format!("{x:02x}")).collect()}

// ---- minimal JSON reader: objects, arrays, strings, integers, true/false/null ----
#[derive(Debug,Clone,PartialEq)]
pub enum Json{Null,Bool(bool),Int(i64),Str(String),Arr(Vec<Json>),Obj(BTreeMap<String,Json>)}
struct P<'a>{s:&'a [u8],i:usize,depth:u32}
impl<'a> P<'a>{
 fn ws(&mut self){while self.i<self.s.len()&&matches!(self.s[self.i],b' '|b'\t'|b'\n'|b'\r'){self.i+=1;}}
 fn eat(&mut self,c:u8)->Result<(),String>{self.ws();if self.s.get(self.i)==Some(&c){self.i+=1;Ok(())}else{Err(format!("expected '{}' at byte {}",c as char,self.i))}}
 fn value(&mut self)->Result<Json,String>{
  self.ws();self.depth+=1;if self.depth>16{return Err("nesting too deep".into());}
  let r=match self.s.get(self.i).copied(){
   Some(b'{')=>{self.i+=1;let mut m=BTreeMap::new();self.ws();if self.s.get(self.i)==Some(&b'}'){self.i+=1;}else{loop{self.ws();let k=self.string()?;self.eat(b':')?;let v=self.value()?;if m.insert(k.clone(),v).is_some(){return Err(format!("duplicate key {k}"));}self.ws();match self.s.get(self.i){Some(b',')=>self.i+=1,Some(b'}')=>{self.i+=1;break}_=>return Err("expected ',' or '}'".into())}}}Ok(Json::Obj(m))}
   Some(b'[')=>{self.i+=1;let mut a=Vec::new();self.ws();if self.s.get(self.i)==Some(&b']'){self.i+=1;}else{loop{a.push(self.value()?);self.ws();match self.s.get(self.i){Some(b',')=>self.i+=1,Some(b']')=>{self.i+=1;break}_=>return Err("expected ',' or ']'".into())}}}Ok(Json::Arr(a))}
   Some(b'"')=>Ok(Json::Str(self.string()?)),
   Some(b't') if self.s[self.i..].starts_with(b"true")=>{self.i+=4;Ok(Json::Bool(true))}
   Some(b'f') if self.s[self.i..].starts_with(b"false")=>{self.i+=5;Ok(Json::Bool(false))}
   Some(b'n') if self.s[self.i..].starts_with(b"null")=>{self.i+=4;Ok(Json::Null)}
   Some(c) if c==b'-'||c.is_ascii_digit()=>{let st=self.i;self.i+=1;while self.i<self.s.len()&&self.s[self.i].is_ascii_digit(){self.i+=1;}if matches!(self.s.get(self.i),Some(b'.')|Some(b'e')|Some(b'E')){return Err("only integers are allowed".into());}std::str::from_utf8(&self.s[st..self.i]).unwrap().parse::<i64>().map(Json::Int).map_err(|_|"bad integer".into())}
   _=>Err(format!("unexpected input at byte {}",self.i)),
  };
  self.depth-=1;r
 }
 fn string(&mut self)->Result<String,String>{
  if self.s.get(self.i)!=Some(&b'"'){return Err(format!("expected string at byte {}",self.i));}
  self.i+=1;let mut out=Vec::new();
  loop{match self.s.get(self.i).copied(){
   None=>return Err("unterminated string".into()),
   Some(b'"')=>{self.i+=1;break}
   Some(b'\\')=>{self.i+=1;match self.s.get(self.i).copied(){Some(b'"')=>out.push(b'"'),Some(b'\\')=>out.push(b'\\'),Some(b'/')=>out.push(b'/'),Some(b'n')=>out.push(b'\n'),Some(b't')=>out.push(b'\t'),_=>return Err("unsupported escape".into())}self.i+=1}
   Some(c) if c<0x20=>return Err("control character in string".into()),
   Some(c)=>{out.push(c);self.i+=1}
  }}
  String::from_utf8(out).map_err(|_|"invalid UTF-8".into())
 }
}
pub fn parse_json(text:&str)->Result<Json,String>{let mut p=P{s:text.as_bytes(),i:0,depth:0};let v=p.value()?;p.ws();if p.i!=p.s.len(){return Err("extra data after manifest".into());}Ok(v)}

// ---- manifest ----
/// Quality / speed profile of a pack. The user chooses it in the app; nothing switches automatically.
#[derive(Debug,Clone,Copy,PartialEq,Eq,Default)]
pub enum Quality{#[default]Full,Fast}
impl Quality{
 pub fn id(self)->&'static str{match self{Quality::Full=>"full",Quality::Fast=>"fast"}}
 /// Text the screen reader speaks for the choice.
 pub fn label(self)->&'static str{match self{Quality::Full=>"Quality, original full precision, slower",Quality::Fast=>"Speed, faster int8, slightly lower quality"}}
 pub fn parse(s:&str)->Option<Quality>{match s{"full"=>Some(Quality::Full),"fast"=>Some(Quality::Fast),_=>None}}
}
/// Packs of one voice that differ only in profile share a `group` (the voice name). Returns the folder for the chosen profile.
/// No silent fallback: a missing profile is an error the UI announces.
pub fn resolve_profile<'a>(packs:&'a [(String,Manifest)],group:&str,q:Quality)->Result<&'a str,String>{
 if group.is_empty(){return Err("this voice has no profile choice".into());}
 packs.iter().find(|(_,m)|m.group==group&&m.profile==q).map(|(f,_)|f.as_str()).ok_or_else(||format!("this voice has no \"{}\" profile installed",q.label()))
}
pub fn available_profiles(packs:&[(String,Manifest)],group:&str)->Vec<Quality>{
 let mut v:Vec<Quality>=[Quality::Full,Quality::Fast].into_iter().filter(|q|!group.is_empty()&&packs.iter().any(|(_,m)|m.group==group&&m.profile==*q)).collect();v.dedup();v
}
#[derive(Debug,Clone,PartialEq)]
pub struct PackFile{pub path:String,pub sha256:String}
#[derive(Debug,Clone,PartialEq)]
pub struct Manifest{pub name:String,pub model_id:String,pub sample_rate:u32,pub chunk_ms:u32,pub files:Vec<PackFile>,pub languages_tested:Vec<String>,pub licence_confirmed:bool,pub profile:Quality,pub group:String}

/// A path inside the pack folder: relative, forward slashes, no `..`, no drive, no empty parts.
pub fn safe_rel_path(p:&str)->bool{
 !p.is_empty()&&p.len()<=200&&!p.starts_with('/')&&!p.contains('\\')&&!p.contains(':')&&!p.contains('\0')
  &&p.split('/').all(|c|!c.is_empty()&&c!="."&&c!="..")
}
fn get<'a>(o:&'a BTreeMap<String,Json>,k:&str)->Result<&'a Json,String>{o.get(k).ok_or_else(||format!("pack.json is missing \"{k}\""))}
fn text(o:&BTreeMap<String,Json>,k:&str)->Result<String,String>{match get(o,k)?{Json::Str(s) if !s.trim().is_empty()&&s.chars().count()<=80&&!s.chars().any(|c|c.is_control())=>Ok(s.clone()),_=>Err(format!("\"{k}\" must be plain text of 1 to 80 characters"))}}
fn int(o:&BTreeMap<String,Json>,k:&str,lo:i64,hi:i64)->Result<u32,String>{match get(o,k)?{Json::Int(n) if (lo..=hi).contains(n)=>Ok(*n as u32),_=>Err(format!("\"{k}\" must be a whole number from {lo} to {hi}"))}}
pub fn parse_manifest(src:&str)->Result<Manifest,String>{
 let o=match parse_json(src)?{Json::Obj(o)=>o,_=>return Err("pack.json must be an object".into())};
 match get(&o,"format")?{Json::Int(n) if *n==FORMAT=>{},_=>return Err(format!("unsupported pack format, this build reads format {FORMAT} only"))}
 let name=text(&o,"name")?;let model_id=text(&o,"model_id")?;
 let sample_rate=int(&o,"sample_rate",8000,96000)?;let chunk_ms=int(&o,"chunk_ms",10,2000)?;
 let mut files=Vec::new();
 match get(&o,"files")?{Json::Arr(a) if !a.is_empty()&&a.len()<=64=>for f in a{
  let fo=match f{Json::Obj(m)=>m,_=>return Err("each file entry must be an object".into())};
  let path=match fo.get("path"){Some(Json::Str(s)) if safe_rel_path(s)=>s.clone(),_=>return Err("a file path is missing or not a safe relative path".into())};
  let sha=match fo.get("sha256"){Some(Json::Str(s)) if s.len()==64&&s.bytes().all(|c|c.is_ascii_digit()||(b'a'..=b'f').contains(&c))=>s.clone(),_=>return Err(format!("file {path}: sha256 must be 64 lowercase hex characters"))};
  if files.iter().any(|x:&PackFile|x.path==path){return Err(format!("file {path} is listed twice"));}
  files.push(PackFile{path,sha256:sha});
 },_=>return Err("\"files\" must be a list of 1 to 64 entries".into())}
 let mut languages_tested=Vec::new();
 if let Some(j)=o.get("languages_tested"){match j{Json::Arr(a)=>for l in a{match l{Json::Str(s) if s.chars().count()<=40=>languages_tested.push(s.clone()),_=>return Err("\"languages_tested\" must be a list of short text".into())}},_=>return Err("\"languages_tested\" must be a list".into())}}
 let licence_confirmed=match get(&o,"licence_confirmed")?{Json::Bool(b)=>*b,_=>return Err("\"licence_confirmed\" must be true or false".into())};
 let profile=match o.get("profile"){None=>Quality::Full,Some(Json::Str(x))=>Quality::parse(x).ok_or("\"profile\" must be \"full\" or \"fast\"")?,_=>return Err("\"profile\" must be \"full\" or \"fast\"".into())};
 let group=match o.get("group"){None=>String::new(),Some(_)=>text(&o,"group")?};
 Ok(Manifest{name,model_id,sample_rate,chunk_ms,files,languages_tested,licence_confirmed,profile,group})
}

/// Everything the rules in VOICE-PACK.md say about a folder, given a way to read its files.
/// `read(path)` returns the file bytes or None when it is absent. Errors are plain sentences for the status line.
pub fn verify_pack(read:&mut dyn FnMut(&str)->Option<Vec<u8>>)->Result<Manifest,String>{
 let raw=read("pack.json").ok_or("pack.json is missing")?;
 if raw.len() as u64>MAX_MANIFEST{return Err("pack.json is too large".into());}
 let m=parse_manifest(std::str::from_utf8(&raw).map_err(|_|"pack.json is not UTF-8 text")?)?;
 for req in ["CONSENT.txt","LICENSES.txt"]{match read(req){Some(b) if !b.iter().all(|c|c.is_ascii_whitespace())=>{},_=>return Err(format!("{req} is missing or empty, so the pack is refused"))}}
 if !m.licence_confirmed{return Err("the licence of this voice and of its base model is not confirmed, so the pack is refused".into());}
 if let Some(l)=read("LICENSES.txt"){if String::from_utf8_lossy(&l).to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ").contains("to be confirmed"){return Err("LICENSES.txt still says a licence is to be confirmed, so the pack is refused".into());}}
 for f in &m.files{
  let b=read(&f.path).ok_or_else(||format!("file {} is listed but missing",f.path))?;
  if hex(&sha256(&b))!=f.sha256{return Err(format!("file {} does not match its hash, so the pack is refused",f.path));}
 }
 Ok(m)
}

// ---- selection: off means off, no change while a session runs ----
#[derive(Debug,Clone,PartialEq,Default)]
pub enum Selection{#[default]Off,Pack(Manifest)}
impl Selection{
 pub fn is_off(&self)->bool{matches!(self,Selection::Off)}
 /// The user picks a verified pack. Refused while a session runs.
 pub fn choose(&mut self,running:bool,m:Manifest)->Result<(),&'static str>{if running{return Err("Stop the session before changing the voice");}*self=Selection::Pack(m);Ok(())}
 pub fn clear(&mut self,running:bool)->Result<(),&'static str>{if running{return Err("Stop the session before changing the voice");}*self=Selection::Off;Ok(())}
}

// ---- converter contract and real-time guard ----
pub trait Converter{
 /// Samples per chunk at the pack sample rate.
 fn chunk_samples(&self)->usize;
 /// Rate of both input and output samples. 0 means "same as the pack's sample_rate" (old converters).
 fn sample_rate(&self)->u32{0}
 /// Audio the converter holds back before the first output, in ms (window plus chunk). 0 when unknown. For status text only.
 fn latency_hint_ms(&self)->u32{0}
 fn convert(&mut self,input:&[f32],out:&mut Vec<f32>)->Result<(),String>;
}
/// Rule 7: when conversion falls behind real time the session stops. The raw microphone is never used instead.
#[derive(Debug,Default)]
pub struct Deadline{late_in_a_row:u32,pub late_total:u64}
pub const MAX_LATE_IN_A_ROW:u32=3;
impl Deadline{
 /// `took_ms` is the time to convert one chunk of `chunk_ms`. Ok means keep going, Err carries the stop message.
 pub fn record(&mut self,took_ms:f64,chunk_ms:u32)->Result<(),&'static str>{
  if took_ms>chunk_ms as f64{self.late_in_a_row+=1;self.late_total+=1;}else{self.late_in_a_row=0;}
  if self.late_in_a_row>=MAX_LATE_IN_A_ROW{Err("Voice conversion cannot keep up with real time, session stopped")}else{Ok(())}
 }
 /// Reset the consecutive-late streak after an absorbing policy keeps the session going; the cumulative `late_total` keeps counting.
 pub fn reset_streak(&mut self){self.late_in_a_row=0;}
}

/// Builds a converter from a pack that already passed `verify_pack`. The engine crate implements this for its model ids.
/// `read(path)` reads a file inside the verified pack folder.
pub trait ConverterFactory{
 /// Model ids this factory can build, for example "rvc-v2-40k".
 fn supports(&self,model_id:&str)->bool;
 fn build(&self,m:&Manifest,read:&mut dyn FnMut(&str)->Option<Vec<u8>>)->Result<Box<dyn Converter+Send>,String>;
}

/// Process-wide converter factory. The default release binary registers nothing, so every non-Off pack stays refused.
/// The separate `app-voice` binary registers the ONNX engine once at start. Registration cannot be replaced.
static FACTORY:std::sync::OnceLock<Box<dyn ConverterFactory+Send+Sync>>=std::sync::OnceLock::new();
pub fn register_factory(f:Box<dyn ConverterFactory+Send+Sync>)->Result<(),&'static str>{FACTORY.set(f).map_err(|_|"a converter factory is already registered")}
pub fn factory()->Option<&'static (dyn ConverterFactory+Send+Sync)>{FACTORY.get().map(|b|&**b)}
// ---- picker list: what the NVDA user hears for each choice ----
#[derive(Debug,Clone,PartialEq)]
pub struct Choice{pub folder:String,pub label:String,pub usable:bool}
/// First entry is always "Off". Then one entry per pack folder, sorted by folder name. A refused pack stays in the list
/// with the reason in its label so the user hears why it cannot be chosen. `read(folder,path)` reads a file in a pack folder.
pub fn build_choices(folders:&[String],read:&mut dyn FnMut(&str,&str)->Option<Vec<u8>>)->Vec<Choice>{
 let mut out=vec![Choice{folder:String::new(),label:"Off, your normal voice".into(),usable:true}];
 let mut fs:Vec<&String>=folders.iter().filter(|f|safe_rel_path(f)&&!f.contains('/')).collect();
 fs.sort();
 for f in fs{
  match verify_pack(&mut |p|read(f,p)){
   Ok(m)=>out.push(Choice{folder:f.clone(),label:format!("{}{}, tested languages: {}",m.name,if m.group.is_empty(){String::new()}else{format!(", {}",m.profile.label())},if m.languages_tested.is_empty(){"not stated".to_string()}else{m.languages_tested.join(", ")}),usable:true}),
   Err(e)=>out.push(Choice{folder:f.clone(),label:format!("{f}, cannot be used: {e}"),usable:false}),
  }
 }
 out
}

#[cfg(test)]mod tests{use super::*;
 fn good()->String{let h=hex(&sha256(b"weights"));format!(r#"{{"format":0,"name":"Test voice","model_id":"x","sample_rate":16000,"chunk_ms":160,"files":[{{"path":"model/a.onnx","sha256":"{h}"}}],"languages_tested":["en"],"licence_confirmed":true}}"#)}
 fn dir(extra:&[(&str,&[u8])])->impl FnMut(&str)->Option<Vec<u8>>{let mut v:Vec<(String,Vec<u8>)>=vec![("pack.json".into(),good().into_bytes()),("model/a.onnx".into(),b"weights".to_vec()),("CONSENT.txt".into(),b"owner agreed".to_vec()),("LICENSES.txt".into(),b"MIT".to_vec())];for (k,b) in extra{v.retain(|x|x.0!=*k);v.push((k.to_string(),b.to_vec()));}move|p:&str|v.iter().find(|x|x.0==p).map(|x|x.1.clone())}
 #[test]fn sha256_known_vectors(){assert_eq!(hex(&sha256(b"")),"e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");assert_eq!(hex(&sha256(b"abc")),"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");let long=vec![b'a';1_000_000];assert_eq!(hex(&sha256(&long)),"cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0");assert_eq!(hex(&sha256(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq")),"248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1");}
 #[test]fn unconfirmed_licence_refused(){
  let s=good().replace("\"licence_confirmed\":true","\"licence_confirmed\":false");let mut d=dir(&[("pack.json",s.as_bytes())]);assert!(verify_pack(&mut d).unwrap_err().contains("not confirmed"));
  let mut d=dir(&[("LICENSES.txt",b"MIT. Base model licence: To Be Confirmed")]);assert!(verify_pack(&mut d).unwrap_err().contains("to be confirmed"));
 let mut d=dir(&[("LICENSES.txt",b"MIT. Base model licence: to be\r\n   confirmed")]);assert!(verify_pack(&mut d).unwrap_err().contains("to be confirmed"));
  let mut d=dir(&[("LICENSES.txt",b"Base licence: TO\n\tBE\n CONFIRMED later")]);assert!(verify_pack(&mut d).is_err());
  let s=good().replace(",\"licence_confirmed\":true","");assert!(parse_manifest(&s).unwrap_err().contains("licence_confirmed"));
 }
 #[test]fn profiles_resolve_without_silent_fallback(){
  let mk=|g:&str,q:&str|{let t=good().replace("\"licence_confirmed\":true",&format!("\"licence_confirmed\":true,\"group\":\"{g}\",\"profile\":\"{q}\""));parse_manifest(&t).unwrap()};
  let packs=vec![("v-full".to_string(),mk("V","full")),("v-fast".to_string(),mk("V","fast")),("w-full".to_string(),mk("W","full"))];
  assert_eq!(resolve_profile(&packs,"V",Quality::Fast).unwrap(),"v-fast");assert_eq!(resolve_profile(&packs,"V",Quality::Full).unwrap(),"v-full");
  assert!(resolve_profile(&packs,"W",Quality::Fast).unwrap_err().contains("Speed"));assert!(resolve_profile(&packs,"",Quality::Full).is_err());
  assert_eq!(available_profiles(&packs,"V"),vec![Quality::Full,Quality::Fast]);assert_eq!(available_profiles(&packs,"W"),vec![Quality::Full]);
  let bad=good().replace("\"licence_confirmed\":true","\"licence_confirmed\":true,\"profile\":\"turbo\"");assert!(parse_manifest(&bad).unwrap_err().contains("profile"));
  assert_eq!(parse_manifest(&good()).unwrap().profile,Quality::Full);
 }
 #[test]fn no_factory_until_registered_and_only_once(){
  struct F;impl ConverterFactory for F{fn supports(&self,_:&str)->bool{true}fn build(&self,_:&Manifest,_:&mut dyn FnMut(&str)->Option<Vec<u8>>)->Result<Box<dyn Converter+Send>,String>{Err("x".into())}}
  assert!(factory().is_none());register_factory(Box::new(F)).unwrap();assert!(factory().unwrap().supports("any"));assert!(register_factory(Box::new(F)).is_err());
 }
 #[test]fn incremental_hash_matches_one_shot_for_any_split(){
  let data:Vec<u8>=(0..1000u32).map(|i|(i*7+3) as u8).collect();let want=sha256(&data);
  for step in [1usize,3,63,64,65,200,999,1000]{let mut h=Hasher::default();for c in data.chunks(step){h.update(c);}assert_eq!(h.finish(),want,"{step}");}
 }
 #[test]fn good_pack_verifies(){let m=verify_pack(&mut dir(&[])).unwrap();assert_eq!(m.name,"Test voice");assert_eq!(m.chunk_ms,160);}
 #[test]fn wrong_hash_refused(){let e=verify_pack(&mut dir(&[("model/a.onnx",b"tampered")])).unwrap_err();assert!(e.contains("hash"));}
 #[test]fn missing_consent_or_licence_refused(){assert!(verify_pack(&mut dir(&[("CONSENT.txt",b"  \n")])).is_err());let mut d=dir(&[]);let mut f=|p:&str|if p=="LICENSES.txt"{None}else{d(p)};assert!(verify_pack(&mut f).unwrap_err().contains("LICENSES"));}
 #[test]fn missing_listed_file_refused(){let mut d=dir(&[]);let mut f=|p:&str|if p=="model/a.onnx"{None}else{d(p)};assert!(verify_pack(&mut f).unwrap_err().contains("missing"));}
 #[test]fn other_format_refused(){let s=good().replace("\"format\":0","\"format\":1");assert!(parse_manifest(&s).unwrap_err().contains("format"));}
 #[test]fn unsafe_paths_refused(){for p in ["../x","/x","a\\b","C:/x","a//b","./a","","a/../b"]{assert!(!safe_rel_path(p),"{p}");}assert!(safe_rel_path("model/a.onnx"));let s=good().replace("model/a.onnx","../evil");assert!(parse_manifest(&s).is_err());}
 #[test]fn duplicates_and_junk_refused(){assert!(parse_json(r#"{"a":1,"a":2}"#).is_err());assert!(parse_json("{} x").is_err());assert!(parse_json("[1.5]").is_err());assert!(parse_json(&"[".repeat(40)).is_err());assert!(parse_manifest("[]").is_err());}
 #[test]fn bad_fields_refused(){let s=good().replace("\"sample_rate\":16000","\"sample_rate\":5");assert!(parse_manifest(&s).is_err());let s=good().replace("Test voice","");assert!(parse_manifest(&s).is_err());let s=good().replacen("64","6",0).replace(&hex(&sha256(b"weights")),"ABC");assert!(parse_manifest(&s).is_err());}
 #[test]fn default_is_off_and_locked_while_running(){let mut s=Selection::default();assert!(s.is_off());let m=verify_pack(&mut dir(&[])).unwrap();assert!(s.choose(true,m.clone()).is_err());assert!(s.is_off());s.choose(false,m).unwrap();assert!(!s.is_off());assert!(s.clear(true).is_err());assert!(!s.is_off());s.clear(false).unwrap();assert!(s.is_off());}
 #[test]fn deadline_stops_after_three_late_chunks_in_a_row(){let mut d=Deadline::default();assert!(d.record(200.,160).is_ok());assert!(d.record(100.,160).is_ok());assert!(d.record(200.,160).is_ok());assert!(d.record(200.,160).is_ok());assert!(d.record(200.,160).is_err());assert_eq!(d.late_total,4);}
 #[test]fn choices_start_with_off_and_explain_refusals(){
  let ok=dir(&[]);let mut ok=ok;let mut bad=dir(&[("model/a.onnx",b"x")]);
  let folders=vec!["zeta".to_string(),"alpha".to_string(),"../evil".to_string()];
  let mut rd=|f:&str,p:&str|if f=="alpha"{ok(p)}else{bad(p)};
  let c=build_choices(&folders,&mut rd);
  assert_eq!(c.len(),3);assert!(c[0].folder.is_empty()&&c[0].usable&&c[0].label.starts_with("Off"));
  assert_eq!(c[1].folder,"alpha");assert!(c[1].usable&&c[1].label.contains("en"));
  assert_eq!(c[2].folder,"zeta");assert!(!c[2].usable&&c[2].label.contains("cannot be used"));
 }
}
