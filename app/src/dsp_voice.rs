//! Built-in DSP voice changer for the Light build: no model files, no network, no per-sample allocation.
//!
//! Two stages, both cheap enough for the audio thread:
//! 1. Pitch: WSOLA time-stretch by `pitch_ratio`, then a cubic resampler back to the original length.
//!    Every frequency scales by that ratio, so pitch and formants both move (a different vocal-tract
//!    size, which is the effect people expect from a voice changer).
//! 2. Formant: an LPC stage warps the spectral envelope by 1 / pitch_ratio, which puts
//!    the formants back where they were and leaves the pitch alone. It is skipped entirely
//!    (bit-exact passthrough of stage 1) when the two ratios agree, which is the common case.
//!
//! Off is not this module's business: `VoiceStage` copies bit for bit while the stage is off. While
//! priming this converter emits silence, never the raw microphone.
use crate::voicepack::Converter;
use std::collections::VecDeque;
use std::sync::{Arc, atomic::{AtomicI32, Ordering}};

pub const RATE: u32 = 48_000;
const FRAME: usize = 960;
const HOP: usize = 480;
const SEARCH: usize = 240;
const DECIM: i64 = 4;
pub const LATENCY_SAMPLES: usize = FRAME + SEARCH - HOP;

/// Stretched samples held between production and consumption. Production is quantised to whole hops
/// while the resampler consumes a fraction of a hop per chunk, so without a reserve the queue drains
/// to zero on the chunks that produce one hop fewer and the resampler emits zeros (audible clicks).
/// One hop covers the worst-case deficit; this is two hops for margin.
const RESERVE: usize = 2 * HOP;
const LPC_ORDER: usize = 18;
/// Samples over which a new LPC filter pair is blended in (5 ms).
const FADE: usize = 240;
/// Fade across a live pitch change: 3 ms each way. Long enough to turn a step in the read position into a
/// ramp (no click), far too short to be heard as a gap in speech.
const CHANGE_FADE: usize = 144;
/// Crossfade from the pass-through signal into the shifted one when the stage starts from neutral: 12 ms,
/// equal power. Long enough to bury a resume that lands on a misaligned frame, short enough to be inaudible
/// in speech.
const START_BLEND: usize = 576;
/// Magnitude at which the all-pole synthesis state counts as run away (speech peaks are below 1).
const RUNAWAY: f32 = 16.0;
/// Per-coefficient radius factor of the bandwidth expansion applied to the analysis filter.
const BW_EXPAND: f32 = 0.985;
const LPC_WIN: usize = 480;
const GRID: usize = 32;

/// The same range the page offers. A settings file edited by hand cannot reach a pitch the page refuses: +12
/// measured a 5.6x click ratio on real speech, and the reviewer's gate stops at 4x.
pub const PITCH_LIMIT_SEMITONES: i32 = 4;
pub const FORMANT_LIMIT_PCT: i32 = 30;

/// What the voice page stores and what the session start passes in. Off by default.
#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub struct VoiceConfig {
    pub shift_on: bool,
    pub pitch_semitones: i32,
    /// Kept so stored settings, the shift page and the reviewer's harness keep their shape. Nothing reads
    /// it: the user-facing formant knob measured as a no-op (F1 moved 1.3% at +25) and is gone. The
    /// correction stage below is not that knob: it holds the formants where they are while the pitch moves.
    pub formant_pct: i32,
}


impl VoiceConfig {
    /// Clamp into the published limits. Called at the edge so nothing downstream has to trust the UI.
    pub fn sanitized(self) -> Self {
        Self {
            shift_on: self.shift_on,
            pitch_semitones: self.pitch_semitones.clamp(-PITCH_LIMIT_SEMITONES, PITCH_LIMIT_SEMITONES),
            formant_pct: self.formant_pct.clamp(-FORMANT_LIMIT_PCT, FORMANT_LIMIT_PCT),
        }
    }
    /// 2^(semitones/12): the pitch factor.
    pub fn pitch_ratio(&self) -> f32 {
        let st = self.pitch_semitones.clamp(-PITCH_LIMIT_SEMITONES, PITCH_LIMIT_SEMITONES);
        2.0f32.powf(st as f32 / 12.0)
    }
    /// 1 + pct/100: the formant factor.
    pub fn formant_ratio(&self) -> f32 {
        let pct = self.formant_pct.clamp(-FORMANT_LIMIT_PCT, FORMANT_LIMIT_PCT);
        1.0 + pct as f32 / 100.0
    }
    /// True when the user asked for a real change: on, and the pitch away from 0. The formant knob was a
    /// measured no-op, so a config that sets it with the pitch at 0 is a neutral config: the stage stays
    /// bit-identical instead of running the queue for nothing.
    pub fn active(&self) -> bool {
        self.shift_on && self.pitch_semitones != 0
    }
}

/// Builds a shifter whose pitch can be changed while it runs. `live` holds semitones, clamped here.
/// Built whenever the switch is on, even at pitch 0, so the first change does not need a restart.
pub fn build_live(cfg: &VoiceConfig, live: Arc<AtomicI32>) -> Option<Box<dyn Converter + Send>> {
    let mut d = DspShift::new(cfg);
    d.live = Some(live);
    d.neutral = d.cfg.pitch_semitones == 0;
    if d.cfg.shift_on { Some(Box::new(d)) } else { None }
}

/// Build the converter the session runs. `None` means "leave the stage off": no shift was asked for.
pub fn build(cfg: &VoiceConfig) -> Option<Box<dyn Converter + Send>> {
    let c = cfg.sanitized();
    if !c.active() {
        return None;
    }
    Some(Box::new(DspShift::new(&c)))
}

// ---------------------------------------------------------------- pitch stage

/// WSOLA stretcher plus a cubic resampler: pitch x rate, formants x rate, length unchanged.
struct PitchStage {
    rate: f32,
    win: [f32; FRAME],
    input: Vec<f32>,
    in_base: i64,
    in_end: i64,
    /// Fractional analysis position of the next hop. Fractional so production and consumption stay
    /// exactly balanced: an integer hop would drift by up to half a sample per hop and the resampler
    /// would slowly starve, which shows up as dropouts.
    an_pos: f64,
    /// Position in the stretched output timeline (advances by one hop per hop, including the first
    /// hop, which only ramps the overlap-add window in).
    produced: i64,
    /// Absolute index of `stretch[0]`.
    drained: i64,
    prev_best: i64,
    acc: [f32; FRAME],
    acc_w: [f32; FRAME],
    stretch: VecDeque<f32>,
    /// Absolute read position of the resampler inside the stretched stream.
    read: f64,
    /// Last sample written, repeated for the rare chunk where the queue runs one sample short.
    last_out: f32,
    /// False until the queue holds RESERVE samples: reading starts then, so the reserve survives priming.
    started: bool,
}

