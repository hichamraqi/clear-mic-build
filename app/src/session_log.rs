//! Session log, schema version 2. Pure and device-free: the Windows loop builds records,
//! this module encodes, checks and stores them.
//!
//! Format: one JSON object per line. Every line ends with a CRC32 (hex) of the text before it,
//! so a torn tail (power cut, full disk) is detectable. Only the fields in `KINDS` are allowed;
//! an unknown kind or field is a validation error. Free text only appears in fields typed `S`.
//! No audio samples are ever recorded.
use std::{
    collections::VecDeque,
    fmt,
    io::{self, Write},
    path::Path,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc::{self, SyncSender, TrySendError},
        Arc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub const SCHEMA_VERSION: u64 = 2;
/// Global cap for all session files together (oldest deletable sessions are deleted first).
pub const GLOBAL_CAP_BYTES: u64 = 100 * 1024 * 1024;
/// No count limit: every session is kept until the folder passes `GLOBAL_CAP_BYTES`. The owner asked
/// for the whole history, so a quiet week never costs him the session that had the problem.
pub const KEEP_SESSIONS: usize = usize::MAX;
/// Per-session cap; above it the session switches to a coarser record rate and says so.
pub const SESSION_CAP_BYTES: u64 = 20 * 1024 * 1024;
/// Flight recorder window and rate: last 60 s of 10 ms frames.
pub const FLIGHT_SECONDS: usize = 60;
pub const FRAMES_PER_SECOND: usize = 100;
pub const FLIGHT_CAPACITY: usize = FLIGHT_SECONDS * FRAMES_PER_SECOND;
/// Queue between the audio side and the writer thread. Full queue drops and counts, never blocks.
pub const QUEUE_CAPACITY: usize = 4096;
/// The writer flushes to disk at every terminal record and at least this often.
pub const FLUSH_EVERY: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ty {
    U,
    I,
    B,
    S,
}

/// Field names shared by every record.
pub const COMMON: &[(&str, Ty)] = &[
    ("v", Ty::U),
    ("seq", Ty::U),
    ("t_ns", Ty::U),
    ("tid", Ty::U),
    ("type", Ty::S),
    ("crc", Ty::S),
];

pub struct KindDef {
    pub name: &'static str,
    pub terminal: bool,
    pub fields: &'static [(&'static str, Ty)],
}

pub const KINDS: &[KindDef] = &[
    KindDef { name: "session_begin", terminal: false, fields: &[
        ("utc_ms", Ty::U), ("build", Ty::S), ("commit", Ty::S), ("exe_sha256", Ty::S),
        ("model_sha256", Ty::S), ("flags", Ty::S), ("config", Ty::S), ("system", Ty::S),
    ]},
    KindDef { name: "heartbeat", terminal: false, fields: &[
        ("frames", Ty::U), ("cap_now", Ty::U), ("cap_max", Ty::U), ("render_bytes", Ty::U),
        ("render_pkts", Ty::U), ("ppm", Ty::I), ("cpu_audio_us", Ty::U), ("delay_samples", Ty::U),
        ("pf_delta", Ty::U),
        ("handles", Ty::U), ("threads", Ty::U), ("ws_bytes", Ty::U), ("skips", Ty::U),
        ("resets", Ty::U), ("fg", Ty::S),
    ]},
    KindDef { name: "frame", terminal: false, fields: &[
        ("frame", Ty::U), ("total_us", Ty::U), ("model_us", Ty::U), ("clock_us", Ty::U),
        ("render_us", Ty::U), ("requeue_us", Ty::U), ("other_us", Ty::U), ("cap_before", Ty::U),
        ("cap_after", Ty::U), ("rq_bytes", Ty::U), ("thread_dt_us", Ty::U), ("pf_delta", Ty::U),
    ]},
    KindDef { name: "stall", terminal: false, fields: &[
        ("frame", Ty::U), ("wall_us", Ty::U), ("total_us", Ty::U), ("model_us", Ty::U),
        ("clock_us", Ty::U), ("render_us", Ty::U), ("requeue_us", Ty::U), ("cap_before", Ty::U),
        ("cap_after", Ty::U), ("rq_pkts", Ty::U), ("thread_dt_us", Ty::U), ("pf_delta", Ty::U),
        ("timer_100ns", Ty::U), ("fg", Ty::S),
    ]},
    KindDef { name: "event", terminal: false, fields: &[
        ("code", Ty::U), ("value", Ty::I), ("text", Ty::S),
    ]},
    KindDef { name: "rate_change", terminal: false, fields: &[
        ("per_s", Ty::U), ("reason", Ty::S),
    ]},
    // Voice-changer instrumentation, one record per second while the changer is on.
    // Levels are per-second aggregates (RMS/peak x1e6), never audio samples.
    KindDef { name: "voice", terminal: false, fields: &[
        ("frames", Ty::U), ("gate_permille", Ty::U), ("gate_open", Ty::B),
        ("gate_floor_e6", Ty::U), ("gate_rms_e6", Ty::U),
        ("raw_rms_e6", Ty::U), ("raw_peak_e6", Ty::U),
        ("den_rms_e6", Ty::U), ("den_peak_e6", Ty::U),
        ("cin_rms_e6", Ty::U), ("cin_peak_e6", Ty::U),
        ("cout_rms_e6", Ty::U), ("cout_peak_e6", Ty::U),
        ("out_rms_e6", Ty::U), ("out_peak_e6", Ty::U),
        ("chunks", Ty::U), ("late", Ty::U), ("starves", Ty::U),
        ("alive", Ty::B), ("warming", Ty::B),
        ("in_drop", Ty::U), ("out_drop", Ty::U),
        ("vq_samples", Ty::U), ("inq_samples", Ty::U), ("outq_samples", Ty::U),
    ]},
    // The voice status note text, written when it changes (NVDA cannot catch the screen line).
    KindDef { name: "status_note", terminal: false, fields: &[
        ("text", Ty::S),
    ]},
    KindDef { name: "log_dropped", terminal: false, fields: &[
        ("count", Ty::U),
    ]},
    KindDef { name: "stop", terminal: true, fields: &[
        ("code", Ty::U), ("text", Ty::S), ("stage", Ty::S), ("first_error", Ty::B),
        ("teardown_error", Ty::B), ("frames", Ty::U), ("resets", Ty::U), ("skips", Ty::U),
        ("restart", Ty::S),
    ]},
    KindDef { name: "session_end", terminal: true, fields: &[
        ("frames", Ty::U), ("duration_ms", Ty::U), ("outcome", Ty::S), ("skipped_records", Ty::U),
    ]},
    KindDef { name: "truncated", terminal: true, fields: &[
        ("reason", Ty::S),
    ]},
];

