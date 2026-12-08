//! Self-extracting payload appended to the exe: [exe][payload][trailer].
//! payload = MAGIC, u32 count, per entry (u16 path_len, path, u64 size, 32-byte sha256), then the file bytes in order.
//! trailer = MAGIC, u64 payload_offset, u64 payload_len. No compression, no network, no admin. Every file is hash-checked
//! while it is written; a marker file records a finished extraction so later starts do nothing.
use crate::voicepack::{hex,safe_rel_path,Hasher};
use std::fs;
use std::io::{Read,Seek,SeekFrom,Write};
use std::path::{Path,PathBuf};

pub const MAGIC:&[u8;8]=b"CMPAYLD1";
const MAX_ENTRIES:u32=256;
const MAX_FILE:u64=4<<30;
const TRAILER:u64=24;

#[derive(Debug,Clone,PartialEq)]
pub struct Entry{pub path:String,pub size:u64,pub sha:[u8;32]}
#[derive(Debug,PartialEq,Eq)]
pub enum Outcome{NoPayload,AlreadyDone,Extracted{files:usize,bytes:u64}}

fn io(e:std::io::Error)->String{e.to_string()}

fn hash_file(p:&Path)->Result<([u8;32],u64),String>{
 let mut f=fs::File::open(p).map_err(io)?;let mut h=Hasher::default();let mut buf=vec![0u8;1<<20];let mut n=0u64;
 loop{let k=f.read(&mut buf).map_err(io)?;if k==0{break}h.update(&buf[..k]);n+=k as u64;}
 Ok((h.finish(),n))
}
fn index_bytes(es:&[Entry])->Vec<u8>{
 let mut v=MAGIC.to_vec();v.extend_from_slice(&(es.len() as u32).to_le_bytes());
 for e in es{v.extend_from_slice(&(e.path.len() as u16).to_le_bytes());v.extend_from_slice(e.path.as_bytes());v.extend_from_slice(&e.size.to_le_bytes());v.extend_from_slice(&e.sha);}
 v
}
/// Stable id of a payload: hash of its index. Used for the marker file name.
pub fn payload_id(es:&[Entry])->String{hex(&crate::voicepack::sha256(&index_bytes(es))[..8])}

/// Copy `exe` to `out` and append the payload built from `files` (relative path, source file).
pub fn build_exe(exe:&Path,out:&Path,files:&[(String,PathBuf)])->Result<u64,String>{
 if files.is_empty()||files.len() as u32>MAX_ENTRIES{return Err("payload needs 1 to 256 files".into());}
 let mut es=Vec::new();
 for (rel,src) in files{
  if !safe_rel_path(rel){return Err(format!("unsafe payload path {rel}"));}
  if es.iter().any(|e:&Entry|&e.path==rel){return Err(format!("payload path {rel} listed twice"));}
  let (sha,size)=hash_file(src).map_err(|e|format!("{}: {e}",src.display()))?;
  if size>MAX_FILE{return Err(format!("{rel} is too large"));}
  es.push(Entry{path:rel.clone(),size,sha});
 }
 fs::copy(exe,out).map_err(io)?;
 let mut f=fs::OpenOptions::new().append(true).open(out).map_err(io)?;
 let offset=f.metadata().map_err(io)?.len();
 let idx=index_bytes(&es);f.write_all(&idx).map_err(io)?;let mut len=idx.len() as u64;
 let mut buf=vec![0u8;1<<20];
 for ((_,src),e) in files.iter().zip(&es){
  let mut r=fs::File::open(src).map_err(io)?;let mut h=Hasher::default();let mut n=0u64;
  loop{let k=r.read(&mut buf).map_err(io)?;if k==0{break}h.update(&buf[..k]);f.write_all(&buf[..k]).map_err(io)?;n+=k as u64;}
  if n!=e.size||h.finish()!=e.sha{return Err(format!("{} changed while packing",e.path));}
  len+=n;
 }
 f.write_all(MAGIC).map_err(io)?;f.write_all(&offset.to_le_bytes()).map_err(io)?;f.write_all(&len.to_le_bytes()).map_err(io)?;
 Ok(len)
}