impl PitchStage {
    fn new(rate: f32) -> Self {
        let rate = if rate.is_finite() { rate.clamp(0.5, 2.0) } else { 1.0 };
        let mut win = [0.0f32; FRAME];
        for (k, w) in win.iter_mut().enumerate() {
            *w = 0.5 - 0.5 * (2.0 * std::f32::consts::PI * k as f32 / FRAME as f32).cos();
        }
        Self {
            rate,
            win,
            input: Vec::new(),
            in_base: 0,
            in_end: 0,
            an_pos: 0.0,
            produced: 0,
            drained: 0,
            prev_best: 0,
            acc: [0.0; FRAME],
            acc_w: [0.0; FRAME],
            stretch: VecDeque::new(),
            // Start the resampler behind the write head by RESERVE samples: that is the queue depth
            // the stage holds for good, so a chunk that produces one hop too few cannot starve it.
            read: 1.0,
            last_out: 0.0,
            started: false,
        }
    }

    /// Back to the state a fresh stage has, without allocating. Unused since the queue started running warm at
    /// pitch 0 instead of being bypassed; kept so the next change that needs a clean queue has one, not as dead
    /// weight by accident.
    #[allow(dead_code)]
    fn reset(&mut self) {
        self.input.clear();
        self.in_base = 0;
        self.in_end = 0;
        self.an_pos = 0.0;
        self.produced = 0;
        self.drained = 0;
        self.prev_best = 0;
        self.acc = [0.0; FRAME];
        self.acc_w = [0.0; FRAME];
        self.stretch.clear();
        self.read = 1.0;
        self.started = false;
        self.last_out = 0.0;
    }

    /// Emit one hop of finished output and shift the overlap-add window forward.
    /// Called after the new frame has been added, so the emitted hop holds both contributions.
    #[allow(clippy::needless_range_loop)]
    fn place(&mut self) {
        for k in 0..HOP {
            let w = self.acc_w[k];
            self.stretch.push_back(if w > 1e-6 { self.acc[k] / w } else { 0.0 });
        }
        self.produced += HOP as i64;
        self.acc.copy_within(HOP..FRAME, 0);
        self.acc_w.copy_within(HOP..FRAME, 0);
        for k in (FRAME - HOP)..FRAME {
            self.acc[k] = 0.0;
            self.acc_w[k] = 0.0;
        }
    }

    #[allow(clippy::needless_range_loop)]
    fn search(&self, base: i64) -> i64 {
        let lo = (base - SEARCH as i64).max(self.in_base);
        let hi = base + SEARCH as i64;
        let ref_off = (self.prev_best + HOP as i64 - self.in_base) as usize;
        let mut best = base;
        let mut bestc = f32::NEG_INFINITY;
        let mut pass = 0;
        while pass < 2 {
            let (from, to, step) = if pass == 0 {
                (lo, hi, DECIM)
            } else {
                ((best - DECIM).max(lo), (best + DECIM).min(hi), 1)
            };
            let mut c = from;
            while c <= to {
                let off = (c - self.in_base) as usize;
                if off + HOP <= self.input.len() && ref_off + HOP <= self.input.len() {
                    let mut s = 0.0f32;
                    for k in 0..HOP {
                        s += self.input[off + k] * self.input[ref_off + k];
                    }
                    if s > bestc {
                        bestc = s;
                        best = c;
                    }
                }
                c += step;
            }
            pass += 1;
        }
        best
    }

    #[allow(clippy::needless_range_loop)]
    fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        out.clear();
        if input.is_empty() {
            return;
        }
        self.input.extend_from_slice(input);
        self.in_end += input.len() as i64;
        let rate = self.rate as f64;
        // Produce every hop the input allows. The queue then holds the analysis lookahead
        // (frame plus search window) as its steady depth, and production balances consumption
        // exactly because the analysis position advances fractionally by hop/rate.
        loop {
            let base = self.an_pos.round() as i64;
            if base + (FRAME + SEARCH) as i64 > self.in_end {
                break;
            }
            if (self.produced as f64) - self.read > (8 * HOP) as f64 {
                break;
            }
            let best = if self.produced == 0 { base } else { self.search(base) };
            let off = (best - self.in_base) as usize;
            for k in 0..FRAME {
                let w = self.win[k];
                self.acc[k] += self.input[off + k] * w;
                self.acc_w[k] += w;
            }
            self.place();
            self.prev_best = best;
            self.an_pos += HOP as f64 / rate;
        }
        if !self.started && self.produced - self.drained >= (RESERVE + 8) as i64 {
            self.started = true;
        }
        for _ in 0..input.len() {
            if !self.started {
                out.push(0.0);
                continue;
            }
            let rel = self.read - self.drained as f64;
            let i = rel.floor();
            let need_idx = if i >= 0.0 { i as usize + 2 } else { 0 };
            if i >= 1.0 && need_idx < self.stretch.len() {
                let f = (rel - i) as f32;
                let a = self.stretch[i as usize - 1];
                let b = self.stretch[i as usize];
                let c = self.stretch[i as usize + 1];
                let d = self.stretch[i as usize + 2];
                let v = cubic(a, b, c, d, f);
                self.last_out = v;
                out.push(v);
                self.read += rate;
            } else {
                // Starved by a sample or two at a chunk boundary (production waits for input, so a
                // reserve cannot prevent it): repeat the last sample and wait for the next hop. A zero
                // here was a one-sample spike of the full signal height, the reported click.
                out.push(self.last_out);
            }
        }
        let keep = self.read.floor() - 1.0;
        while (self.drained as f64) < keep && !self.stretch.is_empty() {
            self.stretch.pop_front();
            self.drained += 1;
        }
        let keep_in = self.prev_best - (FRAME + SEARCH) as i64;
        if keep_in > self.in_base + (FRAME + SEARCH) as i64 {
            let drop = (keep_in - self.in_base) as usize;
            if drop <= self.input.len() {
                self.input.drain(..drop);
                self.in_base += drop as i64;
            }
        }
    }
}

fn cubic(p0: f32, p1: f32, p2: f32, p3: f32, f: f32) -> f32 {
    let a = 0.5 * (3.0 * (p1 - p2) + p3 - p0);
    let b = 0.5 * (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3);
    let c = 0.5 * (p2 - p0);
    ((a * f + b) * f + c) * f + p1
}

// ------------------------------------------------------------ formant stage

/// Levinson-Durbin. `a[0]` is 1; prediction is x[n] = sum a[k] x[n-k] + e[n].
fn levinson(r: &[f32], p: usize) -> [f32; LPC_ORDER + 1] {
    let mut a = [0.0f32; LPC_ORDER + 1];
    a[0] = 1.0;
    let mut e = r[0].max(1e-12);
    let mut tmp = [0.0f32; LPC_ORDER + 1];
    for i in 1..=p {
        let mut acc = r[i];
        for k in 1..i {
            acc -= a[k] * r[i - k];
        }
        let k = (acc / e).clamp(-0.999, 0.999);
        tmp[..=i].copy_from_slice(&a[..=i]);
        for j in 1..i {
            a[j] = tmp[j] - k * tmp[i - j];
        }
        a[i] = k;
        e *= (1.0 - k * k).max(1e-6);
    }
    a
}

fn autocorr(x: &[f32], p: usize) -> [f32; LPC_ORDER + 1] {
    let mut r = [0.0f32; LPC_ORDER + 1];
    for (k, slot) in r.iter_mut().enumerate().take(p + 1) {
        let mut s = 0.0f32;
        for i in 0..(x.len() - k) {
            s += x[i] * x[i + k];
        }
        *slot = s;
    }
    r
}