/// Documented event codes for `event` records. Codes are part of the file format; never renumber.
pub const EVENT_CODES: &[(u64, &str)] = &[
    (1, "foreground_change"),
    (2, "device_change"),
    (3, "power"),
    (4, "session_lock"),
    (5, "display_change"),
    (6, "tray"),
    (7, "user_action"),
    (8, "safe_reset"),
    (9, "skip_run"),
    (10, "music"),
    (11, "device_removed"),
    (12, "restart"),
    (13, "queue_warn"),
    (14, "clock_drift"),
    (15, "exit_reason"),
    (16, "clock_limit"),
];

/// Stop code for a user's own Stop. Error codes come from `policy::StopReason` (10..13).
pub const STOP_CODE_USER: u64 = 0;

pub fn kind_def(name: &str) -> Option<&'static KindDef> {
    KINDS.iter().find(|k| k.name == name)
}

pub fn is_terminal(name: &str) -> bool {
    kind_def(name).is_some_and(|k| k.terminal)
}

// ---------- CRC32 (IEEE, reflected), no dependency ----------
const CRC_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
};

pub fn crc32(bytes: &[u8]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for &b in bytes {
        c = CRC_TABLE[((c ^ b as u32) & 0xFF) as usize] ^ (c >> 8);
    }
    c ^ 0xFFFF_FFFF
}

// ---------- encoding ----------
fn escape_into(out: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
}

/// Builds one record line. Fields are written in the order given; the CRC is appended last.
pub struct Record {
    buf: String,
}

impl Record {
    pub fn new(kind: &str, seq: u64, t_ns: u64, tid: u64) -> Self {
        let mut buf = String::with_capacity(256);
        buf.push_str(&format!(
            "{{\"v\":{SCHEMA_VERSION},\"seq\":{seq},\"t_ns\":{t_ns},\"tid\":{tid},\"type\":\"{kind}\""
        ));
        Self { buf }
    }
    pub fn u(mut self, key: &str, value: u64) -> Self {
        self.buf.push_str(&format!(",\"{key}\":{value}"));
        self
    }
    pub fn i(mut self, key: &str, value: i64) -> Self {
        self.buf.push_str(&format!(",\"{key}\":{value}"));
        self
    }
    pub fn b(mut self, key: &str, value: bool) -> Self {
        self.buf.push_str(&format!(",\"{key}\":{value}"));
        self
    }
    pub fn s(mut self, key: &str, value: &str) -> Self {
        self.buf.push_str(&format!(",\"{key}\":\""));
        escape_into(&mut self.buf, value);
        self.buf.push('"');
        self
    }
    /// Finishes the line: CRC over everything written so far, then newline.
    pub fn finish(self) -> String {
        let crc = crc32(self.buf.as_bytes());
        let mut line = self.buf;
        line.push_str(&format!(",\"crc\":\"{crc:08x}\"}}\n"));
        line
    }
}

// ---------- decoding and validation ----------
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    U(u64),
    I(i64),
    B(bool),
    S(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Parsed {
    pub kind: String,
    pub seq: u64,
    pub t_ns: u64,
    pub fields: Vec<(String, Value)>,
}

impl Parsed {
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.fields.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }
    pub fn u(&self, key: &str) -> u64 {
        match self.get(key) {
            Some(Value::U(v)) => *v,
            _ => 0,
        }
    }
    pub fn text(&self, key: &str) -> &str {
        match self.get(key) {
            Some(Value::S(s)) => s.as_str(),
            _ => "",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LineError {
    NoNewline,
    BadCrc,
    Malformed(String),
    BadVersion(u64),
    UnknownKind(String),
    UnknownField(String),
    WrongType(String),
    MissingField(String),
}

impl fmt::Display for LineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoNewline => write!(f, "line has no end"),
            Self::BadCrc => write!(f, "checksum does not match"),
            Self::Malformed(at) => write!(f, "malformed at {at}"),
            Self::BadVersion(v) => write!(f, "schema version {v} not supported"),
            Self::UnknownKind(k) => write!(f, "unknown record type {k}"),
            Self::UnknownField(k) => write!(f, "unknown field {k}"),
            Self::WrongType(k) => write!(f, "wrong value type for {k}"),
            Self::MissingField(k) => write!(f, "missing field {k}"),
        }
    }
}

struct Cursor<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Cursor<'a> {
    fn expect(&mut self, c: u8) -> Result<(), LineError> {
        if self.b.get(self.i) == Some(&c) {
            self.i += 1;
            Ok(())
        } else {
            Err(LineError::Malformed(format!("byte {}", self.i)))
        }
    }
    fn string(&mut self) -> Result<String, LineError> {
        self.expect(b'"')?;
        let mut out = String::new();
        loop {
            let start = self.i;
            while let Some(&c) = self.b.get(self.i) {
                if c == b'"' || c == b'\\' {
                    break;
                }
                self.i += 1;
            }
            out.push_str(
                std::str::from_utf8(&self.b[start..self.i])
                    .map_err(|_| LineError::Malformed(format!("utf8 at {start}")))?,
            );
            match self.b.get(self.i) {
                Some(b'"') => {
                    self.i += 1;
                    return Ok(out);
                }
                Some(b'\\') => {
                    let esc = *self.b.get(self.i + 1).ok_or(LineError::Malformed("escape".into()))?;
                    self.i += 2;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let hex = std::str::from_utf8(
                                self.b.get(self.i..self.i + 4).ok_or(LineError::Malformed("unicode".into()))?,
                            )
                            .map_err(|_| LineError::Malformed("unicode".into()))?;
                            let code = u32::from_str_radix(hex, 16).map_err(|_| LineError::Malformed("unicode".into()))?;
                            out.push(char::from_u32(code).ok_or(LineError::Malformed("unicode".into()))?);
                            self.i += 4;
                        }
                        _ => return Err(LineError::Malformed(format!("escape at {}", self.i))),
                    }
                }
                _ => return Err(LineError::Malformed("unterminated string".into())),
            }
        }
    }
    fn value(&mut self) -> Result<Value, LineError> {
        match self.b.get(self.i) {
            Some(b'"') => Ok(Value::S(self.string()?)),
            Some(b't') if self.b[self.i..].starts_with(b"true") => {
                self.i += 4;
                Ok(Value::B(true))
            }
            Some(b'f') if self.b[self.i..].starts_with(b"false") => {
                self.i += 5;
                Ok(Value::B(false))
            }
            Some(c) if *c == b'-' || c.is_ascii_digit() => {
                let start = self.i;
                self.i += 1;
                while self.b.get(self.i).is_some_and(|c| c.is_ascii_digit()) {
                    self.i += 1;
                }
                let text = std::str::from_utf8(&self.b[start..self.i]).map_err(|_| LineError::Malformed("number".into()))?;
                if text.starts_with('-') {
                    text.parse::<i64>().map(Value::I).map_err(|_| LineError::Malformed("number".into()))
                } else {
                    text.parse::<u64>().map(Value::U).map_err(|_| LineError::Malformed("number".into()))
                }
            }
            _ => Err(LineError::Malformed(format!("value at {}", self.i))),
        }
    }
}