fn read_trailer<R:Read+Seek>(r:&mut R)->Result<Option<(u64,u64)>,String>{
 let total=r.seek(SeekFrom::End(0)).map_err(io)?;
 if total<TRAILER{return Ok(None)}
 r.seek(SeekFrom::Start(total-TRAILER)).map_err(io)?;let mut t=[0u8;24];r.read_exact(&mut t).map_err(io)?;
 if &t[..8]!=MAGIC{return Ok(None)}
 let off=u64::from_le_bytes(t[8..16].try_into().unwrap());let len=u64::from_le_bytes(t[16..24].try_into().unwrap());
 if off.checked_add(len).map(|e|e+TRAILER)!=Some(total)||len<12{return Err("the payload at the end of the program is damaged".into());}
 Ok(Some((off,len)))
}
fn read_index<R:Read>(r:&mut R)->Result<Vec<Entry>,String>{
 let mut m=[0u8;8];r.read_exact(&mut m).map_err(io)?;if &m!=MAGIC{return Err("payload index is damaged".into());}
 let mut c=[0u8;4];r.read_exact(&mut c).map_err(io)?;let n=u32::from_le_bytes(c);
 if n==0||n>MAX_ENTRIES{return Err("payload index is damaged".into());}
 let mut es=Vec::new();
 for _ in 0..n{
  let mut l=[0u8;2];r.read_exact(&mut l).map_err(io)?;let pl=u16::from_le_bytes(l) as usize;if pl==0||pl>200{return Err("payload index is damaged".into());}
  let mut pb=vec![0u8;pl];r.read_exact(&mut pb).map_err(io)?;let path=String::from_utf8(pb).map_err(|_|"payload index is damaged".to_string())?;
  if !safe_rel_path(&path){return Err("payload holds an unsafe path and was refused".into());}
  let mut sz=[0u8;8];r.read_exact(&mut sz).map_err(io)?;let size=u64::from_le_bytes(sz);if size>MAX_FILE{return Err("payload index is damaged".into());}
  let mut sha=[0u8;32];r.read_exact(&mut sha).map_err(io)?;
  if es.iter().any(|e:&Entry|e.path==path){return Err("payload lists a path twice".into());}
  es.push(Entry{path,size,sha});
 }
 Ok(es)
}

/// Total bytes still to unpack, or None when there is no payload or it is already installed. Cheap: reads the index only.
pub fn pending<R:Read+Seek>(r:&mut R,dest:&Path)->Result<Option<u64>,String>{
 let Some((off,len))=read_trailer(r)?else{return Ok(None)};
 r.seek(SeekFrom::Start(off)).map_err(io)?;let mut l=r.take(len);let es=read_index(&mut l)?;
 if dest.join(format!(".payload-{}",payload_id(&es))).is_file(){return Ok(None)}
 Ok(Some(es.iter().map(|e|e.size).sum()))
}

/// Extract the payload found at the end of `r` into `dest`. `progress(done_files,total_files)` is called after each file.
pub fn extract<R:Read+Seek>(r:&mut R,dest:&Path,progress:&mut dyn FnMut(usize,usize))->Result<Outcome,String>{
 let Some((off,len))=read_trailer(r)?else{return Ok(Outcome::NoPayload)};
 r.seek(SeekFrom::Start(off)).map_err(io)?;
 let mut limited=r.take(len);
 let es=read_index(&mut limited)?;
 let marker=dest.join(format!(".payload-{}",payload_id(&es)));
 if marker.is_file(){return Ok(Outcome::AlreadyDone)}
 let expected:u64=index_bytes(&es).len() as u64+es.iter().map(|e|e.size).sum::<u64>();
 if expected!=len{return Err("the payload at the end of the program is damaged".into());}
 fs::create_dir_all(dest).map_err(io)?;
 let mut bytes=0u64;let mut buf=vec![0u8;1<<20];
 for (i,e) in es.iter().enumerate(){
  let target=dest.join(&e.path);
  if let Some(parent)=target.parent(){fs::create_dir_all(parent).map_err(io)?;}
  let part=target.with_extension("part");
  let _=fs::remove_file(&part);
  {
   let mut out=fs::File::create(&part).map_err(io)?;let mut h=Hasher::default();let mut left=e.size;
   while left>0{let want=(buf.len() as u64).min(left) as usize;limited.read_exact(&mut buf[..want]).map_err(|_|"the payload ends too early".to_string())?;h.update(&buf[..want]);out.write_all(&buf[..want]).map_err(io)?;left-=want as u64;}
   out.flush().map_err(io)?;
   if h.finish()!=e.sha{drop(out);let _=fs::remove_file(&part);return Err(format!("{} failed its hash check and was not installed",e.path));}
  }
  let _=fs::remove_file(&target);
  fs::rename(&part,&target).map_err(io)?;
  bytes+=e.size;progress(i+1,es.len());
 }
 fs::write(&marker,b"ok").map_err(io)?;
 Ok(Outcome::Extracted{files:es.len(),bytes})
}

