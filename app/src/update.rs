//! In-app updater, pure logic (docs/UPDATER-SPEC.md). No network and no Windows calls here: the HTTP
//! transport lives in bin/win/updater.rs. Everything that decides trust is in this file so Linux CI tests it.
//! Order, always: manifest bytes -> signature check -> (download) -> sha256 and size check -> swap.
//! An update with a missing or invalid signature is refused. The hash alone is never trusted.
use ed25519_dalek::{Signature, VerifyingKey};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// 32-byte ed25519 public key, hex, from packaging/update-public-key.hex. Verify only; the app holds no secret.
pub const PUBLIC_KEY_HEX: &str = include_str!("../../packaging/update-public-key.hex");
pub const CHANNEL_BASE: &str = "https://github.com/hichamraqi/clear-mic-build/releases/download/updates/";
pub const MAX_MANIFEST_BYTES: usize = 16 * 1024;
pub const MAX_EXE_BYTES: u64 = 400 * 1024 * 1024;
pub const MIN_EXE_BYTES: u64 = 1024 * 1024;
/// "<github-run-id>-<commit-sha>", set by CI through CLEAR_MIC_BUILD_STAMP. Local builds say "dev".
pub const STAMP: &str = match option_env!("CLEAR_MIC_BUILD_STAMP") { Some(s) => s, None => "dev" };

/// Hash a download while it streams to disk, so the file is never read back just to check it.
pub struct StreamHash { h: Sha256, pub n: u64 }
impl StreamHash {
    pub fn new() -> Self { StreamHash { h: Sha256::new(), n: 0 } }
    pub fn update(&mut self, b: &[u8]) { self.h.update(b); self.n += b.len() as u64; }
    pub fn finish(self) -> (String, u64) { (hex_encode(&self.h.finalize()), self.n) }
}
impl Default for StreamHash { fn default() -> Self { Self::new() } }

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Variant { Light, Full }
impl Variant {
    /// The package name decides: the voice crate is Full, the plain crate is Light.
    pub fn from_package(name: &str) -> Variant { if name == "clear-mic-voice" { Variant::Full } else { Variant::Light } }
    pub fn app_id(self) -> &'static str { match self { Variant::Full => "clear-mic-voice", Variant::Light => "clear-mic" } }
    pub fn exe_name(self) -> &'static str { match self { Variant::Full => "clear-mic-voice.exe", Variant::Light => "clear-mic.exe" } }
    pub fn manifest_name(self) -> &'static str { match self { Variant::Full => "update-full.json", Variant::Light => "update-light.json" } }
    pub fn new_name(self) -> &'static str { match self { Variant::Full => "clear-mic-voice.new.exe", Variant::Light => "clear-mic.new.exe" } }
    pub fn backup_name(self) -> &'static str { match self { Variant::Full => "clear-mic-voice.backup.exe", Variant::Light => "clear-mic.backup.exe" } }
    pub fn manifest_url(self) -> String { format!("{CHANNEL_BASE}{}", self.manifest_name()) }
    pub fn signature_url(self) -> String { format!("{CHANNEL_BASE}{}.sig", self.manifest_name()) }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Manifest { pub app: String, pub build: String, pub sha256: String, pub size: u64, pub url: String }

#[derive(Debug, PartialEq, Eq)]
pub enum UpdateError {
    SignatureMissing, SignatureInvalid, BadPublicKey, BadManifest(&'static str),
    WrongApp, BadUrl, BadSize, HashMismatch, SizeMismatch, Io(String), Denied(String),
}
impl std::fmt::Display for UpdateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UpdateError::SignatureMissing => write!(f, "the update has no signature"),
            UpdateError::SignatureInvalid => write!(f, "the update signature is not valid"),
            UpdateError::BadPublicKey => write!(f, "the built-in update key is damaged"),
            UpdateError::BadManifest(why) => write!(f, "the update description is not valid ({why})"),
            UpdateError::WrongApp => write!(f, "the update is for a different edition"),
            UpdateError::BadUrl => write!(f, "the update address is not allowed"),
            UpdateError::BadSize => write!(f, "the update size is not allowed"),
            UpdateError::HashMismatch => write!(f, "the downloaded file does not match its checksum"),
            UpdateError::SizeMismatch => write!(f, "the downloaded file has the wrong size"),
            UpdateError::Io(e) => write!(f, "file error: {e}"),
            UpdateError::Denied(e) => write!(f, "access denied: {e}"),
        }
    }
}