fn type_ok(ty: Ty, v: &Value) -> bool {
    matches!((ty, v), (Ty::U, Value::U(_)) | (Ty::I, Value::I(_)) | (Ty::I, Value::U(_)) | (Ty::B, Value::B(_)) | (Ty::S, Value::S(_)))
}

/// Checks one complete line (including its newline) and returns the record.
pub fn validate_line(line: &str) -> Result<Parsed, LineError> {
    let body = line.strip_suffix('\n').ok_or(LineError::NoNewline)?;
    let marker = body.rfind(",\"crc\":\"").ok_or(LineError::Malformed("crc".into()))?;
    let crc_text = body[marker + 8..].strip_suffix("\"}").ok_or(LineError::Malformed("crc end".into()))?;
    let expected = u32::from_str_radix(crc_text, 16).map_err(|_| LineError::Malformed("crc hex".into()))?;
    if crc32(&body.as_bytes()[..marker]) != expected {
        return Err(LineError::BadCrc);
    }
    let mut cur = Cursor { b: body.as_bytes(), i: 0 };
    cur.expect(b'{')?;
    let mut fields: Vec<(String, Value)> = Vec::new();
    loop {
        let key = cur.string()?;
        cur.expect(b':')?;
        let value = cur.value()?;
        fields.push((key, value));
        match cur.b.get(cur.i) {
            Some(b',') => cur.i += 1,
            Some(b'}') => {
                cur.i += 1;
                break;
            }
            _ => return Err(LineError::Malformed(format!("after value at {}", cur.i))),
        }
    }
    if cur.i != cur.b.len() {
        return Err(LineError::Malformed("trailing text".into()));
    }
    let version = match fields.iter().find(|(k, _)| k == "v") {
        Some((_, Value::U(v))) => *v,
        _ => return Err(LineError::MissingField("v".into())),
    };
    if version != SCHEMA_VERSION {
        return Err(LineError::BadVersion(version));
    }
    let kind = match fields.iter().find(|(k, _)| k == "type") {
        Some((_, Value::S(s))) => s.clone(),
        _ => return Err(LineError::MissingField("type".into())),
    };
    let def = kind_def(&kind).ok_or_else(|| LineError::UnknownKind(kind.clone()))?;
    for (key, value) in &fields {
        let ty = COMMON
            .iter()
            .chain(def.fields.iter())
            .find(|(name, _)| name == key)
            .map(|(_, ty)| *ty)
            .ok_or_else(|| LineError::UnknownField(key.clone()))?;
        if key == "crc" {
            continue;
        }
        if !type_ok(ty, value) {
            return Err(LineError::WrongType(key.clone()));
        }
    }
    for (name, _) in COMMON.iter().chain(def.fields.iter()) {
        if name == &"crc" {
            continue;
        }
        if !fields.iter().any(|(k, _)| k == name) {
            return Err(LineError::MissingField((*name).to_string()));
        }
    }
    let seq = match fields.iter().find(|(k, _)| k == "seq") {
        Some((_, Value::U(v))) => *v,
        _ => 0,
    };
    let t_ns = match fields.iter().find(|(k, _)| k == "t_ns") {
        Some((_, Value::U(v))) => *v,
        _ => 0,
    };
    Ok(Parsed { kind, seq, t_ns, fields })
}

#[derive(Debug, PartialEq)]
pub struct SessionFile {
    pub records: Vec<Parsed>,
    /// True when the last line was incomplete or failed its checksum (ignored, reported).
    pub torn_tail: bool,
    /// True when the last good record is a terminal one (session_end, stop or truncated).
    pub ended: bool,
}

/// Reads a whole session file. A bad line in the middle is corruption and fails the file;
/// a bad last line is a torn tail and is ignored. Sequence numbers and times must not go backwards.
pub fn read_session(text: &str) -> Result<SessionFile, String> {
    let mut records: Vec<Parsed> = Vec::new();
    let mut torn_tail = false;
    let pieces: Vec<&str> = text.split_inclusive('\n').collect();
    for (index, piece) in pieces.iter().enumerate() {
        let last = index + 1 == pieces.len();
        match validate_line(piece) {
            Ok(record) => {
                if let Some(prev) = records.last() {
                    if record.seq <= prev.seq {
                        return Err(format!("sequence went backwards at line {}", index + 1));
                    }
                    if record.t_ns < prev.t_ns {
                        return Err(format!("time went backwards at line {}", index + 1));
                    }
                }
                records.push(record);
            }
            Err(error) if last => {
                let _ = error;
                torn_tail = true;
            }
            Err(error) => return Err(format!("line {}: {error}", index + 1)),
        }
    }
    let ended = records.last().is_some_and(|r| is_terminal(&r.kind));
    Ok(SessionFile { records, torn_tail, ended })
}