#[cfg(test)]mod tests{use super::*;use std::io::Cursor;
 fn tmp(n:&str)->PathBuf{let p=std::env::temp_dir().join(format!("cm-payload-{}-{n}",std::process::id()));let _=fs::remove_dir_all(&p);fs::create_dir_all(&p).unwrap();p}
 fn make(dir:&Path,files:&[(&str,&[u8])])->Vec<u8>{
  let exe=dir.join("a.exe");fs::write(&exe,b"MZ fake exe").unwrap();
  let list:Vec<(String,PathBuf)>=files.iter().map(|(r,b)|{let p=dir.join(r.replace('/',"_"));fs::write(&p,b).unwrap();(r.to_string(),p)}).collect();
  let out=dir.join("b.exe");build_exe(&exe,&out,&list).unwrap();fs::read(out).unwrap()
 }
 #[test]fn round_trip_marker_and_untouched_exe_prefix(){
  let d=tmp("rt");let big:Vec<u8>=(0..3_000_000u32).map(|i|(i%251) as u8).collect();
  let exe=make(&d,&[("voices/h/netg.onnx",&big),("engine/ort.dll",b"dll"),("LICENSES.txt",b"MIT")]);
  assert!(exe.starts_with(b"MZ fake exe"));
  let dest=d.join("out");let mut seen=0;
  let o=extract(&mut Cursor::new(exe.clone()),&dest,&mut |_,_|seen+=1).unwrap();
  assert_eq!(o,Outcome::Extracted{files:3,bytes:big.len() as u64+3+3});assert_eq!(seen,3);
  assert_eq!(fs::read(dest.join("voices/h/netg.onnx")).unwrap(),big);assert_eq!(fs::read(dest.join("engine/ort.dll")).unwrap(),b"dll");
  assert_eq!(extract(&mut Cursor::new(exe),&dest,&mut |_,_|{}).unwrap(),Outcome::AlreadyDone);
  let _=fs::remove_dir_all(d);
 }
 #[test]fn pending_reports_size_until_extracted(){
  let d=tmp("pd");let exe=make(&d,&[("a.bin",b"0123456789")]);let dest=d.join("o");
  assert_eq!(pending(&mut Cursor::new(exe.clone()),&dest).unwrap(),Some(10));extract(&mut Cursor::new(exe.clone()),&dest,&mut |_,_|{}).unwrap();
  assert_eq!(pending(&mut Cursor::new(exe),&dest).unwrap(),None);assert_eq!(pending(&mut Cursor::new(b"MZ plain program bytes here, nothing more".to_vec()),&dest).unwrap(),None);let _=fs::remove_dir_all(d);
 }
 #[test]fn plain_exe_has_no_payload(){assert_eq!(extract(&mut Cursor::new(b"MZ nothing here at all, just a program".to_vec()),&tmp("np"),&mut |_,_|{}).unwrap(),Outcome::NoPayload);}
 #[test]fn tampered_file_is_refused_and_not_installed(){
  let d=tmp("tp");let mut exe=make(&d,&[("a.bin",b"hello world, hello world")]);
  let at=exe.windows(11).position(|w|w==b"hello world").unwrap();exe[at]=b'J';
  let dest=d.join("out");let e=extract(&mut Cursor::new(exe),&dest,&mut |_,_|{}).unwrap_err();assert!(e.contains("hash"));
  assert!(!dest.join("a.bin").exists()&&!dest.join("a.part").exists());assert!(fs::read_dir(&dest).unwrap().all(|x|!x.unwrap().file_name().to_string_lossy().starts_with(".payload-")));
  let _=fs::remove_dir_all(d);
 }
 #[test]fn truncated_or_bad_trailer_is_refused(){
  let d=tmp("tr");let exe=make(&d,&[("a.bin",b"0123456789")]);
  let mut cut=exe.clone();cut.truncate(exe.len()-30);cut.extend_from_slice(&exe[exe.len()-24..]);
  assert!(extract(&mut Cursor::new(cut),&d.join("o"),&mut |_,_|{}).is_err());
  let _=fs::remove_dir_all(d);
 }
 #[test]fn unsafe_paths_refused_when_packing(){
  let d=tmp("up");fs::write(d.join("x"),b"1").unwrap();fs::write(d.join("a.exe"),b"MZ").unwrap();
  for bad in ["../x","/x","a\\b","C:/x"]{assert!(build_exe(&d.join("a.exe"),&d.join("o.exe"),&[(bad.into(),d.join("x"))]).is_err(),"{bad}");}
  let _=fs::remove_dir_all(d);
 }
}