fn hex_decode(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) || !s.is_ascii() { return None }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}
pub fn hex_encode(b: &[u8]) -> String { b.iter().map(|x| format!("{x:02x}")).collect() }
pub fn sha256_hex(data: &[u8]) -> String { hex_encode(&Sha256::digest(data)) }

/// Check `signature_hex` (64 bytes, hex, surrounding whitespace allowed) over the exact manifest bytes.
pub fn verify_signature(manifest: &[u8], signature_hex: Option<&[u8]>, public_key_hex: &str) -> Result<(), UpdateError> {
    let sig_text = signature_hex.ok_or(UpdateError::SignatureMissing)?;
    let sig_text = std::str::from_utf8(sig_text).map_err(|_| UpdateError::SignatureInvalid)?.trim();
    if sig_text.is_empty() { return Err(UpdateError::SignatureMissing) }
    let sig_bytes: [u8; 64] = hex_decode(sig_text).and_then(|v| v.try_into().ok()).ok_or(UpdateError::SignatureInvalid)?;
    let key_bytes: [u8; 32] = hex_decode(public_key_hex.trim()).and_then(|v| v.try_into().ok()).ok_or(UpdateError::BadPublicKey)?;
    let key = VerifyingKey::from_bytes(&key_bytes).map_err(|_| UpdateError::BadPublicKey)?;
    key.verify_strict(manifest, &Signature::from_bytes(&sig_bytes)).map_err(|_| UpdateError::SignatureInvalid)
}

fn field<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let pat = format!("\"{key}\"");
    let at = text.find(&pat)? + pat.len();
    let rest = text[at..].trim_start().strip_prefix(':')?.trim_start();
    if let Some(r) = rest.strip_prefix('"') { let end = r.find('"')?; let v = &r[..end]; if v.contains('\\') { return None } Some(v) }
    else { let end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len()); if end == 0 { None } else { Some(&rest[..end]) } }
}

/// Parse a manifest. Call only AFTER the signature verified.
pub fn parse_manifest(bytes: &[u8], variant: Variant) -> Result<Manifest, UpdateError> {
    if bytes.len() > MAX_MANIFEST_BYTES { return Err(UpdateError::BadManifest("too large")) }
    let text = std::str::from_utf8(bytes).map_err(|_| UpdateError::BadManifest("not text"))?;
    let get = |k: &'static str| field(text, k).ok_or(UpdateError::BadManifest(k));
    let m = Manifest {
        app: get("app")?.to_string(), build: get("build")?.to_string(), sha256: get("sha256")?.to_string(),
        size: get("size")?.parse().map_err(|_| UpdateError::BadManifest("size"))?, url: get("url")?.to_string(),
    };
    if m.app != variant.app_id() { return Err(UpdateError::WrongApp) }
    if m.build.is_empty() || m.build.len() > 80 || !m.build.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.') { return Err(UpdateError::BadManifest("build")) }
    if m.sha256.len() != 64 || !m.sha256.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')) { return Err(UpdateError::BadManifest("sha256")) }
    if m.size < MIN_EXE_BYTES || m.size > MAX_EXE_BYTES { return Err(UpdateError::BadSize) }
    // Only the exe of this edition on the update channel. No other host, no other file.
    if m.url != format!("{CHANNEL_BASE}{}", variant.exe_name()) { return Err(UpdateError::BadUrl) }
    Ok(m)
}

/// Run ids rise with time. Compare the numeric part before the first '-'. A stamp without one ("dev") counts as 0.
pub fn run_id(build: &str) -> u64 { build.split('-').next().and_then(|p| p.parse().ok()).unwrap_or(0) }
pub fn is_newer(offered: &str, running: &str) -> bool { run_id(offered) > run_id(running) }