// ---------- file names ----------
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// `yyyyMMddTHHmmssZ` in UTC, the sortable stamp every log file name starts with.
pub fn utc_stamp(unix_secs: u64) -> String {
    let days = (unix_secs / 86_400) as i64;
    let rem = unix_secs % 86_400;
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}{m:02}{d:02}T{:02}{:02}{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// `session-<UTC yyyyMMddTHHmmssZ>-<id>.jsonl`, or `errors/error-<same stem>.jsonl` for abnormal ends.
pub fn session_file_name(unix_secs: u64, id: &str) -> String {
    format!("session-{}-{id}.jsonl", utc_stamp(unix_secs))
}

/// Marker written next to a session that must not be deleted automatically: it stopped with a stop
/// code, or it recorded a stall, a skipped packet or a dropped voice chunk.
pub fn keep_marker(name: &str) -> String {
    format!("{name}.keep")
}

/// True when `name` is a keep marker rather than a session file.
pub fn is_keep_marker(name: &str) -> bool {
    name.ends_with(".jsonl.keep")
}

/// The session file a keep marker belongs to.
pub fn marker_target(name: &str) -> Option<&str> {
    name.strip_suffix(".keep")
}

// ---------- flight recorder ----------
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameSample {
    pub t_ns: u64,
    pub frame: u64,
    pub total_us: u32,
    pub model_us: u32,
    pub clock_us: u32,
    pub render_us: u32,
    pub requeue_us: u32,
    pub other_us: u32,
    pub cap_before: u16,
    pub cap_after: u16,
    pub rq_bytes: u32,
    pub thread_dt_us: u32,
    pub pf_delta: u32,
}

/// Preallocated ring of the last 60 s of frames. `push` never allocates.
pub struct FlightRecorder {
    buf: Vec<FrameSample>,
    next: usize,
    len: usize,
}

impl Default for FlightRecorder {
    fn default() -> Self {
        Self::new()
    }
}

impl FlightRecorder {
    pub fn new() -> Self {
        Self { buf: vec![FrameSample::default(); FLIGHT_CAPACITY], next: 0, len: 0 }
    }
    pub fn push(&mut self, sample: FrameSample) {
        self.buf[self.next] = sample;
        self.next = (self.next + 1) % FLIGHT_CAPACITY;
        if self.len < FLIGHT_CAPACITY {
            self.len += 1;
        }
    }
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    /// Samples oldest first.
    pub fn snapshot(&self) -> Vec<FrameSample> {
        let start = (self.next + FLIGHT_CAPACITY - self.len) % FLIGHT_CAPACITY;
        (0..self.len).map(|k| self.buf[(start + k) % FLIGHT_CAPACITY]).collect()
    }
    /// Samples whose time is within `window_ns` before `end_ns`, oldest first.
    pub fn window(&self, end_ns: u64, window_ns: u64) -> Vec<FrameSample> {
        self.snapshot().into_iter().filter(|s| s.t_ns <= end_ns && end_ns - s.t_ns <= window_ns).collect()
    }
}


/// True when a finished session file should be kept as an error file: it has no terminal record
/// (cut short) or its stop record has a non-zero code. `tail` is the end of the file.
pub fn file_is_error(tail: &str) -> bool {
    let last_terminal = tail.lines().rev().find(|l| l.contains("\"type\":\"stop\"") || l.contains("\"type\":\"session_end\"") || l.contains("\"type\":\"truncated\""));
    match last_terminal {
        None => true,
        Some(l) if l.contains("\"type\":\"session_end\"") => false,
        Some(l) if l.contains("\"type\":\"stop\"") => !l.contains("\"code\":0,"),
        Some(_) => true,
    }
}

// ---------- retention ----------
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogFile {
    pub name: String,
    pub bytes: u64,
    /// Ended abnormally: no terminal record, or a stop with a non-zero code.
    pub error: bool,
    /// Must never be deleted automatically: it recorded a stop code, a stall, a skipped packet or a
    /// dropped voice chunk, so it is the evidence for the next problem.
    pub protected: bool,
    /// Sort key: start time (UTC seconds) taken from the file name.
    pub started: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Retention {
    pub delete: Vec<String>,
    /// True when error and protected files alone are above the cap; they are never deleted here.
    pub over_cap_by_errors: bool,
    /// Files kept because they are error or protected files.
    pub kept_evidence: usize,
}

/// Pure retention rule for session files.
///
/// A file is deleted only when it is neither an error file nor protected. Deletion stops when both
/// limits hold: at most `keep` files and at most `cap` bytes. The newest files are always kept, so a
/// short session is never dropped in favour of an old long one.
pub fn plan_retention(files: &[LogFile], cap: u64) -> Retention {
    plan_retention_keep(files, cap, KEEP_SESSIONS)
}

/// `plan_retention` with an explicit file count, for tests and for a smaller archive.
pub fn plan_retention_keep(files: &[LogFile], cap: u64, keep: usize) -> Retention {
    let mut total: u64 = files.iter().map(|f| f.bytes).sum();
    let mut candidates: Vec<&LogFile> = files.iter().filter(|f| !f.error && !f.protected).collect();
    candidates.sort_by_key(|f| (f.started, f.name.clone()));
    let kept_evidence = files.iter().filter(|f| f.error || f.protected).count();
    let mut remaining = files.len();
    let keep = keep.min(files.len());
    let mut delete = Vec::new();
    for file in candidates {
        if total <= cap && remaining <= keep {
            break;
        }
        total -= file.bytes;
        remaining -= 1;
        delete.push(file.name.clone());
    }
    Retention { delete, over_cap_by_errors: total > cap, kept_evidence }
}

// ---------- per-session budget ----------
#[derive(Debug, PartialEq, Eq)]
pub enum Admit {
    Write,
    /// Budget just ran out: the caller must write a `rate_change` record next.
    SwitchCoarse,
    /// Coarse mode drops this record; it is counted in `session_end.skipped_records`.
    Skip,
}

pub struct SessionBudget {
    cap: u64,
    written: u64,
    coarse: bool,
    skipped: u64,
    heartbeat_count: u64,
}

impl SessionBudget {
    pub fn new(cap: u64) -> Self {
        Self { cap, written: 0, coarse: false, skipped: 0, heartbeat_count: 0 }
    }
    pub fn coarse(&self) -> bool {
        self.coarse
    }
    pub fn skipped(&self) -> u64 {
        self.skipped
    }
    /// Decides for one record of `kind` and `bytes` length. In coarse mode only events, stalls,
    /// terminal records and every tenth heartbeat are kept.
    pub fn admit(&mut self, kind: &str, bytes: u64) -> Admit {
        if !self.coarse && self.written + bytes > self.cap {
            self.coarse = true;
            return Admit::SwitchCoarse;
        }
        if self.coarse {
            let keep = match kind {
                "event" | "stall" | "rate_change" | "log_dropped" | "session_begin" | "stop" | "session_end" | "truncated" => true,
                // Voice instrumentation is the diagnostic channel: one bounded record per second,
                // kept like events so a long session still proves where the audio went.
                "voice" | "status_note" => true,
                "heartbeat" => {
                    self.heartbeat_count += 1;
                    self.heartbeat_count.is_multiple_of(10)
                }
                _ => false,
            };
            if !keep {
                self.skipped += 1;
                return Admit::Skip;
            }
        }
        self.written += bytes;
        Admit::Write
    }
}

// ---------- non-blocking writer ----------
enum Msg {
    Line(String),
    End,
}

/// Producer side (the audio loop) and a writer thread. `record` never blocks: when the queue is
/// full the record is dropped, counted, and a `log_dropped` record is written at the next success.
pub struct SessionLog {
    seq: u64,
    start: Instant,
    tid: u64,
    tx: Option<SyncSender<Msg>>,
    thread: Option<JoinHandle<()>>,
    pending_dropped: u64,
    budget: SessionBudget,
    write_failures: Arc<AtomicU64>,
    ended: bool,
}

impl SessionLog {
    pub fn open(path: &Path, tid: u64) -> io::Result<Self> {
        let file = std::fs::OpenOptions::new().create_new(true).append(true).open(path)?;
        Ok(Self::with_writer(file, tid, SESSION_CAP_BYTES))
    }

    pub fn with_writer<W: Write + Send + 'static>(writer: W, tid: u64, cap: u64) -> Self {
        let (tx, rx) = mpsc::sync_channel::<Msg>(QUEUE_CAPACITY);
        let failures = Arc::new(AtomicU64::new(0));
        let failures_w = failures.clone();
        let thread = thread::Builder::new()
            .name("session-log".into())
            .spawn(move || writer_loop(writer, rx, failures_w))
            .ok();
        Self {
            seq: 0,
            start: Instant::now(),
            tid,
            tx: Some(tx),
            thread,
            pending_dropped: 0,
            budget: SessionBudget::new(cap),
            write_failures: failures,
            ended: false,
        }
    }

    fn now_ns(&self) -> u64 {
        self.start.elapsed().as_nanos().min(u64::MAX as u128) as u64
    }

    /// Builds and queues one record. Returns false when the record was dropped or skipped.
    /// Sequence numbers are assigned at send time, so they stay strictly increasing even when
    /// a note (`rate_change`, `log_dropped`) is emitted first.
    pub fn record(&mut self, kind: &str, fill: impl Fn(Record) -> Record) -> bool {
        if self.ended {
            return false;
        }
        let t_ns = self.now_ns();
        let size = fill(Record::new(kind, self.seq + 1, t_ns, self.tid)).finish().len() as u64;
        match self.budget.admit(kind, size) {
            Admit::Skip => return false,
            Admit::SwitchCoarse => {
                self.emit_pending_drops(t_ns);
                self.emit("rate_change", t_ns, &|r: Record| {
                    r.u("per_s", 1).s("reason", "session size cap reached; coarser records from now")
                });
            }
            Admit::Write => self.emit_pending_drops(t_ns),
        }
        let sent = self.emit(kind, t_ns, &fill);
        if is_terminal(kind) {
            self.ended = true;
        }
        sent
    }

    fn emit_pending_drops(&mut self, t_ns: u64) {
        if self.pending_dropped > 0 {
            let count = self.pending_dropped;
            if self.emit("log_dropped", t_ns, &|r: Record| r.u("count", count)) {
                self.pending_dropped = 0;
            }
        }
    }

    fn emit(&mut self, kind: &str, t_ns: u64, fill: &dyn Fn(Record) -> Record) -> bool {
        let Some(tx) = &self.tx else { return false };
        let line = fill(Record::new(kind, self.seq + 1, t_ns, self.tid)).finish();
        match tx.try_send(Msg::Line(line)) {
            Ok(()) => {
                self.seq += 1;
                true
            }
            Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {
                self.pending_dropped += 1;
                false
            }
        }
    }

    /// Writes that failed in the writer thread (disk full etc.). Logged once by the owner, never fatal.
    pub fn write_failures(&self) -> u64 {
        self.write_failures.load(Ordering::Relaxed)
    }

    pub fn skipped_records(&self) -> u64 {
        self.budget.skipped()
    }
}

impl Drop for SessionLog {
    fn drop(&mut self) {
        if let Some(tx) = self.tx.take() {
            // This can run on the audio thread (a session that ends inside the loop), so the end
            // marker is offered with a bounded try and then the sender is simply dropped: a closed
            // channel ends the writer thread anyway.
            for _ in 0..20 {
                match tx.try_send(Msg::End) {
                    Ok(()) | Err(TrySendError::Disconnected(_)) => break,
                    Err(TrySendError::Full(_)) => thread::sleep(Duration::from_millis(5)),
                }
            }
        }
        if let Some(handle) = self.thread.take() {
            // A writer stuck on a stalled disk must not hold the caller: it is waited for briefly and
            // then left to finish on its own (the process exit flushes the file).
            let deadline = Instant::now() + Duration::from_millis(500);
            while !handle.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(5));
            }
            if handle.is_finished() {
                let _ = handle.join();
            }
        }
    }
}

