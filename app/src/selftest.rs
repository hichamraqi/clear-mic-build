//! `clear-mic --selftest`: checks that need no audio device, printed as one JSON object.
//! Exit code 0 only when every check passes. Windows-only checks (tray, single instance,
//! registry, elevation) are not part of this build; see README.md.
use crate::{policy, session_log, Processor, FRAME};

#[derive(Debug, Clone, PartialEq)]
pub struct Check {
    pub name: &'static str,
    pub ok: bool,
    pub detail: String,
}

/// CRC-32 of the bundled model. A fingerprint for comparing builds, not a cryptographic hash.
pub fn model_fingerprint() -> u32 {
    session_log::crc32(include_bytes!("../model.tar.gz"))
}

fn check_model() -> Check {
    let started = std::time::Instant::now();
    match Processor::new() {
        Ok(_) => Check {
            name: "model_loads",
            ok: true,
            detail: format!("loaded in {} ms, fingerprint {:08x}", started.elapsed().as_millis(), model_fingerprint()),
        },
        Err(error) => Check { name: "model_loads", ok: false, detail: format!("model did not load: {error}") },
    }
}

fn check_frame() -> Check {
    let mut processor = match Processor::new() {
        Ok(p) => p,
        Err(error) => return Check { name: "frame_processes", ok: false, detail: format!("model did not load: {error}") },
    };
    let mut input = [0f32; FRAME];
    let mut output = [0f32; FRAME];
    for (i, x) in input.iter_mut().enumerate() {
        *x = 0.2 * (i as f32 * 0.05).sin();
    }
    let mut worst_ms = 0f64;
    let mut peak = 0f32;
    for _ in 0..3 {
        let started = std::time::Instant::now();
        if let Err(error) = processor.process(&input, &mut output, true) {
            return Check { name: "frame_processes", ok: false, detail: format!("frame failed: {error}") };
        }
        worst_ms = worst_ms.max(started.elapsed().as_secs_f64() * 1000.0);
        peak = output.iter().fold(peak, |m, x| m.max(x.abs()));
    }
    let ok = output.iter().all(|x| x.is_finite()) && peak <= policy::PEAK_CEILING + 1e-6;
    Check {
        name: "frame_processes",
        ok,
        detail: format!("3 frames of {FRAME} samples, worst {worst_ms:.1} ms, peak {peak:.3}; the budget per frame is {} ms", policy::FRAME_BUDGET_MS),
    }
}

/// The hum the owner reported, run through the session's own model call: 50 Hz with its first harmonics over a
/// little noise. Reports the band level before and after in dB and whether the output differs from the input,
/// so "the model is running" is a measurement. A pass-through measures 0 dB and fails.
pub struct HumTest {
    pub before_db: f64,
    pub after_db: f64,
    pub cut_db: f64,
    pub changed: bool,
}

impl HumTest {
    /// One line for the status box, the log and the bundle.
    pub fn line(&self) -> String {
        format!(
            "Self-test: 50 Hz hum {:.0} dBFS before, {:.0} dBFS after, cut {:.1} dB, output {} the input.",
            self.before_db,
            self.after_db,
            self.cut_db,
            if self.changed { "differs from" } else { "is identical to" }
        )
    }
    /// True when the model demonstrably worked: it changed the audio and took the hum down.
    pub fn passed(&self) -> bool { self.changed && self.cut_db < -3.0 }
}

/// Energy at one frequency, by the Goertzel recurrence.
fn band_db(window: &[f32], freq: f64) -> f64 {
    if window.is_empty() { return -120. }
    let n = window.len() as f64;
    let k = 2. * std::f64::consts::PI * freq / 48000.;
    let coeff = 2. * k.cos();
    let (mut s0, mut s1, mut s2) = (0f64, 0f64, 0f64);
    for v in window { s0 = *v as f64 + coeff * s1 - s2; s2 = s1; s1 = s0; }
    let power = s1 * s1 + s2 * s2 - coeff * s1 * s2;
    (10. * (power / n).max(1e-24).log10()).max(-120.)
}

fn hum_sample(i: usize) -> f32 {
    let t = i as f32 / 48000.;
    let tau = 2. * std::f32::consts::PI;
    let hum = 0.05 * (tau * 50. * t).sin() + 0.03 * (tau * 100. * t).sin()
        + 0.02 * (tau * 150. * t).sin() + 0.012 * (tau * 200. * t).sin();
    let mut x = (i as u32).wrapping_mul(1664525).wrapping_add(1013904223);
    x ^= x >> 13;
    hum + ((x >> 8) as f32 / 16777216. - 0.5) * 0.006
}

