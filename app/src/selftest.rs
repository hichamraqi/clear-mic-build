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

fn check_constants() -> Check {
    let expected = [
        ("CAPTURE_RING", policy::CAPTURE_RING, 32),
        ("SAFE_RESET_THRESHOLD", policy::SAFE_RESET_THRESHOLD, 24),
        ("KEEP_NEWEST", policy::KEEP_NEWEST, 2),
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

    #[test]
    fn portable_checks_pass_on_this_build() {
        let checks = run_checks();
        for check in &checks {
            assert!(check.ok, "{} failed: {}", check.name, check.detail);
        }
        assert_eq!(checks.len(), 7);
    }
}