fn writer_loop<W: Write>(mut writer: W, rx: mpsc::Receiver<Msg>, failures: Arc<AtomicU64>) {
    let mut last_flush = Instant::now();
    let mut dirty = false;
    loop {
        match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(Msg::Line(line)) => {
                let terminal = line.contains("\"type\":\"stop\"")
                    || line.contains("\"type\":\"session_end\"")
                    || line.contains("\"type\":\"truncated\"");
                if writer.write_all(line.as_bytes()).is_err() {
                    failures.fetch_add(1, Ordering::Relaxed);
                } else {
                    dirty = true;
                }
                if terminal {
                    let _ = writer.flush();
                    dirty = false;
                    last_flush = Instant::now();
                }
            }
            Ok(Msg::End) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                let _ = writer.flush();
                return;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if dirty && last_flush.elapsed() >= FLUSH_EVERY {
            if writer.flush().is_err() {
                failures.fetch_add(1, Ordering::Relaxed);
            }
            dirty = false;
            last_flush = Instant::now();
        }
    }
}

// ---------- JSON Schema text (generated; docs/log-schema.json must match) ----------
pub fn json_schema() -> String {
    let mut out = String::from("{\n  \"$schema\": \"https://json-schema.org/draft/2020-12/schema\",\n");
    out.push_str(&format!("  \"title\": \"Clear Mic session log record, schema version {SCHEMA_VERSION}\",\n"));
    out.push_str("  \"description\": \"One record per line. Unknown fields are an error. See docs/log-schema.md.\",\n");
    out.push_str("  \"oneOf\": [\n");
    for (n, def) in KINDS.iter().enumerate() {
        out.push_str("    {\n      \"type\": \"object\",\n      \"additionalProperties\": false,\n      \"required\": [");
        let mut names: Vec<&str> = COMMON.iter().map(|(k, _)| *k).collect();
        names.extend(def.fields.iter().map(|(k, _)| *k));
        out.push_str(&names.iter().map(|k| format!("\"{k}\"")).collect::<Vec<_>>().join(", "));
        out.push_str("],\n      \"properties\": {\n");
        let mut props: Vec<String> = Vec::new();
        for (key, ty) in COMMON.iter().chain(def.fields.iter()) {
            let json_type = match ty {
                Ty::U | Ty::I => "integer",
                Ty::B => "boolean",
                Ty::S => "string",
            };
            let extra = if *key == "type" {
                format!(", \"const\": \"{}\"", def.name)
            } else if *key == "v" {
                format!(", \"const\": {SCHEMA_VERSION}")
            } else {
                String::new()
            };
            props.push(format!("        \"{key}\": {{\"type\": \"{json_type}\"{extra}}}"));
        }
        out.push_str(&props.join(",\n"));
        out.push_str("\n      }\n    }");
        out.push_str(if n + 1 == KINDS.len() { "\n" } else { ",\n" });
    }
    out.push_str("  ]\n}\n");
    out
}

