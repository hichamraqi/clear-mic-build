//! Plain summary of one session log file. Pure: takes the text, returns the report text.
//! Used by `clear-mic --analyze-log <file>`, which works on every platform.
use crate::session_log::{read_session, EVENT_CODES};

pub fn summarize(text: &str) -> Result<String, String> {
    let file = read_session(text)?;
    let recs = &file.records;
    let mut lines: Vec<String> = Vec::new();

    if let Some(begin) = recs.iter().find(|r| r.kind == "session_begin") {
        lines.push(format!("Build {} commit {}", begin.text("build"), begin.text("commit")));
    }
    let ending = recs.iter().rev().find(|r| matches!(r.kind.as_str(), "stop" | "session_end" | "truncated"));
    lines.push(match ending {
        Some(r) if r.kind == "stop" => format!("Stopped with code {}: {}", r.u("code"), r.text("text")),
        Some(r) if r.kind == "session_end" => format!("Ended normally: {}", r.text("outcome")),
        Some(r) => format!("Did not end cleanly: {}", r.text("reason")),
        None => "No end record: the session was cut short".to_string(),
    });
    if file.torn_tail {
        lines.push("The last line was incomplete and was ignored".to_string());
    }

    let heartbeat_frames = recs.iter().rev().find(|r| r.kind == "heartbeat").map(|r| r.u("frames")).unwrap_or(0);
    let frames = recs.iter().rev().find(|r| r.kind == "session_end").map(|r| r.u("frames")).unwrap_or(heartbeat_frames);
    lines.push(format!("Frames: {frames}"));

    let stalls = recs.iter().filter(|r| r.kind == "stall").count();
    let worst_us = recs
        .iter()
        .filter(|r| matches!(r.kind.as_str(), "stall" | "frame"))
        .map(|r| r.u("total_us"))
        .max()
        .unwrap_or(0);
    lines.push(format!("Stalls: {stalls}. Worst frame: {:.1} ms", worst_us as f64 / 1000.0));

    let event_count = |code: u64| recs.iter().filter(|r| r.kind == "event" && r.u("code") == code).count();
    lines.push(format!("Safe resets: {}. Skip runs: {}", event_count(8), event_count(9)));

    let dropped: u64 = recs.iter().filter(|r| r.kind == "log_dropped").map(|r| r.u("count")).sum();
    let skipped = recs.iter().rev().find(|r| r.kind == "session_end").map(|r| r.u("skipped_records")).unwrap_or(0);
    lines.push(format!("Records dropped by the writer: {dropped}. Records skipped in small-size mode: {skipped}"));
    if recs.iter().any(|r| r.kind == "rate_change") {
        lines.push("Coarse recording was switched on because the session reached its size cap".to_string());
    }

    let mut events: Vec<String> = Vec::new();
    for (code, name) in EVENT_CODES {
        let n = event_count(*code);
        if n > 0 {
            events.push(format!("{name} {n}"));
        }
    }
    if !events.is_empty() {
        lines.push(format!("Events: {}", events.join(", ")));
    }
    Ok(lines.join("\n"))
}

/// Arabic stop explanation for a stable stop code. Codes are never renumbered (see `policy::StopReason`).
fn stop_hint_ar(code: u64) -> &'static str {
    match crate::policy::StopReason::from_code(code as u32) {
        Some(crate::policy::StopReason::CaptureBacklog) => "تراكمت إطارات الميكروفون وامتلأ المخزن (مخزن الالتقاط كامل ثانية). البرنامج وقف بدل ما يقطع الصوت.",
        Some(crate::policy::StopReason::CaptureStorm) => "تراكم الميكروفون اتكرر أربع مرات خلال 30 ثانية بعد إعادة ضبط آمنة. الميكروفون مش قادر يواكب.",
        Some(crate::policy::StopReason::OutputBacklog) => "الكابل الافتراضي ما استلمش صوت لمدة 100 حزمة ورا بعض (حوالي ثانية).",
        Some(crate::policy::StopReason::DeviceRemoved) => "جهاز (ميكروفون أو إخراج) اتشال أو رجع خطأ. الجلسة وقفت بشكل نظيف وتقدر تبدأ تاني.",
        Some(crate::policy::StopReason::StartupOpen) => "الجلسة ما قدرتش تفتح الميكروفون أو المسار وقت البدء، فما اتسجلش ولا فريم صوت.",
        None if code == 0 => "وقفة عادية بطلب المستخدم.",
        None => "كود غير معروف.",
    }
}

