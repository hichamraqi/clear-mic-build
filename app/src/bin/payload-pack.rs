//! Build step, not shipped: `payload-pack <built.exe> <out.exe> <list.txt>`.
//! list.txt has one line per file: `relative/path/in/payload|source/file/on/disk`. Appends the payload to a copy of the exe.
fn main(){
    let a:Vec<String>=std::env::args().collect();
    if a.len()!=4{eprintln!("usage: payload-pack <built.exe> <out.exe> <list.txt>");std::process::exit(2);}
    let list=match std::fs::read_to_string(&a[3]){Ok(t)=>t,Err(e)=>{eprintln!("cannot read list: {e}");std::process::exit(1)}};
    let mut files=Vec::new();
    for l in list.lines().map(str::trim).filter(|l|!l.is_empty()&&!l.starts_with('#')){
        match l.split_once('|'){Some((r,s))=>files.push((r.trim().to_string(),std::path::PathBuf::from(s.trim()))),None=>{eprintln!("bad line: {l}");std::process::exit(1)}}
    }
    match clear_mic::payload::build_exe(std::path::Path::new(&a[1]),std::path::Path::new(&a[2]),&files){
        Ok(n)=>println!("payload {} files, {} bytes appended",files.len(),n),
        Err(e)=>{eprintln!("failed: {e}");std::process::exit(1)}
    }
}