// ---------- replay buffer for tests and the analyzer ----------
/// Keeps the newest `cap` items; used by the analyzer tests to check "last N" logic.
pub struct Tail<T> {
    cap: usize,
    items: VecDeque<T>,
}

impl<T> Tail<T> {
    pub fn new(cap: usize) -> Self {
        Self { cap, items: VecDeque::with_capacity(cap) }
    }
    pub fn push(&mut self, item: T) {
        if self.items.len() == self.cap {
            self.items.pop_front();
        }
        self.items.push_back(item);
    }
    pub fn items(&self) -> Vec<&T> {
        self.items.iter().collect()
    }
}

#[cfg(test)]
mod tests {
    /// Mirrors the exact record shapes the Windows app writes (bin/win/jsonlog.rs).
    #[test]
    fn app_record_shapes_are_valid_and_summarize() {
        let path = std::env::temp_dir().join(format!("cm-app-shapes-{}.jsonl", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut log = SessionLog::open(&path, 1).unwrap();
        log.record("session_begin", |r| r.u("utc_ms", 1).s("build", "b").s("commit", "").s("exe_sha256", "").s("model_sha256", "").s("flags", "f").s("config", "c").s("system", "windows"));
        log.record("heartbeat", |r| r.u("frames", 1).u("cap_now", 1).u("cap_max", 1).u("render_bytes", 1).u("render_pkts", 1).i("ppm", -5).u("cpu_audio_us", 0).u("delay_samples", 0).u("pf_delta", 0).u("handles", 0).u("threads", 0).u("ws_bytes", 0).u("skips", 0).u("resets", 0).s("fg", ""));
        log.record("stall", |r| r.u("frame", 1).u("wall_us", 25000).u("total_us", 25000).u("model_us", 1).u("clock_us", 1).u("render_us", 1).u("requeue_us", 1).u("cap_before", 1).u("cap_after", 0).u("rq_pkts", 0).u("thread_dt_us", 0).u("pf_delta", 0).u("timer_100ns", 0).s("fg", ""));
        log.record("stop", |r| r.u("code", 0).s("text", "Stopped by the member").s("stage", "none").b("first_error", false).b("teardown_error", false).u("frames", 1).u("resets", 0).u("skips", 0).s("restart", "none"));
        log.record("session_end", |r| r.u("frames", 1).u("duration_ms", 1).s("outcome", "stopped").u("skipped_records", 0));
        drop(log);
        let text = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert!(read_session(&text).is_ok());
        assert!(crate::log_analyze::summarize(&text).is_ok());
        assert!(!file_is_error(&text));
    }

    #[test]
    fn error_file_detection() {
        assert!(file_is_error("{\"type\":\"frame\"}\n"));
        assert!(!file_is_error("{\"type\":\"stop\",\"code\":0,\"text\":\"x\"}\n"));
        assert!(file_is_error("{\"type\":\"stop\",\"code\":12,\"text\":\"x\"}\n"));
        assert!(!file_is_error("{\"type\":\"session_end\",\"frames\":1}\n"));
        assert!(file_is_error("{\"type\":\"truncated\",\"reason\":\"x\"}\n"));
    }

    use super::*;

    fn sample_line(seq: u64) -> String {
        Record::new("heartbeat", seq, seq * 1000, 7)
            .u("frames", seq * 100)
            .u("cap_now", 1)
            .u("cap_max", 2)
            .u("render_bytes", 0)
            .u("render_pkts", 0)
            .i("ppm", -12)
            .u("cpu_audio_us", 0)
            .u("delay_samples", 0)
            .u("pf_delta", 0)
            .u("handles", 10)
            .u("threads", 5)
            .u("ws_bytes", 1)
            .u("skips", 0)
            .u("resets", 0)
            .s("fg", "explorer.exe")
            .finish()
    }

    #[test]
    fn crc32_matches_standard_check_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn written_line_validates_and_round_trips_fields() {
        let line = sample_line(3);
        let parsed = validate_line(&line).unwrap();
        assert_eq!(parsed.kind, "heartbeat");
        assert_eq!(parsed.seq, 3);
        assert_eq!(parsed.u("frames"), 300);
        assert_eq!(parsed.get("ppm"), Some(&Value::I(-12)));
        assert_eq!(parsed.text("fg"), "explorer.exe");
    }

    #[test]
    fn text_with_quotes_and_control_chars_is_escaped_and_read_back() {
        let line = Record::new("truncated", 1, 1, 1).s("reason", "a \"b\" \\ c\n,\"crc\":\"00000000\"").finish();
        let parsed = validate_line(&line).unwrap();
        assert_eq!(parsed.text("reason"), "a \"b\" \\ c\n,\"crc\":\"00000000\"");
    }

    #[test]
    fn any_changed_byte_breaks_the_checksum() {
        let line = sample_line(4).replace("\"frames\":400", "\"frames\":401");
        assert_eq!(validate_line(&line), Err(LineError::BadCrc));
    }

    #[test]
    fn unknown_kind_and_unknown_field_are_refused() {
        let unknown_kind = Record::new("gossip", 1, 1, 1).finish();
        assert!(matches!(validate_line(&unknown_kind), Err(LineError::UnknownKind(_))));
        let extra = Record::new("log_dropped", 1, 1, 1).u("count", 2).u("extra", 3).finish();
        assert_eq!(validate_line(&extra), Err(LineError::UnknownField("extra".into())));
    }

    #[test]
    fn missing_and_wrong_type_fields_are_refused() {
        let missing = Record::new("log_dropped", 1, 1, 1).finish();
        assert_eq!(validate_line(&missing), Err(LineError::MissingField("count".into())));
        let wrong = Record::new("log_dropped", 1, 1, 1).s("count", "2").finish();
        assert_eq!(validate_line(&wrong), Err(LineError::WrongType("count".into())));
    }

    #[test]
    fn other_schema_version_is_refused() {
        let line = sample_line(1).replacen("\"v\":2", "\"v\":1", 1);
        // The checksum covers the version, so re-sign the edited body.
        let body = line.strip_suffix('\n').unwrap();
        let marker = body.rfind(",\"crc\":\"").unwrap();
        let resigned = format!("{},\"crc\":\"{:08x}\"}}\n", &body[..marker], crc32(&body.as_bytes()[..marker]));
        assert_eq!(validate_line(&resigned), Err(LineError::BadVersion(1)));
    }

    #[test]
    fn torn_tail_is_detected_and_ignored_but_middle_corruption_fails() {
        let mut text = String::new();
        for seq in 1..=3 {
            text.push_str(&sample_line(seq));
        }
        let cut = &text[..text.len() - 10];
        let file = read_session(cut).unwrap();
        assert!(file.torn_tail);
        assert_eq!(file.records.len(), 2);
        assert!(!file.ended);

        let broken = text.replacen("\"frames\":200", "\"frames\":201", 1);
        assert!(read_session(&broken).unwrap_err().contains("line 2"));
    }

    #[test]
    fn sequence_and_time_must_not_go_backwards() {
        let text = format!("{}{}", sample_line(5), sample_line(4));
        assert!(read_session(&text).unwrap_err().contains("sequence"));
    }

    #[test]
    fn session_with_end_marker_reports_ended() {
        let text = format!(
            "{}{}",
            sample_line(1),
            Record::new("session_end", 2, 3000, 7).u("frames", 100).u("duration_ms", 1000).s("outcome", "user").u("skipped_records", 0).finish()
        );
        let file = read_session(&text).unwrap();
        assert!(file.ended);
        assert!(!file.torn_tail);
    }

    #[test]
    fn file_name_uses_utc_compact_form() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(11_017), (2000, 3, 1));
        // 2026-12-05 00:00:00 UTC = 1_796_428_800 seconds since the epoch (checked by hand: 20454 days to 2026-01-01, plus 338).
        let secs = 1_796_428_800u64;
        assert_eq!(session_file_name(secs, "ab12"), "session-20261205T000000Z-ab12.jsonl");
    }

