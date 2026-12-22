//! Writes the structured session log (docs/log-schema.md) from the audio loop.
//! Records go through a bounded queue and never block audio. Any failure here only closes the log:
//! audio keeps running. Contains no audio and no text from outside the app.
//!
//! One file per session. A session that recorded a stop code, a stall, a skipped packet or a dropped
//! voice chunk is marked with a `.keep` file, so retention never deletes it; a session that ended
//! abnormally is also copied to `errors/`. Both are the evidence the next problem is diagnosed from.
use clear_mic::session_log::{
    file_is_error, keep_marker, plan_retention, session_file_name, LogFile, SessionLog,
    GLOBAL_CAP_BYTES,
};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub struct JsonLog {
    /// Frames the capture ring can hold: the heartbeat's cap_max, so a full ring is visible.
    cap_max: u64,
    log: Option<SessionLog>,
    path: Option<PathBuf>,
    pub frames: u64,
    pub resets: u64,
    pub skips: u64,
    /// Set when this session recorded a stop code, a stall, a skipped packet or a dropped voice chunk.
    trouble: bool,
    /// Engine restarts made inside this session.
    restarts: u64,
    finished: bool,
    began: Instant,
}
/// One second of voice-path instrumentation for the `voice` record. RMS/peak are x1e6 fixed point.
#[derive(Default)]
pub struct VoiceRec{pub frames:u64,pub gate_permille:u64,pub gate_open:bool,pub gate_floor_e6:u64,pub gate_rms_e6:u64,pub raw_rms_e6:u64,pub raw_peak_e6:u64,pub den_rms_e6:u64,pub den_peak_e6:u64,pub cin_rms_e6:u64,pub cin_peak_e6:u64,pub cout_rms_e6:u64,pub cout_peak_e6:u64,pub out_rms_e6:u64,pub out_peak_e6:u64,pub chunks:u64,pub late:u64,pub starves:u64,pub alive:bool,pub warming:bool,pub in_drop:u64,pub out_drop:u64,pub vq_samples:u64,pub inq_samples:u64,pub outq_samples:u64}

/// How the process left the session. Written in `session_end.outcome`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    /// The member pressed Stop (or the app closed while it was running).
    Stopped,
    /// The session ended with a stop code or an error.
    Error,
    /// The window was closed; the session was stopped by the close path.
    Closed,
    /// The session ended without a member stop request and without an error: the engine's own arming
    /// guard set the stop flag. Code 0 as well, but the text says so instead of blaming the member.
    Ended,
    /// The process ended without reaching the end of the session: no clean stop happened.
    Aborted,
}
impl Exit {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stopped => "stopped",
            Self::Error => "error",
            Self::Closed => "closed",
            Self::Ended => "ended",
            Self::Aborted => "aborted",
        }
    }
}

/// The commit this binary was built from. CI stamps the build as "<run id>-<sha>", so the sha after the
/// dash is the commit; an unstamped development build says so by leaving the field empty.
pub fn commit() -> &'static str {
    static ONCE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ONCE.get_or_init(|| {
        match clear_mic::update::STAMP.split_once('-') {
            Some((_, sha)) if sha.len() >= 7 && sha.chars().all(|c| c.is_ascii_hexdigit()) => sha.to_string(),
            _ => String::new(),
        }
    })
}
/// SHA-256 of the running executable, computed once per process. This is the one field that proves which
/// binary wrote a log: a delivered file and a log can be matched by it without asking anyone.
pub fn exe_sha256() -> &'static str {
    static ONCE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ONCE.get_or_init(|| match std::env::current_exe().map(std::fs::read) {
        Ok(Ok(bytes)) => clear_mic::update::sha256_hex(&bytes),
        _ => String::new(),
    })
}
/// One line that names the running binary without asking anyone: the CI stamp's commit and the SHA-256 of
/// the file that is actually executing. The printed "Build 3.0.0.5" is a constant in the source and cannot
/// identify a build, so every session line carries this instead.
pub fn identity() -> String {
    let commit = if commit().is_empty() { "unstamped" } else { commit() };
    let sha = exe_sha256();
    let short = if sha.len() >= 12 { &sha[..12] } else { sha };
    format!("Clear Mic {} (commit {commit}), exe {short}", clear_mic::performance::BUILD)
}
fn dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("ClearMic").join("sessions"))
}