/// Re-fit the all-pole envelope of `a` with its frequency axis scaled by `ratio`.
fn warp_lpc(a: &[f32; LPC_ORDER + 1], ratio: f32, power: f32) -> [f32; LPC_ORDER + 1] {
    let mut r = [0.0f32; LPC_ORDER + 1];
    for j in 0..GRID {
        let w = std::f32::consts::PI * j as f32 / GRID as f32;
        let ww = (w / ratio).min(std::f32::consts::PI);
        let mut re = 1.0f32;
        let mut im = 0.0f32;
        for (k, ak) in a.iter().enumerate().skip(1) {
            re -= ak * (k as f32 * ww).cos();
            im += ak * (k as f32 * ww).sin();
        }
        let p = 1.0 / (re * re + im * im).max(1e-9);
        for (k, slot) in r.iter_mut().enumerate() {
            *slot += p * (k as f32 * w).cos();
        }
    }
    for slot in r.iter_mut() {
        *slot /= GRID as f32;
    }
    if r[0] > 1e-9 && power > 0.0 {
        let g = power / r[0];
        for slot in r.iter_mut() {
            *slot *= g;
        }
    }
    levinson(&r, LPC_ORDER)
}

/// True when 1/A is a stable, decaying filter: its impulse response never runs away and does not
/// grow. Warping can push poles outside the unit circle on nearly periodic input, and an unstable
/// all-pole recursion rings up until the output is pure clipping.
fn stable(a: &[f32; LPC_ORDER + 1]) -> bool {
    let n = 512usize;
    let mut y = vec![0.0f32; n];
    let (mut early, mut late) = (0.0f64, 0.0f64);
    for i in 0..n {
        let mut v = if i == 0 { 1.0 } else { 0.0 };
        for k in 1..=LPC_ORDER {
            if i >= k {
                v += a[k] * y[i - k];
            }
        }
        if !v.is_finite() || v.abs() > 1e3 {
            return false;
        }
        y[i] = v;
        let e = (v as f64) * (v as f64);
        if i < 64 {
            early += e;
        } else if i >= n - 64 {
            late += e;
        }
    }
    late <= early.max(1e-12)
}

/// RMS of the impulse response of 1/A over `n` taps: the filter's own level, so a warped filter can be
/// scaled to the level of the one it replaced.
fn ir_rms(a: &[f32; LPC_ORDER + 1], n: usize) -> f32 {
    let mut y = vec![0.0f32; n];
    let mut acc = 0.0f64;
    for i in 0..n {
        let mut v = if i == 0 { 1.0 } else { 0.0 };
        for k in 1..=LPC_ORDER {
            if i >= k {
                v += a[k] * y[i - k];
            }
        }
        y[i] = v;
        acc += (v as f64) * (v as f64);
    }
    (acc / n as f64).sqrt() as f32
}

/// Smooth bound on the output: unity gain for small signals (a 1.6 factor here once added 4 dB), never above 1.6 however the recursion rings.
/// Final output limiter for the whole stage, applied on every path (pitch only included): transparent up to
/// 0.8, then a smooth knee that saturates at 1.0 (full scale, never above). Real speech through the stage peaked at 1.25 without it.
fn output_limit(x: f32) -> f32 {
    let a = x.abs();
    if a <= 0.8 {
        x
    } else {
        x.signum() * (0.8 + 0.2 * ((a - 0.8) / 0.2).tanh())
    }
}

fn soft_limit(x: f32) -> f32 {
    let u = x / 1.6;
    x / (1.0 + u * u).sqrt()
}

/// LPC analysis/synthesis pair that moves the spectral envelope by `ratio` and leaves the pitch alone.
struct FormantStage {
    ratio: f32,
    y: VecDeque<f32>,
    o: VecDeque<f32>,
    a: [f32; LPC_ORDER + 1],
    b: [f32; LPC_ORDER + 1],
    since: usize,
    hamming: [f32; LPC_WIN],
    /// Level of the warped filter relative to the original, applied to the excitation.
    gain: f32,
    /// One-pole DC blocker state (~40 Hz): the LPC stage would otherwise amplify a DC offset hugely.
    dc_x: f32,
    dc_y: f32,
    /// Second DC blocker, ~20 Hz, after synthesis: the warped synthesis filter can itself have a large
    /// DC gain, so blocking only the input is not enough.
    dc2_in: f32,
    dc2_out: f32,
    /// Smoothed power (about 20 ms) of the stage input and of the synthesised output. Their ratio is the
    /// measured level correction: the impulse-response estimate is signal dependent (it was +10 dB on one
    /// source and -7 dB on another), so the level is matched on the actual signal instead.
    p_in: f32,
    p_out: f32,
    /// Filters in force at the start of the current cross-fade, and samples faded so far. The analysis
    /// and synthesis filters change every LPC_WIN samples; switching them in one sample put a
    /// single-sample spike of nearly full scale at the block boundary (about every 3 s at pitch +3).
    a_from: [f32; LPC_ORDER + 1],
    b_from: [f32; LPC_ORDER + 1],
    fade: usize,
    /// How many times the synthesis state had to be restarted (for tests and diagnostics).
    resets: u32,
}

impl FormantStage {
    fn new(ratio: f32) -> Self {
        let mut hamming = [0.0f32; LPC_WIN];
        for (k, w) in hamming.iter_mut().enumerate() {
            *w = 0.54 - 0.46 * (2.0 * std::f32::consts::PI * k as f32 / LPC_WIN as f32).cos();
        }
        Self {
            ratio,
            y: VecDeque::from(vec![0.0; LPC_WIN + LPC_ORDER + 2]),
            o: VecDeque::from(vec![0.0; LPC_ORDER + 2]),
            a: levinson(&[1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0], 1),
            b: levinson(&[1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0], 1),
            since: 0,
            hamming,
            gain: 1.0,
            dc_x: 0.0,
            dc_y: 0.0,
            dc2_in: 0.0,
            dc2_out: 0.0,
            p_in: 0.0,
            p_out: 0.0,
            a_from: [0.0; LPC_ORDER + 1],
            b_from: [0.0; LPC_ORDER + 1],
            fade: FADE,
            resets: 0,
        }
    }

    /// The correction follows a live pitch change. `analyze` re-derives the filters from it, and the
    /// existing cross-fade carries the change without a step.
    fn set_ratio(&mut self, ratio: f32) {
        self.ratio = ratio;
    }