/// Same facts as `summarize`, in Arabic, for the member. Pure; used by `clear-mic --analyze-log-ar <file>`.
pub fn summarize_ar(text: &str) -> Result<String, String> {
    let file = read_session(text)?;
    let recs = &file.records;
    let mut lines: Vec<String> = Vec::new();
    if let Some(begin) = recs.iter().find(|r| r.kind == "session_begin") {
        lines.push(format!("النسخة {} (commit {})", begin.text("build"), begin.text("commit")));
    }
    let ending = recs.iter().rev().find(|r| matches!(r.kind.as_str(), "stop" | "session_end" | "truncated"));
    lines.push(match ending {
        Some(r) if r.kind == "stop" => format!("انتهت بالوقف، الكود [R-{}]: {}", r.u("code"), stop_hint_ar(r.u("code"))),
        Some(r) if r.kind == "session_end" => format!("انتهت بشكل طبيعي: {}", r.text("outcome")),
        Some(r) => format!("ما انتهتش بشكل سليم: {}", r.text("reason")),
        None => "مفيش سجل نهاية: الجلسة اتقطعت".to_string(),
    });
    if file.torn_tail {
        lines.push("آخر سطر كان ناقص وتم تجاهله".to_string());
    }
    let heartbeat_frames = recs.iter().rev().find(|r| r.kind == "heartbeat").map(|r| r.u("frames")).unwrap_or(0);
    let frames = recs.iter().rev().find(|r| r.kind == "session_end").map(|r| r.u("frames")).unwrap_or(heartbeat_frames);
    lines.push(format!("عدد الإطارات: {frames}"));
    let stalls = recs.iter().filter(|r| r.kind == "stall").count();
    let worst_us = recs.iter().filter(|r| matches!(r.kind.as_str(), "stall" | "frame")).map(|r| r.u("total_us")).max().unwrap_or(0);
    lines.push(format!("عدد التعثرات: {stalls}. أسوأ إطار: {:.1} مللي ثانية", worst_us as f64 / 1000.0));
    let event_count = |code: u64| recs.iter().filter(|r| r.kind == "event" && r.u("code") == code).count();
    lines.push(format!("إعادات الضبط الآمنة: {}. مرات تخطي الإخراج: {}", event_count(8), event_count(9)));
    let dropped: u64 = recs.iter().filter(|r| r.kind == "log_dropped").map(|r| r.u("count")).sum();
    lines.push(format!("سجلات ضاعت من الكتابة: {dropped}"));
    Ok(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_log::Record;

    fn fixture_text() -> String {
        let mut text = String::new();
        text.push_str(&Record::new("session_begin", 1, 0, 1).u("utc_ms", 1).s("build", "34.0").s("commit", "abc1234").s("exe_sha256", "0").s("model_sha256", "0").s("flags", "").s("config", "").s("system", "").finish());
        text.push_str(&Record::new("heartbeat", 2, 1_000_000_000, 1).u("frames", 100).u("cap_now", 1).u("cap_max", 2).u("render_bytes", 0).u("render_pkts", 0).i("ppm", 0).u("cpu_audio_us", 0).u("delay_samples", 0).u("pf_delta", 0).u("handles", 1).u("threads", 1).u("ws_bytes", 1).u("skips", 0).u("resets", 0).s("fg", "x").finish());
        text.push_str(&Record::new("stall", 3, 1_100_000_000, 1).u("frame", 110).u("wall_us", 124000).u("total_us", 124000).u("model_us", 1).u("clock_us", 1).u("render_us", 1).u("requeue_us", 1).u("cap_before", 12).u("cap_after", 2).u("rq_pkts", 10).u("thread_dt_us", 1).u("pf_delta", 0).u("timer_100ns", 10000).s("fg", "x").finish());
        text.push_str(&Record::new("event", 4, 1_100_000_100, 1).u("code", 8).i("value", 10).s("text", "safe reset").finish());
        text.push_str(&Record::new("log_dropped", 5, 1_200_000_000, 2).u("count", 3).finish());
        text.push_str(&Record::new("stop", 6, 2_000_000_000, 1).u("code", 0).s("text", "Stopped by the member").s("stage", "none").b("first_error", false).b("teardown_error", false).u("frames", 200).u("resets", 1).u("skips", 0).s("restart", "none").finish());
        text
    }

    #[test]
    fn summary_reports_the_main_facts() {
        let report = summarize(&fixture_text()).unwrap();
        assert!(report.contains("Build 34.0 commit abc1234"));
        assert!(report.contains("Stopped with code 0: Stopped by the member"));
        assert!(report.contains("Stalls: 1. Worst frame: 124.0 ms"));
        assert!(report.contains("Safe resets: 1. Skip runs: 0"));
        assert!(report.contains("Records dropped by the writer: 3"));
        assert!(report.contains("Events: safe_reset 1"));
    }

    #[test]
    fn arabic_summary_reports_the_main_facts() {
        let report = summarize_ar(&fixture_text()).unwrap();
        assert!(report.contains("النسخة 34.0 (commit abc1234)"));
        assert!(report.contains("[R-0]"));
        assert!(report.contains("عدد التعثرات: 1. أسوأ إطار: 124.0"));
        assert!(report.contains("إعادات الضبط الآمنة: 1"));
        assert!(report.contains("سجلات ضاعت من الكتابة: 3"));
    }

    #[test]
    fn arabic_hint_exists_for_every_stop_code() {
        for r in crate::policy::StopReason::ALL {
            assert!(!stop_hint_ar(r.code() as u64).contains("غير معروف"));
        }
    }

    #[test]
    fn torn_tail_is_reported_and_missing_end_is_called_out() {
        let text = fixture_text();
        let cut = &text[..text.len() - 20];
        let report = summarize(cut).unwrap();
        assert!(report.contains("incomplete and was ignored"));
        assert!(report.contains("No end record"));
    }

    /// Run once with `cargo test --lib regenerate_fixture -- --ignored` to rebuild the fixture file.
    #[test]
    #[ignore]
    fn regenerate_fixture() {
        std::fs::write(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/session-sample.jsonl"), fixture_text()).unwrap();
    }

    #[test]
    fn checked_in_fixture_matches_the_generator_and_summarizes() {
        let on_disk = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/session-sample.jsonl")).unwrap();
        assert!(on_disk.replace("\r\n","\n") == fixture_text(), "fixture is out of date; run the ignored test regenerate_fixture");
        assert!(summarize(&on_disk).unwrap().contains("Stalls: 1"));
    }

    #[test]
    fn damaged_middle_line_is_an_error() {
        let text = fixture_text().replacen("\"frames\":100", "\"frames\":101", 1);
        assert!(summarize(&text).unwrap_err().contains("line 2"));
    }
}