pub fn check_download(data: &[u8], m: &Manifest) -> Result<(), UpdateError> {
    if data.len() as u64 != m.size { return Err(UpdateError::SizeMismatch) }
    if sha256_hex(data) != m.sha256 { return Err(UpdateError::HashMismatch) }
    Ok(())
}

/// Streaming hash of a file on disk, for the download and again before the swap.
pub fn file_sha256(path: &Path) -> Result<(String, u64), UpdateError> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).map_err(io_err)?;
    let (mut h, mut n, mut buf) = (Sha256::new(), 0u64, vec![0u8; 1 << 16]);
    loop { let k = f.read(&mut buf).map_err(io_err)?; if k == 0 { break } h.update(&buf[..k]); n += k as u64; }
    Ok((hex_encode(&h.finalize()), n))
}
fn io_err(e: std::io::Error) -> UpdateError {
    if e.kind() == std::io::ErrorKind::PermissionDenied { UpdateError::Denied(e.to_string()) } else { UpdateError::Io(e.to_string()) }
}

/// The only names the updater may create, rename or delete, always next to the running exe.
pub fn is_whitelisted(name: &str, variant: Variant) -> bool { name == variant.exe_name() || name == variant.new_name() || name == variant.backup_name() }
fn guarded(dir: &Path, name: &str, variant: Variant) -> Result<PathBuf, UpdateError> {
    if !is_whitelisted(name, variant) { return Err(UpdateError::Io("file name not allowed".into())) }
    Ok(dir.join(name))
}

/// Swap in a verified `.new` exe that already sits next to the running exe.
/// rename exe -> backup, rename new -> exe. If the second rename fails the first is undone.
/// An older backup is removed only now, after the new file was verified by the caller.
pub fn install(dir: &Path, variant: Variant) -> Result<(), UpdateError> {
    let (exe, new, backup) = (guarded(dir, variant.exe_name(), variant)?, guarded(dir, variant.new_name(), variant)?, guarded(dir, variant.backup_name(), variant)?);
    if !new.is_file() { return Err(UpdateError::Io("the new file is missing".into())) }
    if backup.exists() { std::fs::remove_file(&backup).map_err(io_err)?; }
    std::fs::rename(&exe, &backup).map_err(io_err)?;
    if let Err(e) = std::fs::rename(&new, &exe) { let _ = std::fs::rename(&backup, &exe); return Err(io_err(e)) }
    Ok(())
}

/// Put the previous version back. The running exe cannot be overwritten, only renamed, so the two files trade
/// places through the `.new` name: exe -> new, backup -> exe, new -> backup. Still exactly one backup afterwards.
pub fn restore(dir: &Path, variant: Variant) -> Result<(), UpdateError> {
    let (exe, new, backup) = (guarded(dir, variant.exe_name(), variant)?, guarded(dir, variant.new_name(), variant)?, guarded(dir, variant.backup_name(), variant)?);
    if !backup.is_file() { return Err(UpdateError::Io("there is no previous version".into())) }
    if new.exists() { return Err(UpdateError::Io("an unfinished update file is in the way".into())) }
    std::fs::rename(&exe, &new).map_err(io_err)?;
    if let Err(e) = std::fs::rename(&backup, &exe) { let _ = std::fs::rename(&new, &exe); return Err(io_err(e)) }
    if let Err(e) = std::fs::rename(&new, &backup) { return Err(io_err(e)) }
    Ok(())
}