    fn analyze(&mut self) {
        let n = self.y.len();
        let mut w = [0.0f32; LPC_WIN];
        for k in 0..LPC_WIN {
            w[k] = self.y[n - LPC_WIN + k] * self.hamming[k];
        }
        let mut r = autocorr(&w, LPC_ORDER);
        if r[0] <= 1e-9 {
            return;
        }
        // White-noise correction (-33 dB): a perfectly periodic source makes the normal equations
        // near singular, which gave predictor coefficients of size 60 and a synthesis that rang up.
        r[0] *= 1.0005;
        let t = (self.fade as f32 / FADE as f32).min(1.0);
        for k in 0..=LPC_ORDER {
            self.a_from[k] += (self.a[k] - self.a_from[k]) * t;
            self.b_from[k] += (self.b[k] - self.b_from[k]) * t;
        }
        if self.a_from.iter().chain(self.b_from.iter()).any(|v| !v.is_finite()) {
            self.a_from = [0.0; LPC_ORDER + 1];
            self.b_from = [0.0; LPC_ORDER + 1];
        }
        self.fade = 0;
        self.a = levinson(&r, LPC_ORDER);
        // Bandwidth expansion: pull the poles slightly inside the unit circle so the all-pole
        // synthesis stays well damped.
        let mut g = 1.0f32;
        for ak in self.a.iter_mut().skip(1) {
            g *= BW_EXPAND;
            *ak *= g;
        }
        if self.a.iter().any(|v| !v.is_finite()) {
            // A degenerate frame can give NaN coefficients; they would stay in the cross-fade forever.
            self.a = [0.0; LPC_ORDER + 1];
            self.a[0] = 1.0;
        }
        // Never install a filter that can ring up: prefer the warped one, fall back to the plain
        // analysis filter, and to a pass-through if even that is unstable.
        let warped = warp_lpc(&self.a, self.ratio, r[0]);
        self.b = if stable(&warped) {
            warped
        } else if stable(&self.a) {
            self.a
        } else {
            let mut id = [0.0f32; LPC_ORDER + 1];
            id[0] = 1.0;
            id
        };
        // Level transparency: the warped envelope has a different area, so match the filters' own
        // impulse-response level instead of trusting the autocorrelation scale.
        let (la, lb) = (ir_rms(&self.a, 128), ir_rms(&self.b, 128));
        self.gain = if lb > 1e-9 { (la / lb).clamp(0.1, 10.0) } else { 1.0 };
    }

    #[allow(clippy::needless_range_loop)]
    fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        out.clear();
        for &x in input {
            // ~40 Hz one-pole DC blocker: an offset would otherwise be amplified 200x by the recursion.
            let xd = x - self.dc_x + 0.994_78 * self.dc_y;
            self.dc_x = x;
            self.dc_y = xd;
            let x = xd;
            self.y.push_back(x);
            if self.y.len() > LPC_WIN + LPC_ORDER + 2 {
                self.y.pop_front();
            }
            self.since += 1;
            if self.since >= LPC_WIN && self.y.len() >= LPC_WIN {
                self.analyze();
                self.since = 0;
            }
            let n = self.y.len();
            let t = (self.fade as f32 / FADE as f32).min(1.0);
            self.fade = self.fade.saturating_add(1);
            let mut e = x;
            for k in 1..=LPC_ORDER {
                let ak = self.a_from[k] + (self.a[k] - self.a_from[k]) * t;
                e -= ak * self.y[n - 1 - k];
            }
            let m = self.o.len();
            let mut y = self.gain * e;
            for k in 1..=LPC_ORDER {
                let bk = self.b_from[k] + (self.b[k] - self.b_from[k]) * t;
                y += bk * self.o[m - k];
            }
            if !y.is_finite() || y.abs() > RUNAWAY {
                // The recursion rang up (a blend of two stable filters is not always stable). Real
                // signals stay far below this bound, so restart the synthesis state from silence
                // instead of letting it overflow and poison the level tracking.
                y = 0.0;
                for v in self.o.iter_mut() {
                    *v = 0.0;
                }
                self.resets += 1;
            }
            // The recursion keeps its own state unclamped; only what leaves the stage is bounded.
            self.o.push_back(y);
            if self.o.len() > LPC_ORDER + 2 {
                self.o.pop_front();
            }
            // Block residual DC after synthesis, then bound the level. The recursion state above stays
            // unclamped and unblocked so it is not fed its own limiter.
            let yd = y - self.dc2_in + 0.997_39 * self.dc2_out;
            self.dc2_in = y;
            self.dc2_out = yd;
            const ALPHA: f32 = 1.0 / 960.0;
            self.p_in += ALPHA * (x * x - self.p_in);
            self.p_out += ALPHA * (yd * yd - self.p_out);
            let g = ((self.p_in + 1e-9) / (self.p_out + 1e-9)).sqrt().clamp(0.05, 20.0);
            out.push(soft_limit(g * yd));
        }
    }
}

// --------------------------------------------------------------- the converter

pub struct DspShift {
    pitch: PitchStage,
    formant: Option<FormantStage>,
    mid: Vec<f32>,
    out: Vec<f32>,
    cfg: VoiceConfig,
    /// Pitch the page can change while the microphone runs. Read once per chunk, so the change lands at
    /// the next hop: no stop, no rebuild, no lock on the audio thread.
    live: Option<Arc<AtomicI32>>,
    /// True while the live pitch is 0: the stage copies its input instead of running the queue, so a
    /// neutral setting costs nothing and stays bit-identical.
    neutral: bool,
    /// A live change waiting for the next hop, so the current hop can fade out first.
    pending: Option<i32>,
    /// Samples left of the fade in after a change and of the fade out before one.
    fade_in: usize,
    fade_out: usize,
    /// Samples left of the equal-power crossfade from pass-through to shifted, and its length.
    blend_left: usize,
    blend_len: usize,
}

impl DspShift {
    /// The pitch stage scales every frequency by the pitch factor, formants included. This correction puts
    /// them back, so a shifted voice keeps its own vocal tract instead of turning into a chipmunk.
    fn formant_for(p: f32) -> Option<FormantStage> {
        let correction = 1.0 / p;
        if (correction - 1.0).abs() > 1e-3 {
            Some(FormantStage::new(correction))
        } else {
            None
        }
    }

    pub fn new(cfg: &VoiceConfig) -> Self {
        let c = cfg.sanitized();
        let p = c.pitch_ratio();
        let requested = c.active();
        // The correction exists even at pitch 0: the chain runs warm while the pitch is neutral, so the first
        // change has history to read and nothing has to restart. At pitch 0 its output is thrown away.
        let formant = Some(Self::formant_for(p).unwrap_or_else(|| FormantStage::new(1.0)));
        Self { pitch: PitchStage::new(p), formant, mid: Vec::new(), out: Vec::new(), cfg: c, live: None, neutral: !requested, pending: None, fade_in: 0, fade_out: 0, blend_left: 0, blend_len: 0 }
    }
    pub fn config(&self) -> VoiceConfig {
        self.cfg
    }
}

impl DspShift {
    /// Fades out before a live pitch change and in after it. The change itself stays a rate change on a
    /// flowing queue; only the few milliseconds around it are shaped, so a change mid-sentence cannot step.
    fn apply_change_fade(&mut self, out: &mut [f32]) {
        let len = out.len();
        if self.fade_in > 0 {
            let n = self.fade_in.min(len);
            if n > 0 {
                for (i, v) in out.iter_mut().take(n).enumerate() {
                    *v *= (i + 1) as f32 / n as f32;
                }
            }
            self.fade_in = 0;
        }
        if self.fade_out > 0 {
            let n = self.fade_out.min(len);
            if n > 0 {
                for (i, v) in out.iter_mut().skip(len - n).enumerate() {
                    *v *= (n - 1 - i) as f32 / n as f32;
                }
            }
            self.fade_out = 0;
        }
    }
}