/// Runs the hum through `run`, which must be the model call the session makes.
pub fn hum_selftest<F>(mut run: F, seconds: f32) -> Result<HumTest, String>
where
    F: FnMut(&[f32; FRAME], &mut [f32; FRAME]) -> Result<(), String>,
{
    let total = ((seconds.max(1.2) * 48000.) as usize / FRAME).max(1);
    let measured = (48000 / FRAME).max(1);
    let mut input = vec![0f32; total * FRAME];
    let mut output = vec![0f32; total * FRAME];
    for (i, v) in input.iter_mut().enumerate() { *v = hum_sample(i); }
    let mut out = [0f32; FRAME];
    for f in 0..total {
        let mut block = [0f32; FRAME];
        block.copy_from_slice(&input[f * FRAME..(f + 1) * FRAME]);
        run(&block, &mut out)?;
        output[f * FRAME..(f + 1) * FRAME].copy_from_slice(&out);
    }
    let before = &input[(total - measured) * FRAME..];
    let after = &output[(total - measured) * FRAME..];
    let (before_db, after_db) = (band_db(before, 50.), band_db(after, 50.));
    let changed = before.iter().zip(after.iter()).any(|(a, b)| (a - b).abs() > 1e-6);
    Ok(HumTest { before_db, after_db, cut_db: after_db - before_db, changed })
}

fn check_hum() -> Check {
    let mut processor = match Processor::new() {
        Ok(p) => p,
        Err(error) => return Check { name: "hum_is_cut", ok: false, detail: format!("model did not load: {error}") },
    };
    match hum_selftest(|i, o| processor.process(i, o, false).map_err(|e| e.to_string()), 1.6) {
        Ok(t) => Check { name: "hum_is_cut", ok: t.passed(), detail: t.line() },
        Err(error) => Check { name: "hum_is_cut", ok: false, detail: format!("self-test could not run: {error}") },
    }
}

fn check_constants() -> Check {
    let expected = [
        ("CAPTURE_RING", policy::CAPTURE_RING, 32),
        ("TARGET_CAPTURE_FRAMES", policy::TARGET_CAPTURE_FRAMES, 7),
        ("SAFE_RESET_THRESHOLD", policy::SAFE_RESET_THRESHOLD, 17),
        ("KEEP_NEWEST", policy::KEEP_NEWEST, 7),
        ("RENDER_BLOCKS", policy::RENDER_BLOCKS, 12),
    ];
    let mismatched: Vec<String> = expected
        .iter()
        .filter(|(_, value, want)| value != want)
        .map(|(name, value, want)| format!("{name} is {value}, expected {want}"))
        .collect();
    let storm_ok = policy::STORM_RESETS_BEFORE_STOP == 3 && policy::RENDER_SKIP_LIMIT == 100;
    let ok = mismatched.is_empty() && storm_ok;
    let detail = if ok {
        format!(
            "capture ring {}, reset above {}, keep {}, render ring {}, storm stop at {} resets, render skip limit {}",
            policy::CAPTURE_RING,
            policy::SAFE_RESET_THRESHOLD,
            policy::KEEP_NEWEST,
            policy::RENDER_BLOCKS,
            policy::STORM_RESETS_BEFORE_STOP,
            policy::RENDER_SKIP_LIMIT
        )
    } else {
        format!("unexpected values: {}", mismatched.join("; "))
    };
    Check { name: "constants_in_use", ok, detail }
}

fn check_stop_codes() -> Check {
    let all = policy::StopReason::ALL;
    let ok = all.iter().all(|r| policy::StopReason::from_code(r.code()) == Some(*r));
    let codes: Vec<String> = all.iter().map(|r| r.code().to_string()).collect();
    Check { name: "stop_codes_round_trip", ok, detail: format!("codes {}", codes.join(", ")) }
}

fn check_log_schema() -> Check {
    let ok = session_log::SCHEMA_VERSION == 2 && !session_log::KINDS.is_empty();
    Check {
        name: "log_schema",
        ok,
        detail: format!("schema {}, {} record types", session_log::SCHEMA_VERSION, session_log::KINDS.len()),
    }
}