/// Startup check: a leftover `.new` file means an update was interrupted. Delete it. Returns true when one was found.
pub fn clean_interrupted(dir: &Path, variant: Variant) -> bool {
    let new = dir.join(variant.new_name());
    new.is_file() && std::fs::remove_file(&new).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    // RFC 8032 section 7.1 test vectors (public data).
    const PK1: &str = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";
    const SIG1: &str = "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b";
    const PK2: &str = "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c";
    const SIG2: &str = "92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00";
    #[test] fn good_signatures_verify() {
        assert_eq!(verify_signature(b"", Some(SIG1.as_bytes()), PK1), Ok(()));
        assert_eq!(verify_signature(&[0x72], Some(format!("{SIG2}\n").as_bytes()), PK2), Ok(()));
    }
    #[test] fn missing_empty_wrong_or_tampered_is_refused() {
        assert_eq!(verify_signature(b"", None, PK1), Err(UpdateError::SignatureMissing));
        assert_eq!(verify_signature(b"", Some(b"  \n"), PK1), Err(UpdateError::SignatureMissing));
        assert_eq!(verify_signature(b"x", Some(SIG1.as_bytes()), PK1), Err(UpdateError::SignatureInvalid));
        assert_eq!(verify_signature(b"", Some(SIG1.as_bytes()), PK2), Err(UpdateError::SignatureInvalid));
        let mut bad = SIG1.to_string(); bad.replace_range(0..1, "f");
        assert_eq!(verify_signature(b"", Some(bad.as_bytes()), PK1), Err(UpdateError::SignatureInvalid));
        assert_eq!(verify_signature(b"", Some(b"zz"), PK1), Err(UpdateError::SignatureInvalid));
        assert_eq!(verify_signature(b"", Some(&SIG1.as_bytes()[..100]), PK1), Err(UpdateError::SignatureInvalid));
        assert_eq!(verify_signature(b"", Some(SIG1.as_bytes()), "00"), Err(UpdateError::BadPublicKey));
    }
    #[test] fn embedded_key_is_a_valid_point() {
        let k = hex_decode(PUBLIC_KEY_HEX.trim()).unwrap(); assert_eq!(k.len(), 32);
        assert!(VerifyingKey::from_bytes(&k.try_into().unwrap()).is_ok());
    }
    fn manifest(app: &str, build: &str, url_name: &str) -> String {
        format!("{{\n  \"app\": \"{app}\",\n  \"build\": \"{build}\",\n  \"sha256\": \"{}\",\n  \"size\": 27048960,\n  \"url\": \"{CHANNEL_BASE}{url_name}\"\n}}\n", "ab".repeat(32))
    }
    #[test] fn manifest_parses_and_is_checked() {
        let ok = parse_manifest(manifest("clear-mic-voice", "48033691583-fdbfeaf", "clear-mic-voice.exe").as_bytes(), Variant::Full).unwrap();
        assert_eq!(ok.size, 27048960); assert_eq!(ok.build, "48033691583-fdbfeaf");
        assert_eq!(parse_manifest(manifest("clear-mic", "1-a", "clear-mic.exe").as_bytes(), Variant::Full), Err(UpdateError::WrongApp));
        assert_eq!(parse_manifest(manifest("clear-mic-voice", "1-a", "other.exe").as_bytes(), Variant::Full), Err(UpdateError::BadUrl));
        assert!(parse_manifest(manifest("clear-mic", "1-a", "clear-mic.exe").as_bytes(), Variant::Light).is_ok());
        let bad_hash = manifest("clear-mic", "1-a", "clear-mic.exe").replace("abab", "ABAB");
        assert!(parse_manifest(bad_hash.as_bytes(), Variant::Light).is_err());
        let off_site = manifest("clear-mic", "1-a", "clear-mic.exe").replace("github.com", "example.com");
        assert_eq!(parse_manifest(off_site.as_bytes(), Variant::Light), Err(UpdateError::BadUrl));
        let tiny = manifest("clear-mic", "1-a", "clear-mic.exe").replace("27048960", "10");
        assert_eq!(parse_manifest(tiny.as_bytes(), Variant::Light), Err(UpdateError::BadSize));
        assert!(parse_manifest(b"{}", Variant::Light).is_err());
    }
    #[test] fn newer_compares_run_ids() {
        assert!(is_newer("48033691583-fdbfeaf", "48033691000-aaaaaaa"));
        assert!(!is_newer("48033691583-fdbfeaf", "48033691583-other"));
        assert!(!is_newer("9-a", "10-a"));
        assert!(is_newer("5-a", "dev")); assert!(!is_newer("dev", "5-a"));
    }
    #[test] fn variants_use_their_own_files() {
        assert_eq!(Variant::from_package("clear-mic-voice"), Variant::Full); assert_eq!(Variant::from_package("clear-mic"), Variant::Light);
        assert!(Variant::Full.manifest_url().ends_with("/update-full.json")); assert!(Variant::Light.signature_url().ends_with("/update-light.json.sig"));
        assert!(is_whitelisted("clear-mic.exe", Variant::Light)); assert!(!is_whitelisted("clear-mic-voice.exe", Variant::Light));
        for n in ["settings.json", "voices", "..\\x.exe", "clear-mic.exe.bak"] { assert!(!is_whitelisted(n, Variant::Light)); }
    }
    #[test] fn download_check_needs_size_and_hash() {
        let data = vec![7u8; 2_000_000];
        let mut m = Manifest { app: "clear-mic".into(), build: "1-a".into(), sha256: sha256_hex(&data), size: data.len() as u64, url: String::new() };
        assert_eq!(check_download(&data, &m), Ok(()));
        m.size += 1; assert_eq!(check_download(&data, &m), Err(UpdateError::SizeMismatch));
        m.size -= 1; m.sha256 = "0".repeat(64); assert_eq!(check_download(&data, &m), Err(UpdateError::HashMismatch));
    }
    fn tmp(tag: &str) -> PathBuf { let p = std::env::temp_dir().join(format!("cm-upd-{tag}-{}", std::process::id())); let _ = std::fs::remove_dir_all(&p); std::fs::create_dir_all(&p).unwrap(); p }
    fn w(d: &Path, n: &str, s: &str) { std::fs::write(d.join(n), s).unwrap() }
    fn r(d: &Path, n: &str) -> Option<String> { std::fs::read_to_string(d.join(n)).ok() }
    #[test] fn install_keeps_one_backup_and_restore_trades_places() {
        let v = Variant::Light; let d = tmp("swap");
        w(&d, "clear-mic.exe", "v1"); w(&d, "clear-mic.new.exe", "v2"); w(&d, "settings.json", "keep");
        install(&d, v).unwrap();
        assert_eq!((r(&d, "clear-mic.exe").unwrap(), r(&d, "clear-mic.backup.exe").unwrap(), r(&d, "clear-mic.new.exe")), ("v2".into(), "v1".into(), None));
        w(&d, "clear-mic.new.exe", "v3"); install(&d, v).unwrap();
        assert_eq!((r(&d, "clear-mic.exe").unwrap(), r(&d, "clear-mic.backup.exe").unwrap()), ("v3".into(), "v2".into()));
        restore(&d, v).unwrap();
        assert_eq!((r(&d, "clear-mic.exe").unwrap(), r(&d, "clear-mic.backup.exe").unwrap(), r(&d, "clear-mic.new.exe")), ("v2".into(), "v3".into(), None));
        assert_eq!(r(&d, "settings.json").unwrap(), "keep");
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn failed_install_and_restore_leave_the_exe_in_place() {
        let v = Variant::Light; let d = tmp("fail");
        w(&d, "clear-mic.exe", "v1");
        assert!(install(&d, v).is_err()); assert_eq!(r(&d, "clear-mic.exe").unwrap(), "v1");
        assert!(restore(&d, v).is_err()); assert_eq!(r(&d, "clear-mic.exe").unwrap(), "v1");
        w(&d, "clear-mic.new.exe", "x"); assert!(clean_interrupted(&d, v)); assert!(!clean_interrupted(&d, v));
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn file_hash_matches_memory_hash() {
        let d = tmp("hash"); w(&d, "f", "hello"); let (h, n) = file_sha256(&d.join("f")).unwrap();
        assert_eq!((h, n), (sha256_hex(b"hello"), 5)); let _ = std::fs::remove_dir_all(&d);
    }
}