    #[test]
    fn flight_recorder_keeps_the_last_sixty_seconds_and_never_grows() {
        let mut fr = FlightRecorder::new();
        let capacity_before = fr.buf.capacity();
        for n in 0..(FLIGHT_CAPACITY as u64 + 500) {
            fr.push(FrameSample { t_ns: n * 10_000_000, frame: n, ..Default::default() });
        }
        assert_eq!(fr.len(), FLIGHT_CAPACITY);
        assert_eq!(fr.buf.capacity(), capacity_before);
        let snap = fr.snapshot();
        assert_eq!(snap.first().unwrap().frame, 500);
        assert_eq!(snap.last().unwrap().frame, FLIGHT_CAPACITY as u64 + 499);
        let last_second = fr.window(snap.last().unwrap().t_ns, 1_000_000_000);
        assert_eq!(last_second.len(), 101);
    }

    #[test]
    fn retention_deletes_oldest_non_error_first_and_keeps_errors() {
        let files = vec![
            LogFile { name: "session-a.jsonl".into(), bytes: 40, error: false, protected: false, started: 1 },
            LogFile { name: "errors/error-b.jsonl".into(), bytes: 40, error: true, protected: true, started: 2 },
            LogFile { name: "session-c.jsonl".into(), bytes: 40, error: false, protected: false, started: 3 },
            LogFile { name: "session-d.jsonl".into(), bytes: 40, error: false, protected: false, started: 4 },
        ];
        // Total 160 against a cap of 120: deleting the oldest non-error file (40) is enough.
        let plan = plan_retention(&files, 120);
        assert_eq!(plan.delete, vec!["session-a.jsonl".to_string()]);
        assert!(!plan.over_cap_by_errors);
        let two = plan_retention(&files, 100);
        assert_eq!(two.delete, vec!["session-a.jsonl".to_string(), "session-c.jsonl".to_string()]);
        let tight = plan_retention(&files, 10);
        assert!(tight.delete.iter().all(|n| !n.starts_with("errors/")));
        assert_eq!(tight.delete.len(), 3);
        let errors_only = vec![LogFile { name: "errors/error-x.jsonl".into(), bytes: 500, error: true, protected: true, started: 1 }];
        let plan = plan_retention(&errors_only, 100);
        assert!(plan.delete.is_empty());
        assert!(plan.over_cap_by_errors);
        assert_eq!(plan.kept_evidence, 1);
    }