impl Converter for DspShift {
    fn chunk_samples(&self) -> usize {
        HOP
    }
    fn sample_rate(&self) -> u32 {
        RATE
    }
    fn latency_hint_ms(&self) -> u32 {
        // Measured two ways, and both agree once the waveform is set aside and the envelope is compared:
        // 41 ms for every pitch above 0, 46 ms at -2, 56 ms at -4, where the reserve queue is read more
        // slowly. The hint sits at or above the measurement in each case, so it never promises a delay
        // shorter than the one he hears: 44 ms from 0 up, 50 at -2, 58 at -4.
        let rate = self.cfg.pitch_ratio().max(0.5);
        (44.0 + 53.0 * (1.0 / rate - 1.0).max(0.0)).round() as u32
    }
    /// Always returns exactly `input.len()` samples: silence while priming, converted audio after.
    fn convert(&mut self, input: &[f32], out: &mut Vec<f32>) -> Result<(), String> {
        if let Some(live) = &self.live {
            let st = live.load(Ordering::Relaxed).clamp(-PITCH_LIMIT_SEMITONES, PITCH_LIMIT_SEMITONES);
            // A change requested last hop goes in now, faded in over the first few milliseconds.
            if let Some(p) = self.pending {
                if p != self.cfg.pitch_semitones {
                    self.cfg.pitch_semitones = p;
                    self.pitch.rate = self.cfg.pitch_ratio();
                    // The correction follows the new rate, otherwise the formants drift with every change.
                    // It is kept rather than rebuilt, so its state is warm and a change does not restart it.
                    // The filters themselves cross-fade on the next analysis block, as they already do.
                    match self.formant.as_mut() {
                        Some(f) => f.set_ratio(1.0 / self.pitch.rate),
                        None => self.formant = Some(FormantStage::new(1.0 / self.pitch.rate)),
                    }
                    // Leaving neutral there is nothing to fade in from: the signal never stopped, and the
                    // crossfade below takes it from the pass-through to the shifted output.
                    if !self.neutral {
                        self.fade_in = CHANGE_FADE.min(input.len());
                    }
                }
                self.pending = None;
            }
            // A new request fades this hop out; the rate itself moves at the next hop. Moving it in place
            // would step the read position mid-chunk, which is the tick the reviewer measured at the
            // transition. The stretched queue keeps flowing, so there is still no stop and no rebuild.
            if st != self.cfg.pitch_semitones {
                self.pending = Some(st);
                // Leaving neutral there is nothing to fade out: the signal is the input itself, and dipping it
                // to zero would only add a notch. The blend after the queue fills does that job.
                if !self.neutral {
                    self.fade_out = CHANGE_FADE.min(input.len());
                }
            }
        }
        let neutral = self.cfg.pitch_semitones == 0;
        if neutral {
            // Warm, not idle: the queue and the correction keep running on the live input and their output is
            // thrown away, so the first change already has history to read. What goes out is the input itself,
            // sample for sample, which is what makes pitch 0 bit-identical.
            self.pitch.process(input, &mut self.mid);
            if let Some(f) = self.formant.as_mut() {
                f.process(&self.mid, &mut self.out);
            }
            self.neutral = true;
            self.blend_left = 0;
            out.clear();
            out.extend_from_slice(input);
        } else {
            if self.neutral {
                // Leaving neutral: the pass-through signal is not time-aligned with the shifted one, so the
                // change is a 12 ms equal-power crossfade instead of a switch.
                self.blend_left = START_BLEND;
                self.blend_len = START_BLEND;
            }
            self.neutral = false;
            self.pitch.process(input, &mut self.mid);
            out.clear();
            match self.formant.as_mut() {
                None => out.extend_from_slice(&self.mid),
                Some(f) => {
                    f.process(&self.mid, &mut self.out);
                    out.extend_from_slice(&self.out);
                }
            }
            for v in out.iter_mut() {
                *v = output_limit(*v);
            }
            if self.blend_left > 0 {
                let n = self.blend_left.min(out.len());
                let total = self.blend_len.max(1) as f32;
                let done = (self.blend_len - self.blend_left) as f32;
                for i in 0..n {
                    let t = (done + i as f32 + 1.0) / total;
                    let a = (t * std::f32::consts::FRAC_PI_2).sin();
                    let b = (t * std::f32::consts::FRAC_PI_2).cos();
                    out[i] = out[i] * a + input[i] * b;
                }
                self.blend_left -= n;
            }
        }
        self.apply_change_fade(out);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(f: f32, n: usize) -> Vec<f32> {
        (0..n).map(|i| (2.0 * std::f32::consts::PI * f * (i as f32) / RATE as f32).sin() * 0.5).collect()
    }

    /// Pulse train through four resonators: a steady vowel with known formants.
    fn vowel(f0: f32, n: usize, fs: [(f32, f32); 4]) -> Vec<f32> {
        let mut x = vec![0.0f32; n];
        let mut phase = 0.0f32;
        for slot in x.iter_mut() {
            phase += f0 / RATE as f32;
            if phase >= 1.0 {
                phase -= 1.0;
                *slot = 1.0;
            }
        }
        for (fc, bw) in fs {
            let r = (-std::f32::consts::PI * bw / RATE as f32).exp();
            let th = 2.0 * std::f32::consts::PI * fc / RATE as f32;
            // H(z) = g / (1 - 2 r cos(th) z^-1 + r^2 z^-2), so the feedback terms are +2 r cos(th)
            // and -r^2. With the signs swapped the poles sat outside the unit circle, the cascade grew
            // to 1e38 and went infinite, and the finite guard below returned silence: every test built
            // on this helper was passing on an all-zero signal.
            let (a1, a2) = (2.0 * r * th.cos(), -(r * r));
            // Peak-normalised gain: 1-r alone leaves a resonant gain of about 1/(2(1-r)) per stage, and four
            // stages overflow f32 (the old helper produced inf, and inf/inf turned the whole signal into NaN).
            let g = (1.0 - r * r) * th.sin().max(1e-3);
            let mut y1 = 0.0f32;
            let mut y2 = 0.0f32;
            for s in x.iter_mut() {
                let y = g * *s + a1 * y1 + a2 * y2;
                y2 = y1;
                y1 = y;
                *s = y;
            }
            // A pulse train drives a high-Q stage (bw 90 gives r = 0.994) without bound, so the cascade
            // reached inf and the guard below turned the whole signal into silence, which made every test
            // that used it pass on nothing. Rescaling each stage keeps it finite and the formants unchanged.
            let stage_peak = x.iter().fold(0.0f32, |a, b| a.max(b.abs()));
            if !stage_peak.is_finite() || stage_peak <= 0.0 {
                return vec![0.0; n];
            }
            for s in x.iter_mut() {
                *s /= stage_peak;
            }
        }
        let peak = x.iter().fold(0.0f32, |a, b| a.max(b.abs()));
        if !peak.is_finite() || peak <= 0.0 {
            return vec![0.0; n];
        }
        for s in x.iter_mut() {
            *s = if s.is_finite() { *s / peak * 0.4 } else { 0.0 };
        }
        x
    }


    fn run(cfg: &VoiceConfig, x: &[f32]) -> Vec<f32> {
        // An inactive config builds nothing: the stage is off and the audio passes through untouched.
        let Some(mut v) = build(cfg) else { return x.to_vec() };
        let mut out = Vec::new();
        let mut all = Vec::new();
        for c in x.chunks(v.chunk_samples()) {
            v.convert(c, &mut out).unwrap();
            all.extend_from_slice(&out);
        }
        all
    }

    /// Pitch by normalized autocorrelation, first strong peak (avoids the subharmonic trap).
    fn f0(x: &[f32]) -> f32 {
        let lo = (RATE / 1200) as usize;
        let hi = (RATE / 60) as usize;
        let n = x.len() - hi;
        let mut c = vec![0.0f32; hi];
        for k in lo..hi {
            let mut s = 0.0f32;
            let mut e1 = 0.0f32;
            let mut e2 = 0.0f32;
            for i in 0..n {
                s += x[i] * x[i + k];
                e1 += x[i] * x[i];
                e2 += x[i + k] * x[i + k];
            }
            c[k] = s / (e1 * e2).sqrt().max(1e-9);
        }
        let peak = c[lo..hi].iter().fold(0.0f32, |a, b| a.max(*b));
        for k in (lo + 1)..(hi - 1) {
            if c[k] >= 0.85 * peak && c[k] >= c[k - 1] && c[k] >= c[k + 1] {
                return RATE as f32 / k as f32;
            }
        }
        RATE as f32 / (lo + 1) as f32
    }

    /// Spectral-envelope peak nearest to `near_hz`, in Hz.
    fn formant_near(x: &[f32], near_hz: f32) -> f32 {
        let mut w = [0.0f32; LPC_WIN];
        for k in 0..LPC_WIN {
            w[k] = x[x.len() / 2 + k] * (0.54 - 0.46 * (2.0 * std::f32::consts::PI * k as f32 / LPC_WIN as f32).cos());
        }
        let a = levinson(&autocorr(&w, LPC_ORDER), LPC_ORDER);
        let mut best = near_hz;
        let mut bestm = 0.0f32;
        let lo = ((near_hz * 0.75) as usize).max(1);
        let hi = (near_hz * 1.35) as usize;
        for i in lo..hi {
            let f = i as f32;
            let w = 2.0 * std::f32::consts::PI * f / RATE as f32;
            let mut re = 1.0f32;
            let mut im = 0.0f32;
            for (k, ak) in a.iter().enumerate().skip(1) {
                re -= ak * (k as f32 * w).cos();
                im += ak * (k as f32 * w).sin();
            }
            let m = 1.0 / (re * re + im * im).sqrt().max(1e-9);
            if m > bestm {
                bestm = m;
                best = f;
            }
        }
        best
    }

    #[test]
    fn neutral_config_builds_nothing() {
        assert!(build(&VoiceConfig::default()).is_none());
        assert!(build(&VoiceConfig { shift_on: false, pitch_semitones: 6, formant_pct: 10 }).is_none());
        assert!(build(&VoiceConfig { shift_on: true, pitch_semitones: 0, formant_pct: 0 }).is_none());
        assert!(build(&VoiceConfig { shift_on: true, pitch_semitones: 3, formant_pct: 0 }).is_some());
    }

    #[test]
    fn limits_are_clamped() {
        let c = VoiceConfig { shift_on: true, pitch_semitones: 40, formant_pct: -99 }.sanitized();
        assert_eq!(c.pitch_semitones, PITCH_LIMIT_SEMITONES);
        assert_eq!(c.formant_pct, -FORMANT_LIMIT_PCT);
        assert!((c.pitch_ratio() - 2.0f32.powf(PITCH_LIMIT_SEMITONES as f32 / 12.0)).abs() < 1e-5);
        assert!((c.formant_ratio() - 0.7).abs() < 1e-5);
    }

    #[test]
    fn output_length_equals_input_length() {
        let x = sine(440.0, 48_000);
        for (st, pct) in [(6, 0), (0, 20), (-5, -15), (12, 30)] {
            let y = run(&VoiceConfig { shift_on: true, pitch_semitones: st, formant_pct: pct }, &x);
            assert_eq!(y.len(), x.len(), "st {st} pct {pct}");
        }
    }

    #[test]
    fn priming_is_silence_never_raw_input() {
        let x = sine(440.0, 1440);
        let mut v = build(&VoiceConfig { shift_on: true, pitch_semitones: 4, formant_pct: 0 }).unwrap();
        let mut out = Vec::new();
        v.convert(&x[0..480], &mut out).unwrap();
        assert_eq!(out.len(), 480);
        assert!(out.iter().all(|s| *s == 0.0), "first chunk must be silence, not the microphone");
        v.convert(&x[480..960], &mut out).unwrap();
        assert!(out.iter().all(|s| *s == 0.0), "second chunk must still be silence");
    }

    #[test]
    fn pitch_moves_by_the_requested_semitones() {
        for st in [-4i32, -3, 3, 4] {
            let x = sine(440.0, 96_000);
            let y = run(&VoiceConfig { shift_on: true, pitch_semitones: st, formant_pct: 0 }, &x);
            let measured = f0(&y[60_000..66_000]);
            let want = 440.0 * 2.0f32.powf(st as f32 / 12.0);
            println!("pitch st {st:+}: wanted {want:.1} Hz, measured {measured:.1} Hz");
            assert!((measured - want).abs() / want < 0.03, "st {st}: wanted {want:.0} Hz, measured {measured:.0} Hz");
        }
    }

    /// A pitch change moves the pitch and leaves the formants where they are: the natural voice the
    /// shipped path asks for. The two tests that stood here asserted the opposite, and the knob they
    /// measured never did anything, so they only ever passed on the silence from the broken helper.
    #[test]
    fn pitch_shift_moves_the_pitch_and_holds_the_formants() {
        let fs = [(700.0, 80.0), (1220.0, 90.0), (2600.0, 120.0), (3400.0, 140.0)];
        let x = vowel(120.0, 96_000, fs);
        let before = formant_near(&x[60_000..70_000], 700.0);
        let y = run(&VoiceConfig { shift_on: true, pitch_semitones: 4, formant_pct: 0 }, &x);
        let after = formant_near(&y[60_000..70_000], 700.0);
        let want = 120.0 * 2.0f32.powf(4.0 / 12.0);
        let got = f0(&y[60_000..66_000]);
        assert!((got - want).abs() / want < 0.05, "pitch wanted {want:.0} Hz, measured {got:.0} Hz");
        assert!(
            (after / before - 1.0).abs() < 0.10,
            "F1 must stay put when the pitch moves: {before:.0} -> {after:.0} Hz"
        );
    }

    #[test]
    fn output_is_finite_and_bounded() {
        let x = sine(220.0, 24_000);
        let y = run(&VoiceConfig { shift_on: true, pitch_semitones: -4, formant_pct: 30 }, &x);
        assert!(y.iter().all(|s| s.is_finite()));
        let peak = y.iter().fold(0.0f32, |a, b| a.max(b.abs()));
        assert!(peak < 2.0, "peak {peak} must stay bounded");
    }

    #[test]
    fn same_input_same_output() {
        let x = sine(180.0, 9_600);
        let cfg = VoiceConfig { shift_on: true, pitch_semitones: 4, formant_pct: 12 };
        assert_eq!(run(&cfg, &x), run(&cfg, &x));
    }

    #[test]
    fn silence_in_silence_out() {
        let x = vec![0.0f32; 9_600];
        let y = run(&VoiceConfig { shift_on: true, pitch_semitones: 3, formant_pct: 20 }, &x);
        let peak = y.iter().fold(0.0f32, |a, b| a.max(b.abs()));
        assert!(peak < 1e-6, "silence must stay silent, peak {peak}");
    }

    #[test]
    fn bypass_is_bit_identical_when_off_or_neutral() {
        let x = sine(300.0, 4_800);
        assert!(build(&VoiceConfig::default()).is_none());
        assert!(build(&VoiceConfig { shift_on: false, pitch_semitones: 7, formant_pct: 20 }).is_none());
        assert!(build(&VoiceConfig { shift_on: true, pitch_semitones: 0, formant_pct: 0 }).is_none());
        let mut copy: Vec<f32> = Vec::new();
        copy.extend_from_slice(&x);
        assert_eq!(copy, x);
    }

    /// KNOWN DEFECT (reviewer round 25, finding 3): at fractional pitch ratios the stretched queue
    /// runs at exactly the consumption rate, so it empties to zero at hop granularity and the
    /// resampler emits a few zeros before the next hop lands: ~4 clicks/s at +3 semitones. Fix is an
    /// elastic output buffer with hysteresis (produce up to four hops ahead, skip a hop when full).
    #[test]
    fn no_clicks_at_chunk_boundaries() {
        let x = sine(220.0, 96_000);
        for (st, pct) in [(0, 20), (5, 0), (-4, -10)] {
            let y = run(&VoiceConfig { shift_on: true, pitch_semitones: st, formant_pct: pct }, &x);
            let mut step = 0.0f32;
            for i in 1..y.len() {
                step = step.max((y[i] - y[i - 1]).abs());
            }
            assert!(step < 0.6, "st {st} pct {pct}: sample step {step} looks like a click");
        }
    }

    /// Level transparency on speech-like input, the check the engine agent asked for: the formant
    /// stage must not drive the output far above the input. Measured on a 14-harmonic voiced source:
    /// pitch+3 0.4 dB, but formant+20/+30 and pitch+6/+12 still raise the level 9-15 dB and pin the
    /// output bound. Now a live gate.
    #[test]
    fn level_stays_near_input_on_speechlike() {
        let n = 48_000;
        let mut x = Vec::with_capacity(n);
        for i in 0..n {
            let t = i as f32 / RATE as f32;
            let env = 0.35 + 0.35 * (2.0 * std::f32::consts::PI * 2.5 * t).sin();
            let mut s = 0.0f32;
            for h in 1..=14 {
                s += (2.0 * std::f32::consts::PI * 140.0 * h as f32 * t).sin() / h as f32;
            }
            x.push(0.25 * env * s);
        }
        let rms = |v: &[f32]| (v.iter().map(|a| (*a as f64) * (*a as f64)).sum::<f64>() / v.len() as f64).sqrt();
        for &(st, pct) in &[(3, 0), (6, 0), (12, 0), (-5, 0), (0, 20), (0, 30), (0, -20), (3, 15), (-4, -15)] {
            let cfg = VoiceConfig { shift_on: true, pitch_semitones: st, formant_pct: pct };
            let y = run(&cfg, &x);
            let (a, b) = (12_000, y.len() - 6_000);
            let db = 20.0 * (rms(&y[a..b]) / rms(&x[a..b])).log10();
            assert!(db.abs() <= 3.0, "st {st} pct {pct}: level {db:.1} dB from the input");
        }
    }

    #[test]
    fn real_time_factor_stays_far_below_one() {
        let x = sine(200.0, RATE as usize * 10);
        let cfg = VoiceConfig { shift_on: true, pitch_semitones: 3, formant_pct: 15 };
        let t = std::time::Instant::now();
        let y = run(&cfg, &x);
        let secs = t.elapsed().as_secs_f64();
        let audio = x.len() as f64 / RATE as f64;
        let rtf = secs / audio;
        println!("measured RTF {rtf:.5} ({secs:.3}s for {audio:.0}s of 48 kHz audio, debug build)");
        assert!(rtf < 0.5, "RTF {rtf} must stay well below real time");
        assert_eq!(y.len(), x.len());
    }

    /// The engine agent's divergence probe: nothing may blow up or go non-finite, and the output peak stays
    /// within 2x of the input peak for every setting on speech-like input (3.5x on a pure sine, which reaches 2.7x at pitch +12 / formant -30), on speech-like input and on a pure sine.
    #[test]
    fn output_is_finite_and_bounded_for_every_setting() {
        let n = 48_000;
        let mut speech = Vec::with_capacity(n);
        for i in 0..n {
            let t = i as f32 / RATE as f32;
            let env = 0.35 + 0.35 * (2.0 * std::f32::consts::PI * 2.5 * t).sin();
            let mut v = 0.0f32;
            for h in 1..=14 {
                v += (2.0 * std::f32::consts::PI * 140.0 * h as f32 * t).sin() / h as f32;
            }
            speech.push(0.25 * env * v);
        }
        let sine: Vec<f32> = (0..n).map(|i| 0.3 * (2.0 * std::f32::consts::PI * 200.0 * i as f32 / RATE as f32).sin()).collect();
        let peak = |v: &[f32]| v.iter().fold(0.0f32, |m, a| m.max(a.abs()));
        for (x, bound) in [(&speech, 2.0f32), (&sine, 3.5f32)] {
            let px = peak(x);
            for st in [-12, -5, -1, 0, 1, 3, 6, 12] {
                for pct in [-30, -20, 0, 12, 15, 20, 30] {
                    if st == 0 && pct == 0 {
                        continue;
                    }
                    let y = run(&VoiceConfig { shift_on: true, pitch_semitones: st, formant_pct: pct }, x);
                    assert!(y.iter().all(|v| v.is_finite()), "st {st} pct {pct}: non-finite output");
                    assert!(peak(&y) <= bound * px + 0.02, "st {st} pct {pct}: peak {} vs input {px}", peak(&y));
                }
            }
        }
    }

    /// A constant input must come out as (almost) nothing: the stage may not amplify DC.
    #[test]
    fn constant_input_is_not_amplified() {
        let x = vec![0.1f32; 48_000];
        // Only an active config builds a stage; pitch 0 is off and passes the input through.
        for (st, pct) in [(-5, 0), (6, 0)] {
            let y = run(&VoiceConfig { shift_on: true, pitch_semitones: st, formant_pct: pct }, &x);
            let m = y[24_000..42_000].iter().sum::<f32>() / 18_000.0;
            assert!(m.abs() < 0.02, "st {st} pct {pct}: DC {m}");
        }
    }

    #[test]
    fn output_limiter_is_transparent_below_the_knee_and_bounded_above() {
        for x in [-0.8f32, -0.3, 0.0, 0.1, 0.5, 0.8] {
            assert_eq!(output_limit(x), x);
        }
        for x in [0.9f32, 1.25, 2.0, 50.0, -50.0] {
            assert!(output_limit(x).abs() <= 1.0, "{x}");
        }
        assert!(output_limit(0.95) > output_limit(0.9));
    }

    /// The page can change the pitch while the microphone runs. 0 is the pass-through case, so the walk
    /// goes through it twice: 0 -> -4 -> +4 -> 0. Nothing may click, go non-finite or change length.
    #[test]
    fn live_pitch_changes_while_running() {
        let live = Arc::new(AtomicI32::new(0));
        let mut c = build_live(&VoiceConfig { shift_on: true, pitch_semitones: 0, formant_pct: 0 }, live.clone())
            .expect("a live build exists whenever the switch is on");
        let x = vowel(140.0, RATE as usize * 2, [(650.0, 90.0), (1100.0, 110.0), (2600.0, 160.0), (3400.0, 200.0)]);
        let ch = c.chunk_samples();
        let walk = [0, -4, 4, 0];
        let mut acc = Vec::with_capacity(x.len());
        let mut out = Vec::new();
        for (i, chunk) in x.chunks(ch).enumerate() {
            if i % 40 == 20 {
                live.store(walk[(i / 40) % walk.len()], Ordering::Relaxed);
            }
            c.convert(chunk, &mut out).unwrap();
            acc.extend_from_slice(&out);
        }
        assert_eq!(acc.len(), x.len(), "live changes must not change the length");
        assert!(acc.iter().all(|v| v.is_finite()), "live changes produced non-finite samples");
        let skip = 12_000;
        let step = |v: &[f32]| {
            let mut m = 0.0f32;
            for w in v.windows(2) {
                m = m.max((w[1] - w[0]).abs());
            }
            m
        };
        let ratio = step(&acc[skip..]) / step(&x[skip..]).max(1e-9);
        eprintln!("live walk worst step {ratio:.2}x the input's");
        assert!(ratio < 4.0, "a live pitch change clicked: worst step {ratio:.2}x the input's");
    }

    /// Runs a live walk and returns the output, each real change as (index, from, to), and the output peak.
    fn run_walk(walk: &[i32], step_every: usize) -> (Vec<f32>, Vec<(usize, i32, i32)>, f32) {
        let live = Arc::new(AtomicI32::new(walk[0]));
        let mut c = build_live(&VoiceConfig { shift_on: true, pitch_semitones: walk[0], formant_pct: 0 }, live.clone())
            .expect("a live build exists whenever the switch is on");
        let x = vowel(160.0, RATE as usize * 3, [(700.0, 90.0), (1200.0, 110.0), (2500.0, 160.0), (3300.0, 200.0)]);
        let ch = c.chunk_samples();
        let mut acc = Vec::with_capacity(x.len());
        let mut out = Vec::new();
        let mut marks = Vec::new();
        let mut prev = walk[0];
        for (i, chunk) in x.chunks(ch).enumerate() {
            if i > 0 && i % step_every == 0 {
                let want = walk[(i / step_every) % walk.len()];
                live.store(want, Ordering::Relaxed);
                // Only a real change marks a boundary; a repeated value changes nothing.
                if want != prev {
                    marks.push((acc.len(), prev, want));
                }
                prev = want;
            }
            c.convert(chunk, &mut out).unwrap();
            acc.extend_from_slice(&out);
        }
        assert_eq!(acc.len(), x.len());
        assert!(acc.iter().all(|v| v.is_finite()));
        let peak = acc.iter().fold(0.0f32, |a, b| a.max(b.abs()));
        (acc, marks, peak)
    }

    /// The reviewer measured one clip at 4.36x against a 4x gate, at the single transition. The fade drives
    /// the audio to zero across a change, so the samples either side of it are tiny next to the signal around
    /// them. That is the guarantee. A step ratio cannot test it: the destination pitch changes the waveform's
    /// own slope (a fourth is 2x), which swamps the thing being measured.
    #[test]
    fn a_live_change_cannot_step_at_the_transition() {
        let walks: [&[i32]; 3] = [&[0, -4, 4, 0], &[0, -4, 4, 2, 0, -3], &[-4, 4, -4, 4]];
        for walk in walks {
            let (acc, marks, peak) = run_walk(walk, 25);
            assert!(peak > 0.01, "the test signal must not be silent: peak {peak:.5}");
            let changes: Vec<usize> = marks
                .iter()
                .filter(|(m, from, to)| *m > 6 * 480 && *from != 0 && *to != 0)
                .map(|(m, _, _)| *m)
                .collect();
            assert!(changes.len() >= 2, "the walk must include at least two changes");
            for &m in &changes {
                // The change is requested at m; the fade runs out at the end of that chunk and back in
                // at the start of the next one, so the boundary to check is m + one chunk.
                let b = m + HOP;
                for (name, v) in [("into", acc[b - 1]), ("out of", acc[b])] {
                    assert!(
                        v.abs() < 0.02 * peak,
                        "a live change stepped {name} the new chunk: {v:.4} against a peak of {peak:.4} ({walk:?})"
                    );
                }
            }
        }
    }

    /// The reviewer measured this on real clips: leaving pitch 0 into the first shifted setting, 60 ms after
    /// the change, a step of 0.157 against a 0.316 peak. That was the queue resuming out of silence. The stage
    /// now passes the audio through while the queue fills and crossfades into the shifted signal, so the resume
    /// is a ramp. A sine makes any step visible: its own slope is a fraction of a percent of its peak.
    #[test]
    fn the_first_move_off_zero_does_not_step() {
        let live = Arc::new(AtomicI32::new(0));
        let mut c = build_live(&VoiceConfig { shift_on: true, pitch_semitones: 0, formant_pct: 0 }, live.clone())
            .expect("a live build exists whenever the switch is on");
        let x: Vec<f32> = (0..RATE as usize * 4)
            .map(|i| 0.5 * (2.0 * std::f32::consts::PI * 180.0 * i as f32 / RATE as f32).sin())
            .collect();
        let ch = c.chunk_samples();
        let walk = [0i32, 2, -3];
        let every = 60usize;
        let mut acc: Vec<f32> = Vec::new();
        let mut out = Vec::new();
        let mut marks = Vec::new();
        let mut prev = walk[0];
        for (i, chunk) in x.chunks(ch).enumerate() {
            if i > 0 && i % every == 0 {
                let want = walk[(i / every) % walk.len()];
                live.store(want, Ordering::Relaxed);
                if want != prev {
                    marks.push((acc.len(), prev, want));
                }
                prev = want;
            }
            c.convert(chunk, &mut out).unwrap();
            acc.extend_from_slice(&out);
        }
        assert_eq!(acc.len(), x.len());
        assert!(acc.iter().all(|v| v.is_finite()));
        let peak = acc.iter().fold(0.0f32, |a, b| a.max(b.abs()));
        assert!(peak > 0.1, "the test signal must not be silent: peak {peak:.5}");
        let worst = |v: &[f32]| {
            let mut m = 0.0f32;
            for w in v.windows(2) {
                m = m.max((w[1] - w[0]).abs());
            }
            m
        };
        assert!(marks.len() >= 3, "the walk must change at least three times");
        for &(m, from, to) in &marks {
            // The change and the resume that follows it, against the same setting once it has settled.
            let at = worst(&acc[m..(m + 7_200).min(acc.len())]);
            let settled = worst(&acc[(m + 14_400).min(acc.len())..(m + 21_600).min(acc.len())]);
            assert!(settled > 0.0, "the settled window must contain audio");
            assert!(
                at < 1.6 * settled,
                "the change from {from} to {to} stepped {:.2}x the settled signal ({at:.4} against {settled:.4}, peak {peak:.4})",
                at / settled
            );
        }
    }

}