/// Retention over the session folder: keep the newest `KEEP_SESSIONS` and stay under the byte cap,
/// never delete a session marked `.keep` or one that ended abnormally, and drop the `.keep` marker of
/// any file that is gone.
fn retention(dir: &Path) {
    retention_with(dir, GLOBAL_CAP_BYTES);
}

/// The same rule with an explicit byte cap, so the policy can be tested without writing 100 MB.
fn retention_with(dir: &Path, cap: u64) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut names: Vec<(String, PathBuf)> = Vec::new();
    for e in rd.flatten() {
        let Ok(kind) = e.file_type() else { continue };
        if !kind.is_file() {
            continue;
        }
        names.push((e.file_name().to_string_lossy().to_string(), e.path()));
    }
    // Markers are read first: a session file is classified with its marker already known.
    let markers: Vec<String> = names
        .iter()
        .map(|(n, _)| n.clone())
        .filter(|n| clear_mic::session_log::is_keep_marker(n))
        .collect();
    let mut files = Vec::new();
    for (name, path) in &names {
        if clear_mic::session_log::is_keep_marker(name) {
            continue;
        }
        if !name.starts_with("session-") || !name.ends_with(".jsonl") {
            continue;
        }
        let Ok(m) = std::fs::metadata(path) else { continue };
        let tail = read_tail(path, 2048);
        let protected = markers
            .iter()
            .any(|k| clear_mic::session_log::marker_target(k) == Some(name.as_str()));
        files.push(LogFile { started: 0, error: file_is_error(&tail), protected, bytes: m.len(), name: name.clone() });
    }
    // The error copies are part of the folder's size: they are never deleted, but the cap has to see
    // them or the folder can grow past it with no session left to delete.
    if let Ok(rd) = std::fs::read_dir(dir.join("errors")) {
        for e in rd.flatten() {
            let Ok(m) = e.metadata() else { continue };
            files.push(LogFile {
                started: 0,
                error: true,
                protected: true,
                bytes: m.len(),
                name: format!("errors/{}", e.file_name().to_string_lossy()),
            });
        }
    }
    // The name starts with a sortable UTC stamp, so ordering by name is ordering by start time.
    files.sort_by(|a, b| a.name.cmp(&b.name));
    for (i, f) in files.iter_mut().enumerate() {
        f.started = i as u64;
    }
    for name in plan_retention(&files, cap).delete {
        let _ = std::fs::remove_file(dir.join(&name));
        let _ = std::fs::remove_file(dir.join(keep_marker(&name)));
    }
    // A marker whose session file is gone keeps nothing alive.
    for marker in markers {
        if let Some(target) = clear_mic::session_log::marker_target(&marker) {
            if !dir.join(target).exists() {
                let _ = std::fs::remove_file(dir.join(&marker));
            }
        }
    }
}

/// The last `n` bytes of a file, for the terminal-record check. A session file can be 20 MB, and
/// retention runs at every start: reading the whole file for its last line is wasted I/O.
fn read_tail(path: &Path, n: u64) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(path) else { return String::new() };
    let Ok(len) = f.metadata().map(|m| m.len()) else { return String::new() };
    if f.seek(SeekFrom::Start(len.saturating_sub(n))).is_err() {
        return String::new();
    }
    let mut buf = Vec::with_capacity(n as usize);
    let _ = f.take(n).read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).to_string()
}