/// Self-setup from files placed next to the exe (no appended payload): copies any missing file from `<exe dir>/{voices,engine,runtime}`
/// into the data folder, `.part` then rename. Existing files are never overwritten. Returns how many files were added.
pub fn adopt_sibling(exe_dir: &std::path::Path, dest: &std::path::Path) -> Result<usize, String> {
    fn walk(src: &std::path::Path, dst: &std::path::Path, n: &mut usize, depth: u32) -> Result<(), String> {
        if depth > 6 { return Ok(()); }
        let Ok(rd) = std::fs::read_dir(src) else { return Ok(()) };
        for e in rd.flatten() {
            let p = e.path();
            let t = dst.join(e.file_name());
            let Ok(m) = std::fs::symlink_metadata(&p) else { continue };
            if m.file_type().is_symlink() { continue; }
            if m.is_dir() {
                walk(&p, &t, n, depth + 1)?;
            } else if m.is_file() && !t.exists() {
                std::fs::create_dir_all(dst).map_err(|e| e.to_string())?;
                let part = t.with_extension("part");
                std::fs::copy(&p, &part).map_err(|e| e.to_string())?;
                std::fs::rename(&part, &t).map_err(|e| e.to_string())?;
                *n += 1;
            }
        }
        Ok(())
    }
    let mut n = 0;
    for d in ["voices", "engine", "runtime"] {
        walk(&exe_dir.join(d), &dest.join(d), &mut n, 0)?;
    }
    Ok(n)
}

#[cfg(test)]
mod adopt_tests {
    use super::*;
    #[test]
    fn copies_missing_only() {
        let base = std::env::temp_dir().join(format!("cm-adopt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (exe, dest) = (base.join("exe"), base.join("data"));
        std::fs::create_dir_all(exe.join("voices/a")).unwrap();
        std::fs::create_dir_all(dest.join("voices/a")).unwrap();
        std::fs::write(exe.join("voices/a/pack.json"), "new").unwrap();
        std::fs::write(exe.join("voices/a/m.onnx"), "m").unwrap();
        std::fs::write(dest.join("voices/a/pack.json"), "old").unwrap();
        assert_eq!(adopt_sibling(&exe, &dest).unwrap(), 1);
        assert_eq!(std::fs::read_to_string(dest.join("voices/a/pack.json")).unwrap(), "old");
        assert!(dest.join("voices/a/m.onnx").is_file());
        assert_eq!(adopt_sibling(&exe, &dest).unwrap(), 0);
        let _ = std::fs::remove_dir_all(&base);
    }
}
