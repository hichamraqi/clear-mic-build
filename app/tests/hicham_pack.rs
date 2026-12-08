// Checks every shipped voice pack under voice/models against the real loader rules (hash, consent, licences, licence_confirmed).
use std::path::PathBuf;
#[test]
fn shipped_packs_verify() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../voice/models");
    let mut n = 0;
    for e in std::fs::read_dir(&root).unwrap() {
        let dir = e.unwrap().path();
        if !dir.is_dir() { continue; }
        let mut rd = |p: &str| std::fs::read(dir.join(p)).ok();
        let m: clear_mic::voicepack::Manifest = {
            let raw = rd("pack.json").expect("pack.json");
            clear_mic::voicepack::parse_manifest(std::str::from_utf8(&raw).unwrap()).unwrap()
        };
        let first = rd(&m.files[0].path).unwrap_or_default();
        if first.starts_with(b"version https://git-lfs") { eprintln!("LFS pointer only in {:?}, skipping", dir); continue; }
        clear_mic::voicepack::verify_pack(&mut rd).unwrap_or_else(|e| panic!("{:?}: {e}", dir));
        n += 1;
    }
    eprintln!("verified {n} packs");
}