/// Copies an abnormal session next to the others in `errors/`, so the permanent archive does not
/// depend on the rotation above.
fn archive_error(dir: &Path, path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?.to_string_lossy().to_string();
    let errors = dir.join("errors");
    std::fs::create_dir_all(&errors).ok()?;
    let target = errors.join(format!("error-{name}"));
    std::fs::copy(path, &target).ok()?;
    Some(target)
}

/// Deletes every session file and keep marker in the store, on the member's explicit Delete logs
/// action. The `errors/` copies stay: they are the evidence a problem happened.
pub fn delete_sessions() {
    let Some(dir) = dir() else { return };
    let Ok(rd) = std::fs::read_dir(&dir) else { return };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with("session-") && (name.ends_with(".jsonl") || clear_mic::session_log::is_keep_marker(&name)) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Writes the `.keep` marker. Failure only means the file can be rotated away later.
fn mark_keep(path: &Path) {
    if let Some(name) = path.file_name().map(|n| n.to_string_lossy().to_string()) {
        let marker = path.with_file_name(keep_marker(&name));
        let _ = std::fs::write(marker, b"keep: this session recorded a stop code, a stall, a skip or a dropped chunk\n");
    }
}

impl JsonLog {
    pub fn closed() -> Self {
        Self {
            cap_max: clear_mic::policy::CAPTURE_RING as u64,
            log: None,
            path: None,
            frames: 0,
            resets: 0,
            skips: 0,
            trouble: false,
            restarts: 0,
            finished: false,
            began: Instant::now(),
        }
    }
    pub fn open(session: u64, flags: &str, config: &str) -> Self {
        let mut me = Self::closed();
        let Some(dir) = dir() else { return me };
        if std::fs::create_dir_all(&dir).is_err() {
            return me;
        }
        retention(&dir);
        let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let path = dir.join(session_file_name(secs, &format!("{session}")));
        let Ok(mut log) = SessionLog::open(&path, 1) else { return me };
        let utc_ms = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
        let build = clear_mic::performance::BUILD;
        log.record("session_begin", |r| {
            r.u("utc_ms", utc_ms)
                .s("build", build)
                .s("commit", commit())
                .s("exe_sha256", exe_sha256())
                // The light build carries no model file; a build with one fills this in. Empty is not a
                // missing field: it says this build has no model to hash.
                .s("model_sha256", "")
                .s("flags", flags)
                .s("config", config)
                .s("system", "windows")
        });
        me.log = Some(log);
        me.path = Some(path);
        me
    }
    /// True when this session has a log file on disk.
    pub fn is_open(&self) -> bool {
        self.log.is_some()
    }
    /// The session file, for the status line and the diagnostic bundle.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }
    pub fn trouble(&self) -> bool {
        self.trouble
    }
    /// Records that something went wrong in this session, so the file is never rotated away.
    pub fn note_trouble(&mut self) {
        self.trouble = true;
    }
    /// `ppm` is the measured difference between the audio clock and the app clock (drift), not the
    /// corrector's clamped output: a clamped value reads as a constant -1000 and hides the real figure.
    /// `cpu_audio_us` is the audio thread's own CPU time over the last second, measured with GetThreadTimes.
    /// `delay_samples` is the queue depth the loop actually steered on: the driver's blocks plus the
    /// software packet queue, in samples. `handles`, `threads` and `ws_bytes` are process counts and sizes
    /// (zero when the call failed), and `fg` is the coarse class own/other/none, never an application name.
    pub fn heartbeat(&mut self, cap_now: u64, render_bytes: u64, render_pkts: u64, ppm: i64, cpu_audio_us: u64, delay_samples: u64, res: &super::resmon::Res) {
        let (frames, skips, resets, cap_max) = (self.frames, self.skips, self.resets, self.cap_max);
        if let Some(l) = &mut self.log {
            l.record("heartbeat", |r| {
                r.u("frames", frames)
                    .u("cap_now", cap_now)
                    .u("cap_max", cap_max)
                    .u("render_bytes", render_bytes)
                    .u("render_pkts", render_pkts)
                    .i("ppm", ppm)
                    .u("cpu_audio_us", cpu_audio_us)
                    .u("delay_samples", delay_samples)
                    .u("pf_delta", 0)
                    .u("handles", res.handles as u64)
                    .u("threads", res.threads as u64)
                    .u("ws_bytes", res.ws_bytes)
                    .u("skips", skips)
                    .u("resets", resets)
                    .s("fg", res.fg)
            });
        }
    }
    /// One per-second voice-path instrumentation record. Levels are aggregates, never samples.
    pub fn voice(&mut self, v: &VoiceRec) {
        if v.late > 0 || v.starves > 0 || v.in_drop > 0 || v.out_drop > 0 {
            self.trouble = true;
        }
        if let Some(l) = &mut self.log {
            l.record("voice", |r| {
                r.u("frames", v.frames)
                    .u("gate_permille", v.gate_permille)
                    .b("gate_open", v.gate_open)
                    .u("gate_floor_e6", v.gate_floor_e6)
                    .u("gate_rms_e6", v.gate_rms_e6)
                    .u("raw_rms_e6", v.raw_rms_e6)
                    .u("raw_peak_e6", v.raw_peak_e6)
                    .u("den_rms_e6", v.den_rms_e6)
                    .u("den_peak_e6", v.den_peak_e6)
                    .u("cin_rms_e6", v.cin_rms_e6)
                    .u("cin_peak_e6", v.cin_peak_e6)
                    .u("cout_rms_e6", v.cout_rms_e6)
                    .u("cout_peak_e6", v.cout_peak_e6)
                    .u("out_rms_e6", v.out_rms_e6)
                    .u("out_peak_e6", v.out_peak_e6)
                    .u("chunks", v.chunks)
                    .u("late", v.late)
                    .u("starves", v.starves)
                    .b("alive", v.alive)
                    .b("warming", v.warming)
                    .u("in_drop", v.in_drop)
                    .u("out_drop", v.out_drop)
                    .u("vq_samples", v.vq_samples)
                    .u("inq_samples", v.inq_samples)
                    .u("outq_samples", v.outq_samples)
            });
        }
    }
    /// The voice status note text, written when it changes (the screen line is not NVDA-readable in time).
    pub fn status_note(&mut self, text: &str) {
        if let Some(l) = &mut self.log {
            l.record("status_note", |r| r.s("text", text));
        }
    }
    /// One of the documented event codes (`clear_mic::session_log::EVENT_CODES`).
    pub fn event(&mut self, code: u64, value: i64, text: &str) {
        if let Some(l) = &mut self.log {
            l.record("event", |r| r.u("code", code).i("value", value).s("text", text));
        }
    }
    /// A stall: the session is marked as evidence so this file is kept.
    #[allow(clippy::too_many_arguments)]
    pub fn stall(
        &mut self,
        wall: Duration,
        model: Duration,
        clock: Duration,
        render: Duration,
        requeue: Duration,
        cap_before: u64,
    ) {
        self.trouble = true;
        let frame = self.frames;
        let us = |d: Duration| d.as_micros().min(u64::MAX as u128) as u64;
        if let Some(l) = &mut self.log {
            l.record("stall", |r| {
                r.u("frame", frame)
                    .u("wall_us", us(wall))
                    .u("total_us", us(wall))
                    .u("model_us", us(model))
                    .u("clock_us", us(clock))
                    .u("render_us", us(render))
                    .u("requeue_us", us(requeue))
                    .u("cap_before", cap_before)
                    .u("cap_after", 0)
                    .u("rq_pkts", 0)
                    .u("thread_dt_us", 0)
                    .u("pf_delta", 0)
                    .u("timer_100ns", 0)
                    .s("fg", "")
            });
        }
    }
    /// One run of skipped render packets, logged when it ends.
    pub fn skip_run(&mut self, run: clear_mic::policy::SkipRun) {
        self.trouble = true;
        if let Some(l) = &mut self.log {
            l.record("event", |r| {
                r.u("code", 9).i("value", run.len as i64).s("text", "skip_run")
            });
        }
    }
    /// Counts an engine restart made inside this session.
    pub fn restarted(&mut self, count: u64, reason: &str) {
        self.restarts = self.restarts.max(count);
        self.trouble = true;
        if let Some(l) = &mut self.log {
            l.record("event", |r| r.u("code", 12).i("value", count as i64).s("text", reason));
        }
    }
    /// Writes the terminal records. Called on every path out of the session.
    pub fn finish(&mut self, result: &Result<(), String>, exit: Exit) {
        if self.finished {
            return;
        }
        self.finished = true;
        let (frames, resets, skips) = (self.frames, self.resets, self.skips);
        let ms = self.began.elapsed().as_millis() as u64;
        let restart = if self.restarts == 0 { "none".to_string() } else { format!("{} in session", self.restarts) };
        // start: the session never reached a frame; run: it stopped while audio was flowing.
        let stage = if frames == 0 { "start" } else { "run" };
        let abnormal = result.is_err() || exit == Exit::Aborted;
        if let Some(l) = &mut self.log {
            match result {
                Ok(()) => {
                    l.record("stop", |r| {
                        r.u("code", 0)
                            .s("text", if exit == Exit::Ended {
                                "Ended without a member stop request, before any audio was captured"
                            } else {
                                "Stopped by the member"
                            })
                            .s("stage", stage)
                            .b("first_error", false)
                            .b("teardown_error", false)
                            .u("frames", frames)
                            .u("resets", resets)
                            .u("skips", skips)
                            .s("restart", restart.as_str())
                    });
                }
                Err(e) => {
                    // A stop reason can arrive wrapped in more text (a device fault adds what to do
                    // next), so the reason is matched inside the message, not only as the whole of it.
                    let code = clear_mic::policy::StopReason::ALL
                        .iter()
                        .find(|r| e.contains(&r.status()))
                        .map(|r| r.code() as u64)
                        .unwrap_or(1);
                    // The record must name the failure. A known reason keeps its stable status line, and the
                    // engine's own words follow it: the call that failed, the device and the Windows code.
                    // A record that says only "Stopped on an error" hides the one thing the log exists for.
                    let detail: String = clear_mic::policy::device_fault_reason(e)
                        .chars()
                        .map(|c| if c.is_control() { ' ' } else { c })
                        .take(400)
                        .collect();
                    let known = clear_mic::policy::StopReason::ALL
                        .iter()
                        .find(|r| e.contains(&r.status()))
                        .map(|r| r.status());
                    let text = match known {
                        Some(status) => format!("{status}. {detail}"),
                        None => format!("Stopped on an error: {detail}"),
                    };
                    l.record("stop", |r| {
                        r.u("code", code)
                            .s("text", &text)
                            .s("stage", stage)
                            .b("first_error", true)
                            .b("teardown_error", false)
                            .u("frames", frames)
                            .u("resets", resets)
                            .u("skips", skips)
                            .s("restart", restart.as_str())
                    });
                }
            }
            let skipped = l.skipped_records();
            l.record("session_end", |r| {
                r.u("frames", frames)
                    .u("duration_ms", ms)
                    .s("outcome", exit.as_str())
                    .u("skipped_records", skipped)
            });
        }
        self.close(abnormal);
    }
    fn close(&mut self, abnormal: bool) {
        // Dropping the writer flushes and joins the writer thread before the file is touched again.
        self.log = None;
        let Some(path) = self.path.clone() else { return };
        if abnormal {
            if let Some(dir) = path.parent() {
                archive_error(dir, &path);
            }
        }
        if abnormal || self.trouble {
            mark_keep(&path);
        }
    }
}

impl Drop for JsonLog {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        // No clean stop happened: the process is leaving by another path (early return, panic or exit).
        // The terminal record is written here so every exit leaves a reason in the file.
        self.finished = true;
        let (frames, ms) = (self.frames, self.began.elapsed().as_millis() as u64);
        if let Some(l) = &mut self.log {
            l.record("truncated", |r| r.s("reason", "the session ended without a clean stop (aborted path)"));
            let skipped = l.skipped_records();
            l.record("session_end", |r| {
                r.u("frames", frames)
                    .u("duration_ms", ms)
                    .s("outcome", Exit::Aborted.as_str())
                    .u("skipped_records", skipped)
            });
        }
        self.close(true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tempdir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cm-jsonlog-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_session(dir: &Path, name: &str, tail: &str, bytes: u64) -> PathBuf {
        let path = dir.join(name);
        let mut text = String::from("{\"v\":2,\"type\":\"session_begin\"}\n");
        text.push_str(tail);
        std::fs::write(&path, &text).unwrap();
        if bytes > text.len() as u64 {
            let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
            use std::io::Write;
            f.write_all(&vec![b' '; (bytes - text.len() as u64) as usize]).unwrap();
        }
        path
    }

    #[test]
    fn retention_keeps_every_session_under_the_cap_and_never_the_evidence_over_it() {
        let dir = tempdir("retention");
        // Twenty-five clean sessions, one abnormal one and one marked one.
        for n in 0..25 {
            write_session(&dir, &format!("session-2026120{n:02}T000000Z-a.jsonl"), "{\"type\":\"stop\",\"code\":0,}\n", 0);
        }
        write_session(&dir, "session-202612100T000000Z-bad.jsonl", "{\"type\":\"stop\",\"code\":12,}\n", 0);
        let protected = write_session(&dir, "session-202612101T000000Z-keep.jsonl", "{\"type\":\"stop\",\"code\":0,}\n", 0);
        std::fs::write(protected.with_file_name(keep_marker("session-202612101T000000Z-keep.jsonl")), b"keep\n").unwrap();

        // Under the 100 MB cap nothing is deleted, however old a session is.
        retention(&dir);
        let kept = |dir: &Path| -> Vec<String> {
            std::fs::read_dir(dir)
                .unwrap()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().to_string())
                .filter(|n| n.ends_with(".jsonl"))
                .collect()
        };
        assert_eq!(kept(&dir).len(), 27);

        // Over the cap the oldest clean sessions go first; the evidence stays.
        retention_with(&dir, 200);
        let left = kept(&dir);
        assert!(left.len() < 27);
        assert!(left.contains(&"session-202612100T000000Z-bad.jsonl".to_string()), "an abnormal session is never deleted");
        assert!(left.contains(&"session-202612101T000000Z-keep.jsonl".to_string()), "a marked session is never deleted");
        assert!(!left.contains(&"session-202612000T000000Z-a.jsonl".to_string()), "the oldest clean session is deleted first");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_stale_keep_marker_is_removed_without_its_session() {
        let dir = tempdir("marker");
        std::fs::write(dir.join(keep_marker("session-202612010T000000Z-gone.jsonl")), b"keep\n").unwrap();
        retention(&dir);
        assert!(!dir.join(keep_marker("session-202612010T000000Z-gone.jsonl")).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_abnormal_session_is_copied_into_errors() {
        let dir = tempdir("errors");
        let path = write_session(&dir, "session-202612010T000000Z-x.jsonl", "{\"type\":\"stop\",\"code\":12,}\n", 0);
        let copied = archive_error(&dir, &path).expect("copy");
        assert!(copied.exists());
        assert_eq!(copied.file_name().unwrap().to_string_lossy(), "error-session-202612010T000000Z-x.jsonl");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_marked_session_writes_its_keep_marker() {
        let dir = tempdir("keepmark");
        let path = write_session(&dir, "session-202612010T000000Z-y.jsonl", "{\"type\":\"stop\",\"code\":0,}\n", 0);
        mark_keep(&path);
        assert!(path.with_file_name(keep_marker("session-202612010T000000Z-y.jsonl")).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