    #[test]
    fn retention_keeps_every_session_until_the_folder_passes_the_cap() {
        // Thirty small sessions, one of them with a stop code, far under the byte cap: nothing goes.
        let mut files: Vec<LogFile> = (0..30)
            .map(|n| LogFile {
                name: format!("session-{n:02}.jsonl"),
                bytes: 10,
                error: false,
                protected: n == 3,
                started: n as u64,
            })
            .collect();
        let plan = plan_retention(&files, 100 * 1024 * 1024);
        assert!(plan.delete.is_empty(), "no count limit: a small history is kept whole");

        // Over the cap, the oldest deletable files go first and the evidence stays.
        files[5].error = true;
        files[5].protected = true;
        let plan = plan_retention(&files, 100);
        assert_eq!(plan.delete.len(), 20);
        assert!(plan.delete.contains(&"session-00.jsonl".to_string()));
        assert!(plan.delete.iter().all(|n| n != "session-03.jsonl" && n != "session-05.jsonl"));
        assert_eq!(plan.kept_evidence, 2);
    }

    #[test]
    fn a_session_that_recorded_trouble_is_marked_kept() {
        assert_eq!(keep_marker("session-x.jsonl"), "session-x.jsonl.keep");
        assert!(is_keep_marker("session-x.jsonl.keep"));
        assert!(!is_keep_marker("session-x.jsonl"));
        assert_eq!(marker_target("session-x.jsonl.keep"), Some("session-x.jsonl"));
        assert_eq!(marker_target("session-x.jsonl"), None);
    }

    #[test]
    fn session_budget_switches_to_coarse_and_keeps_terminal_records() {
        let mut b = SessionBudget::new(100);
        assert_eq!(b.admit("frame", 60), Admit::Write);
        assert_eq!(b.admit("frame", 60), Admit::SwitchCoarse);
        assert!(b.coarse());
        assert_eq!(b.admit("frame", 10), Admit::Skip);
        assert_eq!(b.admit("stop", 10), Admit::Write);
        assert_eq!(b.skipped(), 1);
    }

    #[test]
    fn dropping_the_log_never_waits_for_a_stalled_writer() {
        struct Stalled(std::sync::Arc<std::sync::atomic::AtomicBool>);
        impl Write for Stalled {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                while self.0.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(5));
                }
                Ok(buf.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let gate = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let log = SessionLog::with_writer(Stalled(gate.clone()), 1, SESSION_CAP_BYTES);
        let started = Instant::now();
        drop(log);
        assert!(started.elapsed() < Duration::from_secs(2), "drop must not wait for a stalled writer");
        gate.store(false, Ordering::Relaxed);
    }

    #[test]
    fn writer_never_blocks_the_producer_when_the_disk_stalls() {
        struct Stalled(Arc<std::sync::atomic::AtomicBool>);
        impl Write for Stalled {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                while self.0.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(5));
                }
                Ok(buf.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let stalled = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let mut log = SessionLog::with_writer(Stalled(stalled.clone()), 1, SESSION_CAP_BYTES);
        let begin = Instant::now();
        let mut dropped = 0;
        for n in 0..10_000u64 {
            if !log.record("event", |r| r.u("code", 1).i("value", n as i64).s("text", "x")) {
                dropped += 1;
            }
        }
        // Five seconds of blocked disk must not slow the producer at all.
        assert!(begin.elapsed() < Duration::from_millis(500), "producer took {:?}", begin.elapsed());
        assert!(dropped > 0);
        stalled.store(false, Ordering::Relaxed);
        log.record("stop", |r| r.u("code", 0).s("text", "done").s("stage", "none").b("first_error", false).b("teardown_error", false).u("frames", 0).u("resets", 0).u("skips", 0).s("restart", "none"));
        drop(log);
    }

    #[test]
    fn writer_round_trip_is_valid_and_reports_drops() {
        let dir = std::env::temp_dir().join(format!("cm-session-log-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("session-test.jsonl");
        {
            let mut log = SessionLog::open(&path, 9).unwrap();
            log.record("session_begin", |r| r.u("utc_ms", 1).s("build", "t").s("commit", "c").s("exe_sha256", "0").s("model_sha256", "0").s("flags", "").s("config", "").s("system", ""));
            for n in 0..50u64 {
                log.record("event", |r| r.u("code", 2).i("value", n as i64).s("text", "device"));
            }
            log.record("session_end", |r| r.u("frames", 50).u("duration_ms", 9).s("outcome", "user").u("skipped_records", 0));
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let file = read_session(&text).unwrap();
        assert!(file.ended);
        assert_eq!(file.records.len(), 52);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Run once with `cargo test --lib regenerate_schema_document -- --ignored` after changing KINDS.
    #[test]
    #[ignore]
    fn regenerate_schema_document() {
        std::fs::write(concat!(env!("CARGO_MANIFEST_DIR"), "/../docs/log-schema.json"), json_schema()).unwrap();
    }

    #[test]
    fn schema_document_is_current() {
        let on_disk = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../docs/log-schema.json"));
        let current = json_schema();
        assert!(on_disk.ok().map(|t|t.replace("\r\n","\n")).as_deref() == Some(current.as_str()), "docs/log-schema.json is out of date; run the ignored test regenerate_schema_document");
    }

    #[test]
    fn every_kind_is_documented() {
        let doc = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../docs/log-schema.md")).unwrap();
        for def in KINDS {
            assert!(doc.contains(&format!("`{}`", def.name)), "kind {} missing from docs", def.name);
            for (field, _) in def.fields {
                assert!(doc.contains(&format!("`{field}`")), "field {field} of {} missing from docs", def.name);
            }
        }
        for (_, name) in EVENT_CODES {
            assert!(doc.contains(name), "event {name} missing from docs");
        }
    }
}