fn check_log_round_trip() -> Check {
    let begin = session_log::Record::new("session_begin", 1, 0, 1)
        .u("utc_ms", 1)
        .s("build", "selftest")
        .s("commit", "none")
        .s("exe_sha256", "none")
        .s("model_sha256", "none")
        .s("flags", "")
        .s("config", "")
        .s("system", "")
        .finish();
    let end = session_log::Record::new("session_end", 2, 1_000_000, 1)
        .u("frames", 0)
        .u("duration_ms", 0)
        .s("outcome", "selftest")
        .u("skipped_records", 0)
        .finish();
    let text = format!("{begin}{end}");
    match session_log::read_session(&text) {
        Ok(file) if file.records.len() == 2 && !file.torn_tail => {
            Check { name: "log_round_trip", ok: true, detail: "two records written, read back and checked".into() }
        }
        Ok(_) => Check { name: "log_round_trip", ok: false, detail: "records read back did not match".into() },
        Err(error) => Check { name: "log_round_trip", ok: false, detail: format!("records were rejected: {error}") },
    }
}

fn check_temp_folder_writable() -> Check {
    let path = std::env::temp_dir().join(format!("clear-mic-selftest-{}.tmp", std::process::id()));
    let result = std::fs::write(&path, b"selftest").and_then(|_| std::fs::read(&path));
    let _ = std::fs::remove_file(&path);
    match result {
        Ok(bytes) if bytes == b"selftest" => Check { name: "temp_folder_writable", ok: true, detail: "write, read and remove worked".into() },
        Ok(_) => Check { name: "temp_folder_writable", ok: false, detail: "file read back differently".into() },
        Err(error) => Check { name: "temp_folder_writable", ok: false, detail: format!("could not write: {error}") },
    }
}

/// Runs every portable check, in a fixed order.
pub fn run_checks() -> Vec<Check> {
    vec![
        check_model(),
        check_frame(),
        check_hum(),
        check_constants(),
        check_stop_codes(),
        check_log_schema(),
        check_log_round_trip(),
        check_temp_folder_writable(),
    ]
}

fn json_string(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// One JSON object: overall result and each check.
pub fn to_json(checks: &[Check]) -> String {
    let all_ok = checks.iter().all(|c| c.ok);
    let items: Vec<String> = checks
        .iter()
        .map(|c| format!("{{\"name\":{},\"ok\":{},\"detail\":{}}}", json_string(c.name), c.ok, json_string(&c.detail)))
        .collect();
    format!("{{\"ok\":{},\"checks\":[{}]}}", all_ok, items.join(","))
}

pub fn exit_code(checks: &[Check]) -> i32 {
    if checks.iter().all(|c| c.ok) {
        0
    } else {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_is_one_object_and_escapes_text() {
        let checks = vec![Check { name: "a", ok: false, detail: "say \"no\"\\\n".into() }];
        let json = to_json(&checks);
        assert_eq!(json, "{\"ok\":false,\"checks\":[{\"name\":\"a\",\"ok\":false,\"detail\":\"say \\\"no\\\"\\\\\\u000a\"}]}");
        assert_eq!(exit_code(&checks), 1);
    }

    #[test]
    fn all_passing_gives_exit_zero() {
        let checks = vec![Check { name: "a", ok: true, detail: String::new() }];
        assert_eq!(exit_code(&checks), 0);
        assert!(to_json(&checks).starts_with("{\"ok\":true"));
    }

    /// The numbers themselves, printed so a build can be compared with the last one.
    #[test]
    fn the_hum_self_test_reports_numbers() {
        let mut processor = Processor::new().expect("DFN3 is built in");
        let t = hum_selftest(|i, o| processor.process(i, o, false).map_err(|e| e.to_string()), 1.6).expect("runs");
        println!("{}", t.line());
        assert!(t.passed(), "{}", t.line());
    }

    /// A copy must never pass: this is the check that would have caught the model being taken out of the path.
    #[test]
    fn a_pass_through_is_reported_as_a_pass_through() {
        let t = hum_selftest(|i, o| { o.copy_from_slice(i); Ok(()) }, 1.2).expect("a copy always runs");
        println!("{}", t.line());
        assert!(!t.changed && !t.passed(), "{}", t.line());
        assert!(t.cut_db.abs() < 0.01, "{}", t.line());
    }

    #[test]
    fn portable_checks_pass_on_this_build() {
        let checks = run_checks();
        for check in &checks {
            assert!(check.ok, "{} failed: {}", check.name, check.detail);
        }
        assert_eq!(checks.len(), 8, "every portable check runs, including the hum self-test");
    }
}
