//! The casting engine, stage one: F0 by harmonic resynthesis locked to glottal marks.
//!
//! This is the first stage of the engine in `implementation-spec-c899eb01.md` (sections 1 and 2). It is not
//! wired into the audio path: nothing in the app builds a `CastingEngine`, the Windows loop does not call it,
//! and the pitch page does not know it exists. It lands behind its own tests and its own switch so the path
//! the author is testing on Windows cannot change while the engine is being built.
//!
//! Once per hop of 256 samples:
//!
//! 1. PROBE measures the frame: pitch by a decimated YIN search over 40 ms, the spectral envelope on a
//!    65-point log grid from a cepstrally liftered 1024-point spectrum, and the glottal closure instants
//!    ("marks") by predicting one period ahead and refining against the steepest slope of a band-passed copy.
//! 2. The shift sets `f0' = R * 120 * (f0 / m) ^ E`, where `m` is the two-second median of the pitch, so a Cast
//!    sits at its nominal pitch and the intonation around it is kept or widened.
//! 3. WEAVE renders the hop: `N = floor(12000 / f0')` partials at `k * f0'`, amplitudes from the envelope, every
//!    partial starting from zero phase at the most recent mark. No analysis phase is carried, so nothing can
//!    drift and nothing needs locking across frames. An unvoiced frame gets the noise branch only.
//!
//! Not in this stage, by the spec's own staging: BORE (the formant warp), REED (the harmonic trim), GRID (the
//! time map), the `h123` measurement, the Cast files and the WARD refusals. `Cast` already carries their fields
//! so the shape of a Cast is fixed now, and each one says at the field that nothing reads it yet.
//!
//! Latency is a budget, not a minimum (spec 8.2): `RING_DEPTH` zeros are written at init, the depth never
//! changes, and an input sample reaches the output exactly `RING_DEPTH` samples later. The impulse test measures
//! that; a drift of one sample is a fail.
//!
//! Everything is allocated at init: fixed arrays, no `Vec`, no `Box`, no `format!`, no locking.

use std::f32::consts::PI;

pub const FS: usize = 48_000;
/// Hop: 5.333 ms, 187.5 frames a second.
pub const HOP: usize = 256;
/// Analysis window: 21.333 ms, periodic Hann.
pub const WIN: usize = 1024;
/// Pitch window: 40 ms, which is what buys the 50 Hz tracker floor.
pub const PITCH_WIN: usize = 1920;
/// The lowest pitch the tracker follows reliably, measured in D-25.
const F0_FLOOR: f32 = 70.0;
/// How long a pitch below the floor holds the last pitch that was above it, at the hop rate: 200 ms.
const HOLD_HOPS: u32 = (200 * FS / (1000 * HOP)) as u32;
/// How long a new octave must be held before the track is said to have moved to it.
const OCT_HOLD_HOPS: u32 = (120 * FS / (1000 * HOP)) as u32;
/// How much better the spectral evidence for a new octave must be than for the held one before the pitch moves.
const OCT_MARGIN: f32 = 2.5;
/// Envelope points, 80 Hz to 12 kHz.
pub const N_ENV: usize = 65;
/// Catmull-Rom upsampled envelope: four times the 65 points, minus the three that have no neighbour.
pub const ENV_FINE: usize = 257;
pub const ENV_F_LO: f32 = 80.0;
pub const ENV_F_HI: f32 = 12_000.0;
/// Latency in samples, reported once and never changed: 41.33 ms, quoted as 42 ms.
pub const RING_DEPTH: usize = 1984;
/// The source pitch the Casts are written against.
pub const F0_REF_SRC: f32 = 120.0;
/// Partials are summed up to here, below Nyquist on purpose.
pub const F0_MAX_HZ: f32 = 12_000.0;
/// A Cast may move the pitch at most an octave either way from its nominal.
pub const F0_OCTAVE_LIMIT: f32 = 12.0;
/// Below this confidence the frame is unvoiced (d' above 0.35 in the spec's terms).
pub const VOICED_CONF: f32 = 0.65;

const IN_RING: usize = 4096;
const OUT_RING: usize = 2048;
const FFT_N: usize = 1024;
const NBINS: usize = FFT_N / 2;
/// Cepstral lifter: keep quefrencies below 5 ms, which keeps the formants and removes the pitch ripple.
const LIFTER: usize = 240;
/// 12000 / 58.8 Hz: the lowest pitch the octave clamp allows.
const MAX_PARTIALS: usize = 208;
const MAX_MARKS: usize = 8;
const F0_HISTORY: usize = 375;
const MED_BINS: usize = 1800;
const MED_LO: f32 = 50.0;
const MED_STEP: f32 = 0.25;
/// A Hann-windowed sinusoid of amplitude A gives a peak bin of A*N/4, so the envelope is offset by this much to
/// read back as an amplitude in the signal's own units.
const WINDOW_GAIN_DB: f32 = -48.164_8; // 20*log10(4/1024)

/// One voice character, in the units the engine uses (spec 5.1). Stage one reads the F0 fields, the noise fields
/// and the perturbation fields; the rest are carried so a Cast written today stays valid when BORE, REED and GRID
/// land, and each says at the field that nothing reads it yet.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cast {
    pub name: &'static str,
    /// R: multiplies the 120 Hz source reference.
    pub f0_ratio: f32,
    /// E: the pitch-range exponent. 1.0 keeps the intonation, above 1 widens it.
    pub excursion_scale: f32,
    /// Tremor rate in Hz; 0.0 disables it.
    pub tremor_hz: f32,
    /// Tremor depth as a fraction of f0'.
    pub tremor_depth: f32,
    /// BORE: geometric-mean formant scale. Nothing reads it until the warp lands.
    pub alpha: f32,
    /// BORE: the shape vector; its geometric mean must be 1.0.
    pub shape: [f32; 3],
    /// BORE: envelope broadening. Nothing reads it until the warp lands.
    pub bw_scale: f32,
    /// REED: shelf steepness above `fc_hz`. Nothing reads it until the trim lands.
    pub slope_extra_db_oct: f32,
    pub fc_hz: f32,
    pub h1h2_db: f32,
    pub h3_tilt_db: f32,
    pub h1_offset_db: f32,
    /// Noise branch level, dB relative to the partial RMS.
    pub noise_db: f32,
    /// 0..1, amplitude modulation of the noise at f0'.
    pub noise_mod_depth: f32,
    /// AR(1) period perturbation, as a fraction of the period.
    pub jitter: f32,
    /// AR(1) amplitude perturbation, as a fraction of the partial amplitude.
    pub shimmer: f32,
    pub rho: f32,
    /// GRID: the map derivative target. Nothing reads it until GRID lands.
    pub rate: f32,
    pub pause_scale: f32,
    pub final_lengthening: f32,
    /// Open-quotient slider: authoritative for the two female Casts, a diagnostic for the other two.
    pub q: f32,
}

impl Cast {
    /// The source itself: no shift, no perturbation. It used to carry no noise either, which made every unvoiced
    /// frame an exact dropout: on headphones that is the room going dead between words, and it is wrong for the
    /// same reason a silence would be wrong in the source. It now has the same noise branch as the other Casts, at
    /// the level a voice carries, so a fricative is a fricative and true silence is still silent (the branch is
    /// scaled by the frame's own envelope).
    pub const NEUTRAL: Cast = Cast {
        name: "neutral",
        f0_ratio: 1.0,
        excursion_scale: 1.0,
        tremor_hz: 0.0,
        tremor_depth: 0.0,
        alpha: 1.0,
        shape: [1.0, 1.0, 1.0],
        bw_scale: 1.0,
        slope_extra_db_oct: 0.0,
        fc_hz: 1500.0,
        h1h2_db: 0.0,
        h3_tilt_db: 0.0,
        h1_offset_db: 0.0,
        noise_db: -18.0,
        noise_mod_depth: 0.0,
        jitter: 0.0,
        shimmer: 0.0,
        rho: 0.97,
        rate: 1.0,
        pause_scale: 1.0,
        final_lengthening: 1.0,
        q: 0.35,
    };

    /// Young woman 18-30, spec 5.2: the first Cast the engine is measured against.
    pub const YOUNG_WOMAN: Cast = Cast {
        name: "young woman 18-30",
        f0_ratio: 1.70,
        excursion_scale: 1.05,
        tremor_hz: 0.0,
        tremor_depth: 0.0,
        alpha: 1.19,
        shape: [1.01705, 1.00010, 0.98315],
        bw_scale: 1.15,
        slope_extra_db_oct: 3.0,
        fc_hz: 1500.0,
        h1h2_db: 5.0,
        h3_tilt_db: -1.8,
        h1_offset_db: 0.0,
        noise_db: -18.0,
        noise_mod_depth: 0.7,
        jitter: 0.010,
        shimmer: 0.040,
        rho: 0.97,
        rate: 1.00,
        pause_scale: 1.05,
        final_lengthening: 1.00,
        q: 0.35,
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Voicing {
    Unvoiced,
    Voiced,
}

/// Test-only modes. Neither is reachable from the app: the engine is not wired into the audio path, and these
/// exist so the framing and the delay can be measured without the resynthesis in the way (T0, T5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TestMode {
    /// The hop is copied from the input to the output, so the ring, the hop logic and the latency are the only
    /// things under test.
    Framing,
    /// The shipped path: PROBE, then harmonic resynthesis.
    Resynthesis,
}

pub struct CastingEngine {
    cast: Cast,
    mode: TestMode,
    /// Reported once, from `new`, and never changed: the depth is a contract, not a measurement.
    pub latency_samples: usize,
    hist: [f32; IN_RING],
    pos: u64,
    out: [f32; OUT_RING],
    out_w: usize,
    out_r: usize,
    out_len: usize,
    last_out: f32,
    re: [f32; FFT_N],
    im: [f32; FFT_N],
    tw_re: [f32; FFT_N / 2],
    tw_im: [f32; FFT_N / 2],
    window: [f32; WIN],
    env: [f32; N_ENV],
    fine: [f32; ENV_FINE],
    /// Instantaneous pitch after octave continuity, the five-frame median the marks read, and the two-second
    /// median the shift reads.
    f0: f32,
    f0_m: f32,
    f0_ref: f32,
    /// The last pitch at or above the floor, held while the estimate is below it, and how long it has been held.
    f0_stable: f32,
    hold_hops: u32,
    /// The octave the track sits in, as a running index, and the pitch the current octave is anchored to.
    oct_index: i32,
    oct_anchor: f32,
    oct_pending: i32,
    oct_pending_hops: u32,
    conf: f32,
    voicing: Voicing,
    /// Last hop's render numbers, for the envelope diagnostic only: partial count, the amplitude sum the trim
    /// promised, the RMS the hop actually carried before the trim, the input RMS it was trimmed to, and the gain.
    dbg: (u16, f32, f32, f32, f32, f32),
    f0_hist: [f32; F0_HISTORY],
    f0_hist_w: usize,
    recent: [f32; 5],
    recent_w: usize,
    marks: [u64; MAX_MARKS],
    mark_n: usize,
    prev_mark: u64,
    amps: [f32; MAX_PARTIALS],
    phase: [f32; MAX_PARTIALS],
    jit: f32,
    shim: f32,
    tremor_phase: f32,
    rng: u32,
    noise_lp: f32,
    noise_gain: f32,
    noise_gain_prev: f32,
    /// Running frame energy, so a frame with no level can be rejected before its pitch estimate reaches the
    /// history. Without this, silence and fricatives inject invented lags into the two-second median.
    level_env: f32,
    /// Smoothed output pitch and smoothed level trim, both 30 ms one-poles.
    f0_smooth: f32,
    level: f32,
    /// Whether the partial phases have been anchored to a glottal mark since the last unvoiced stretch.
    anchored: bool,
}

impl CastingEngine {
    /// Build the engine for a Cast. `seed` fixes the noise and the perturbation streams, so two engines with the
    /// same seed produce bit-identical output for bit-identical input (T5).
    pub fn new(cast: Cast, seed: u32) -> Self {
        let mut window = [0.0f32; WIN];
        for (n, w) in window.iter_mut().enumerate() {
            *w = 0.5 - 0.5 * (2.0 * PI * n as f32 / WIN as f32).cos();
        }
        let mut tw_re = [0.0f32; FFT_N / 2];
        let mut tw_im = [0.0f32; FFT_N / 2];
        for (k, (re, im)) in tw_re.iter_mut().zip(tw_im.iter_mut()).enumerate() {
            let a = -2.0 * PI * k as f32 / FFT_N as f32;
            *re = a.cos();
            *im = a.sin();
        }
        let mut out = [0.0f32; OUT_RING];
        // The warm queue: exactly RING_DEPTH zeros, so the first rendered hop lands after the reported delay and
        // the device never underruns on the first callback (spec 2.8).
        for v in out.iter_mut().take(RING_DEPTH) {
            *v = 0.0;
        }
        Self {
            cast,
            mode: TestMode::Resynthesis,
            latency_samples: RING_DEPTH,
            hist: [0.0; IN_RING],
            pos: 0,
            out,
            out_w: RING_DEPTH % OUT_RING,
            out_r: 0,
            out_len: RING_DEPTH,
            last_out: 0.0,
            re: [0.0; FFT_N],
            im: [0.0; FFT_N],
            tw_re,
            tw_im,
            window,
            env: [0.0; N_ENV],
            fine: [0.0; ENV_FINE],
            f0: 0.0,
            f0_m: 0.0,
            f0_stable: 0.0,
            hold_hops: 0,
            oct_index: 0,
            oct_anchor: 0.0,
            oct_pending: 0,
            oct_pending_hops: 0,
            f0_ref: 0.0,
            conf: 0.0,
            voicing: Voicing::Unvoiced,
            dbg: (0, 0.0, 0.0, 0.0, 0.0, 0.0),
            f0_hist: [0.0; F0_HISTORY],
            f0_hist_w: 0,
            recent: [0.0; 5],
            recent_w: 0,
            marks: [0; MAX_MARKS],
            mark_n: 0,
            prev_mark: 0,
            amps: [0.0; MAX_PARTIALS],
            phase: [0.0; MAX_PARTIALS],
            jit: 0.0,
            shim: 0.0,
            tremor_phase: 0.0,
            rng: seed | 1,
            noise_lp: 0.0,
            noise_gain: 0.0,
            noise_gain_prev: 0.0,
            level_env: 0.0,
            f0_smooth: 0.0,
            level: 0.0,
            anchored: false,
        }
    }

    /// Test-only view of the tracker's own decision, so a gate can say whether a quiet output block was the
    /// engine choosing "unvoiced" or something else. Not part of the engine's surface.
    pub fn debug_state(&self) -> (f32, f32, f32, bool) {
        (self.f0, self.f0_m, self.f0_ref, self.voicing == Voicing::Voiced)
    }

    /// Test-only: the last hop's partial count, promised RMS, realised pre-trim RMS, input RMS, trim gain and the
    /// pitch the partials were placed at.
    pub fn hop_debug(&self) -> (u16, f32, f32, f32, f32, f32) {
        self.dbg
    }

    pub fn set_mode(&mut self, mode: TestMode) {
        self.mode = mode;
    }

    pub fn cast(&self) -> Cast {
        self.cast
    }

    /// Swap the Cast. The 12 ms parameter slew (spec 2.7) is BORE-stage work: stage one holds one Cast for the
    /// life of the engine, and this exists so the shape is right when the slew lands.
    pub fn set_cast(&mut self, cast: Cast) {
        self.cast = cast;
    }

    /// The octave the track sits in, changed only after `OCT_HOLD_HOPS` of agreement. The pitch value itself is
    /// untouched by this: it is bookkeeping about which octave the render is in, not a filter on the contour.
    pub fn octave_index(&self) -> i32 {
        self.oct_index
    }

    /// The five-frame median pitch of the last frame analysed, 0.0 while unvoiced.
    pub fn pitch_hz(&self) -> f32 {
        self.f0_m
    }

    pub fn confidence(&self) -> f32 {
        self.conf
    }

    pub fn voicing(&self) -> Voicing {
        self.voicing
    }

    /// Any block size, including 1 and 4096. Never returns fewer samples than it was asked for, never panics on a
    /// dry ring, never allocates.
    pub fn process(&mut self, input: &[f32], output: &mut [f32]) {
        let n = input.len().min(output.len());
        let mut i = 0;
        while i < n {
            // Cut the block on hop boundaries so the work per frame never depends on the block size.
            let take = (HOP - (self.pos as usize) % HOP).min(n - i);
            for &x in &input[i..i + take] {
                let w = (self.pos as usize) % IN_RING;
                self.hist[w] = x;
                self.pos += 1;
                // A frame runs on every hop boundary once one full window exists. That is the whole trigger: no
                // sample counter that can drift, and nothing that depends on how the caller chunked the input.
                if (self.pos as usize).is_multiple_of(HOP) && self.pos as usize >= WIN {
                    self.frame();
                }
            }
            self.drain(&mut output[i..i + take]);
            i += take;
        }
    }

    fn drain(&mut self, out: &mut [f32]) {
        for o in out.iter_mut() {
            if self.out_len == 0 {
                // The branch that must exist and must not panic: repeat the last sample, never the microphone.
                *o = self.last_out;
                continue;
            }
            *o = self.out[self.out_r];
            self.out_r = (self.out_r + 1) % OUT_RING;
            self.out_len -= 1;
            self.last_out = *o;
        }
    }

    fn push_hop(&mut self, hop: &[f32; HOP]) {
        for &v in hop.iter() {
            self.out[self.out_w] = v;
            self.out_w = (self.out_w + 1) % OUT_RING;
            if self.out_len < OUT_RING {
                self.out_len += 1;
            }
        }
    }

    /// One hop of work: called once per HOP samples, once a full analysis window exists.
    fn frame(&mut self) {
        let s = self.pos - WIN as u64;
        if self.mode == TestMode::Framing {
            let mut hop = [0.0f32; HOP];
            for (k, v) in hop.iter_mut().enumerate() {
                *v = self.sample(s + k as u64);
            }
            self.push_hop(&hop);
            return;
        }
        self.probe(s);
        let hop = self.render(s);
        self.push_hop(&hop);
    }

    /// A sample from the input history. Indices before the start of the session read as silence, which is what
    /// they are: the pitch window reaches back further than the analysis window by design.
    fn sample(&self, abs: u64) -> f32 {
        if abs >= self.pos {
            return 0.0;
        }
        self.hist[(abs as usize) % IN_RING]
    }

    /// The same, for a signed index: the pitch window reaches back before the start of the session, and that
    /// history is silence rather than an error.
    fn sample_at(&self, abs: i64) -> f32 {
        if abs < 0 {
            0.0
        } else {
            self.sample(abs as u64)
        }
    }

    fn sample_before(&self, abs: u64, back: u64) -> f32 {
        if abs < back {
            0.0
        } else {
            self.sample(abs - back)
        }
    }

    // ---- PROBE: envelope (spec 3.1 step 1), pitch (2.2), marks (2.4) ----

    fn probe(&mut self, s: u64) {
        self.envelope(s);
        self.pitch(s);
        self.marks_in_window(s);
    }

    /// Spectral envelope on the 65-point log grid, from a cepstrally liftered 1024-point spectrum, then
    /// Catmull-Rom upsampled to 257 points. One envelope feeds every branch, so the harmonics and the noise
    /// cannot disagree about where a formant is.
    fn envelope(&mut self, s: u64) {
        for n in 0..WIN {
            self.re[n] = self.sample(s + n as u64) * self.window[n];
            self.im[n] = 0.0;
        }
        self.fft(false);
        // Natural log of the magnitude, then the real cepstrum through the same FFT.
        for k in 0..FFT_N {
            let m = (self.re[k] * self.re[k] + self.im[k] * self.im[k]).sqrt();
            self.re[k] = (m + 1e-12).ln();
            self.im[k] = 0.0;
        }
        self.fft(true);
        // Lifter: keep the low quefrencies (the formants and the overall slope), drop the pitch ripple.
        for v in self.re[LIFTER..FFT_N - LIFTER].iter_mut() {
            *v = 0.0;
        }
        self.fft(false);
        // Back in the log-magnitude domain, offset so a value reads as an amplitude in the signal's own units.
        for j in 0..N_ENV {
            let f = ENV_F_LO * (ENV_F_HI / ENV_F_LO).powf(j as f32 / (N_ENV - 1) as f32);
            let bin = f * FFT_N as f32 / FS as f32;
            let i0 = (bin as usize).min(NBINS - 1);
            let fr = bin - i0 as f32;
            let a = self.re[i0];
            let b = self.re[(i0 + 1).min(FFT_N - 1)];
            // 20*log10 of a natural log is 20/ln(10) = 8.6859.
            self.env[j] = (a + (b - a) * fr) * 8.685_889 + WINDOW_GAIN_DB;
        }
        catmull_rom(&self.env, &mut self.fine);
    }

    /// Envelope in dB at a frequency, read off the 257-point curve.
    fn env_at(&self, f: f32) -> f32 {
        let x = (f.max(ENV_F_LO) / ENV_F_LO).ln() / (ENV_F_HI / ENV_F_LO).ln() * (ENV_FINE - 1) as f32;
        let i = (x as usize).min(ENV_FINE - 2);
        let fr = x - i as f32;
        self.fine[i] + (self.fine[i + 1] - self.fine[i]) * fr
    }

    /// Decimated YIN over PITCH_WIN (spec 2.2): the coarse search runs on the signal decimated by four, the
    /// winner is refined at full rate, then octave continuity and a five-frame median clean the track.
    fn pitch(&mut self, s: u64) {
        const DEC: usize = 4;
        const W: usize = PITCH_WIN / DEC;
        // The pitch window ends with the analysis window, so it reaches 896 samples further back than the frame.
        let base = s as i64 + WIN as i64 - PITCH_WIN as i64;
        let mut x = [0.0f32; W];
        for (n, v) in x.iter_mut().enumerate() {
            // Average the block rather than take every fourth sample: plain decimation folds everything above
            // 6 kHz back into the band the tracker reads, and on his fricatives that is enough to lose the track.
            let mut acc = 0.0f32;
            for d in 0..DEC {
                acc += self.sample_at(base + (n * DEC + d) as i64);
            }
            *v = acc / DEC as f32;
        }
        let lag_lo = 30usize; // 400 Hz at 12 kHz
        let lag_hi = (W / 2).min(172); // 69.8 Hz at 12 kHz
        let mut d = [0.0f32; W / 2 + 1];
        for tau in 1..=lag_hi {
            let mut acc = 0.0f32;
            for j in 0..W - tau {
                let t = x[j] - x[j + tau];
                acc += t * t;
            }
            d[tau] = acc;
        }
        let mut cmnd = [1.0f32; W / 2 + 1];
        let mut run = 0.0f32;
        for tau in 1..=lag_hi {
            run += d[tau];
            cmnd[tau] = if run > 0.0 { d[tau] * tau as f32 / run } else { 1.0 };
        }
        let mut best = lag_lo;
        for tau in lag_lo..=lag_hi {
            if cmnd[tau] < cmnd[best] {
                best = tau;
            }
        }
        // Spectral octave check. The difference curve cannot tell a fundamental from a strong second harmonic: a
        // frame whose H2 is loudest dips just as hard at half the period. The spectrum can. Each candidate is
        // scored by the energy it predicts, summed over its own first five harmonics with a 1/k weight so the
        // fundamental dominates, and the pitch is halved only when the lower candidate explains the frame
        // markedly better. Halving only: the failure this exists for is a voice read an octave high, and the
        // reverse case would need evidence the engine does not have.
        let goertzel = |f: f32| -> f32 {
            if f <= 20.0 || f >= FS as f32 * 0.45 {
                return 0.0;
            }
            let w = 2.0 * PI * f / FS as f32;
            let c = 2.0 * w.cos();
            let (mut s1, mut s2) = (0.0f32, 0.0f32);
            for j in 0..PITCH_WIN {
                let v = self.sample_at(base + j as i64);
                let s0 = v + c * s1 - s2;
                s2 = s1;
                s1 = s0;
            }
            (s1 * s1 + s2 * s2 - c * s1 * s2).max(0.0).sqrt()
        };
        let series = |f: f32| -> f32 {
            let mut acc = 0.0f32;
            for k in 1..=5 {
                acc += goertzel(f * k as f32) / k as f32;
            }
            acc
        };
        let f_hi = FS as f32 / (best * DEC) as f32;
        if f_hi / 2.0 >= 50.0 {
            let (hi_score, lo_score) = (series(f_hi), series(f_hi / 2.0));
            if lo_score > 1.15 * hi_score && best * 2 <= W / 2 {
                best *= 2;
            }
        }
        // Once the track is in an octave, that octave is the anchor. A candidate exactly an octave away has to beat
        // the held octave on the spectral evidence by a much wider margin than the initial decision needs, because a
        // change of octave is the expensive mistake: a man does not move a whole octave and hold it mid-sentence. If
        // it does not clear the margin, the pitch is folded back to the held octave and the character stays put.
        {
            let f_pick = FS as f32 / (best * DEC) as f32;
            if self.oct_anchor > 0.0 && f_pick > 0.0 {
                let r = f_pick / self.oct_anchor;
                let held = if (1.7..2.3).contains(&r) {
                    f_pick * 0.5
                } else if (0.43..0.59).contains(&r) {
                    f_pick * 2.0
                } else {
                    0.0
                };
                if held >= 50.0 && held < FS as f32 * 0.45 {
                    let (cand, keep) = (series(f_pick), series(held));
                    if cand < OCT_MARGIN * keep {
                        let lag = (FS as f32 / held).round() as usize / DEC;
                        best = lag.clamp(lag_lo, lag_hi);
                    }
                }
            }
        }
        let conf = (1.0 - cmnd[best.min(lag_hi)]).clamp(0.0, 1.0);
        // Refine at full rate over three lags around the coarse winner, on the full-rate pitch window.
        let centre = best * DEC;
        let mut fine_lag = centre as f32;
        let mut fine_d = f32::MAX;
        for lag in centre.saturating_sub(DEC)..=centre + DEC {
            if lag == 0 || lag >= PITCH_WIN - 1 {
                continue;
            }
            let mut acc = 0.0f32;
            for j in 0..PITCH_WIN - lag {
                let t = self.sample_at(base + j as i64) - self.sample_at(base + (j + lag) as i64);
                acc += t * t;
            }
            if acc < fine_d {
                fine_d = acc;
                fine_lag = lag as f32;
            }
        }
        // Reject the estimate when the frame cannot support it, before it reaches the history. A frame with no
        // dip, a fricative, or a frame near silence all produce a lag; storing those is what pollutes the five-frame
        // median and the two-second reference, and on real speech it is the difference between a tracker that
        // follows him and one that reports a smear two octaves wide.
        let mut frame_e = 0.0f32;
        let mut zc = 0usize;
        for (i, v) in x.iter().enumerate() {
            frame_e += v * v;
            if i > 0 && (x[i - 1] < 0.0) != (*v < 0.0) {
                zc += 1;
            }
        }
        let frame_e = frame_e / W as f32;
        self.level_env = if self.level_env <= 0.0 { frame_e } else { 0.948 * self.level_env + 0.052 * frame_e };
        let zcr = zc as f32 / W as f32;
        let mut f0 = FS as f32 / fine_lag;
        if !(50.0..=500.0).contains(&f0) {
            f0 = 0.0;
        }
        if cmnd[best] > 0.5 || zcr > 0.2 || frame_e < 0.02 * self.level_env {
            f0 = 0.0;
        }
        // Octave continuity: a jump of more than six semitones moves to the octave the previous track agrees with.
        if f0 > 0.0 && self.f0 > 0.0 {
            let jump = 12.0 * (f0 / self.f0).log2();
            if jump.abs() > 6.0 {
                let alt = if jump > 0.0 { f0 * 0.5 } else { f0 * 2.0 };
                if (50.0..=500.0).contains(&alt) && (12.0 * (alt / self.f0).log2()).abs() < jump.abs() {
                    f0 = alt;
                }
            }
        }
        f0 = floor_hold(f0, &mut self.f0_stable, &mut self.hold_hops);
        // Hysteresis on the octave decision, and only on that: the pitch value above passes through untouched, so
        // intonation and contour are exactly what the tracker produced. What is delayed is the decision about which
        // octave the track sits in. A change is committed only after the new octave has been held for 120 ms, so a
        // tracking artefact of a frame or two cannot move the character, and a change that does survive 120 ms is a
        // real sustained octave change and is reported as one.
        // The hold counts the frames the engine itself calls voiced, so 120 ms means the same thing on both sides of
        // the gate: a frame that carries a pitch but not enough confidence to be voiced does not advance it.
        if f0 > 0.0 && conf >= VOICED_CONF {
            if self.oct_anchor <= 0.0 {
                self.oct_anchor = f0;
            } else {
                // An octave, not just a big interval: only a ratio near two counts as a candidate change, so
                // ordinary intonation (which on clip1 swings more than six semitones) cannot move the index.
                let r = f0 / self.oct_anchor;
                let k = if r > 1.7 {
                    1
                } else if r < 0.59 {
                    -1
                } else {
                    0
                };
                if k == 0 {
                    self.oct_pending = 0;
                    self.oct_pending_hops = 0;
                    self.oct_anchor = 0.9 * self.oct_anchor + 0.1 * f0;
                } else {
                    if k == self.oct_pending {
                        self.oct_pending_hops += 1;
                    } else {
                        self.oct_pending = k;
                        self.oct_pending_hops = 1;
                    }
                    if self.oct_pending_hops >= OCT_HOLD_HOPS {
                        self.oct_index += self.oct_pending;
                        self.oct_anchor = f0;
                        self.oct_pending = 0;
                        self.oct_pending_hops = 0;
                    }
                }
            }
        } else {
            self.oct_pending = 0;
            self.oct_pending_hops = 0;
        }
        self.f0 = f0;
        self.recent[self.recent_w] = f0;
        self.recent_w = (self.recent_w + 1) % 5;
        self.f0_m = median5(&self.recent);
        // The two-second reference is a median of the same quantity the render is driven by, not of the raw
        // estimates: the output pitch is f0_ratio * F0_REF_SRC * (f0_m / m) ^ E, so if m is a median of the raw
        // values and the octave anchor has folded some of those, the ratio is not centred on one and the output
        // inherits the disagreement. Measured on clip3 that was a median 4.5 percent high, which is a different
        // voice colour than the one that was cast.
        self.f0_hist[self.f0_hist_w] = self.f0_m;
        self.f0_hist_w = (self.f0_hist_w + 1) % F0_HISTORY;
        self.f0_ref = self.median_2s();
        self.conf = conf;
        self.voicing = if self.f0_m > 0.0 && conf >= VOICED_CONF { Voicing::Voiced } else { Voicing::Unvoiced };
    }

    fn median_2s(&self) -> f32 {
        let mut bins = [0u16; MED_BINS];
        let mut n = 0u32;
        for v in self.f0_hist.iter() {
            if *v <= 0.0 {
                continue;
            }
            let b = ((*v - MED_LO) / MED_STEP) as isize;
            if b >= 0 && (b as usize) < MED_BINS {
                bins[b as usize] += 1;
                n += 1;
            }
        }
        if n == 0 {
            return 0.0;
        }
        let half = n / 2;
        let mut acc = 0u32;
        for (i, c) in bins.iter().enumerate() {
            acc += *c as u32;
            if acc > half {
                return MED_LO + (i as f32 + 0.5) * MED_STEP;
            }
        }
        MED_LO
    }

    /// Glottal closure instants in this window (spec 2.4): predict one period ahead from the last mark, refine
    /// against the steepest slope of the input band-passed 300 Hz to 4 kHz, keep the prediction if the
    /// refinement ran away.
    fn marks_in_window(&mut self, s: u64) {
        self.mark_n = 0;
        if self.voicing == Voicing::Unvoiced || self.f0_m <= 0.0 {
            return;
        }
        let period = FS as f32 / self.f0_m;
        let mut last = if self.prev_mark > 0 { self.prev_mark as f32 } else { s as f32 };
        let start = s as f32;
        let end = (s + WIN as u64) as f32;
        let mut p = last + period;
        // Skip the part of the window before its start: a mark that is already behind the window is not placed
        // again, and the loop must always move forward.
        while p < start {
            p += period;
        }
        while p < end && self.mark_n < MAX_MARKS {
            {
                let centre = p as i64;
                let reach = (0.3 * period) as i64;
                let mut best_i = centre;
                let mut best = -1.0f32;
                for i in (centre - reach).max(10)..=centre + reach {
                    let i = i as u64;
                    if i >= self.pos {
                        continue;
                    }
                    // Difference of boxes: a 4-tap band-pass at 300 Hz to 4 kHz, no biquad (spec 2.4).
                    let bp = |n: u64| -> f32 {
                        let a = self.sample(n) + self.sample_before(n, 1) + self.sample_before(n, 2) + self.sample_before(n, 3);
                        let b = self.sample_before(n, 6) + self.sample_before(n, 7) + self.sample_before(n, 8) + self.sample_before(n, 9);
                        (a - b) * 0.25
                    };
                    let slope = (bp(i) - bp(i - 1)).abs();
                    if slope > best {
                        best = slope;
                        best_i = i as i64;
                    }
                }
                let refined = best_i as f32;
                let chosen = if (refined - p).abs() > 0.35 * period { p } else { refined };
                self.marks[self.mark_n] = chosen.max(0.0) as u64;
                self.mark_n += 1;
                last = chosen;
            }
            let next = last + period;
            if next <= p {
                break;
            }
            p = next;
        }
    }

    // ---- WEAVE (spec 2.3, 2.5) ----

    fn render(&mut self, s: u64) -> [f32; HOP] {
        let mut hop = [0.0f32; HOP];
        // Output pitch: the Cast's ratio, the 120 Hz reference and the excursion exponent, clamped an octave
        // either way from nominal so no Cast can run off the rails.
        let nominal = F0_REF_SRC * self.cast.f0_ratio;
        // The reference is the median of the same powered quantity the render divides by: median(v^E) equals
        // median(v)^E for any monotone map, so the powered median is one powf here rather than one per history
        // entry. The 70 Hz floor and the F0_REF_SRC fallback are applied to the linear value first.
        let e = self.cast.excursion_scale;
        let m = if self.f0_ref > 0.0 { self.f0_ref.max(70.0) } else { F0_REF_SRC }.powf(e);
        let mut f0_out = nominal;
        if self.voicing == Voicing::Voiced && self.f0_m > 0.0 {
            f0_out = self.cast.f0_ratio * F0_REF_SRC * (self.f0_m.powf(e) / m);
            let lo = nominal * 2f32.powf(-F0_OCTAVE_LIMIT / 12.0);
            let hi = nominal * 2f32.powf(F0_OCTAVE_LIMIT / 12.0);
            f0_out = f0_out.clamp(lo, hi);
        }
        // Perturbation: two AR(1) streams, period and amplitude, from the Cast.
        let r = self.next_rand();
        let s2 = self.next_rand();
        let g = |u: f32| (u - 0.5) * 3.464_101_6; // uniform to unit variance without a log or a sqrt per hop
        self.jit = self.cast.rho * self.jit + (1.0 - self.cast.rho) * g(r);
        self.shim = self.cast.rho * self.shim + (1.0 - self.cast.rho) * g(s2);
        if self.cast.tremor_hz > 0.0 {
            self.tremor_phase += self.cast.tremor_hz * HOP as f32 / FS as f32;
            if self.tremor_phase >= 1.0 {
                self.tremor_phase -= 1.0;
            }
        }
        let tremor = 1.0 + self.cast.tremor_depth * (2.0 * PI * self.tremor_phase).sin();
        let jitter = 1.0 + self.cast.jitter * self.jit;
        let shimmer = 1.0 + self.cast.shimmer * self.shim;
        // Pitch smoothing. The tracker's per-hop estimate carries a few tenths of a semitone of noise, and a
        // piecewise-constant pitch per hop turns that into audible shimmer on a sustained vowel. A 30 ms one-pole
        // (the constant the spec's own trims use) removes frame-rate noise and leaves intonation alone, because
        // intonation moves an order of magnitude slower than the frame rate.
        if self.voicing == Voicing::Voiced {
            if self.f0_smooth <= 0.0 {
                self.f0_smooth = f0_out;
            } else {
                self.f0_smooth = 0.837 * self.f0_smooth + 0.163 * f0_out;
            }
            f0_out = self.f0_smooth;
        } else {
            self.f0_smooth = 0.0;
        }
        let f0_syn = (f0_out * jitter * tremor).clamp(20.0, 2000.0);

        // Partials and their amplitudes for this hop.
        let n_part = ((F0_MAX_HZ / f0_syn) as usize).clamp(1, MAX_PARTIALS);
        let mut rms = 0.0f32;
        for k in 1..=n_part {
            let a = 10f32.powf(self.env_at(k as f32 * f0_syn) / 20.0) * shimmer;
            self.amps[k - 1] = a;
            rms += a * a;
        }
        let rms = (rms * 0.5).sqrt().max(1e-9);
        // The level the harmonic sum should have, from the amplitudes alone. The trim below uses this rather than
        // the realised hop's RMS: right after a re-anchor every partial starts at zero phase, so the first hop of a
        // phrase genuinely carries less energy than its amplitudes promise, and a trim measured on it would then
        // overdrive the next hundred milliseconds.
        let expected_rms = rms;
        let noise_amp = if self.cast.noise_db <= -100.0 { 0.0 } else { rms * 10f32.powf(self.cast.noise_db / 20.0) };
        // Coarse noise shape: one band from the envelope, smoothed per hop, and a one-pole so it is hiss and not
        // white hash. Stage two replaces this with the same 257-point curve the harmonics read.
        self.noise_gain_prev = self.noise_gain;
        self.noise_gain = 10f32.powf(self.env_at(4000.0) / 20.0);

        // Phase rule (spec 2.5, revised Dec 9): every partial is anchored to zero phase at the frame's first
        // glottal mark, then runs continuously for the rest of the frame. The earlier rule reset every partial at
        // every mark, which snaps the fundamental back by whatever fraction of a cycle the Cast's pitch ratio
        // leaves over: with a fractional ratio that is a phase discontinuity once per input period, and its size
        // moves with his intonation. That is audible wobble, so the per-mark reset is withdrawn and the mark is a
        // frame anchor only.
        let mut mk_i = 0usize;
        let mut current = if self.prev_mark > 0 && self.prev_mark <= s { self.prev_mark } else { s };
        while mk_i < self.mark_n && self.marks[mk_i] <= s {
            current = self.marks[mk_i];
            mk_i += 1;
        }
        // The anchor is set once, when the engine starts voicing after silence, and never again: from there the
        // phases accumulate. Re-anchoring per frame would put the snap back at the frame rate instead of the mark
        // rate, because the anchor moves by one input period while the output period is the Cast's ratio of it.
        if self.voicing == Voicing::Voiced && !self.anchored {
            let anchor = s.saturating_sub(current) as f32;
            for k in 1..=n_part {
                let ph = k as f32 * f0_syn * anchor / FS as f32;
                self.phase[k - 1] = ph - ph.floor();
            }
            self.anchored = true;
        } else if self.voicing == Voicing::Unvoiced {
            self.anchored = false;
            // The level trim is forgotten across silence too: a gain carried over from before a pause is stale by
            // however loud the next syllable is, and the smoother would spend two blocks catching up on the first
            // voiced hop.
            self.level = 0.0;
        }
        for n in s..s + HOP as u64 {
            while mk_i < self.mark_n && self.marks[mk_i] <= n {
                current = self.marks[mk_i];
                mk_i += 1;
            }
            let mut v = 0.0f32;
            if self.voicing == Voicing::Voiced {
                for k in 1..=n_part {
                    let inc = k as f32 * f0_syn / FS as f32;
                    let mut ph = self.phase[k - 1] + inc;
                    if ph >= 1.0 {
                        ph -= 1.0;
                    }
                    self.phase[k - 1] = ph;
                    v += self.amps[k - 1] * sin_turns(ph);
                }
            }
            if noise_amp > 0.0 {
                let white = self.next_rand() * 2.0 - 1.0;
                self.noise_lp = 0.985 * self.noise_lp + 0.015 * white;
                let shaped = self.noise_lp * (1.0 / 0.015f32.sqrt()).min(8.0);
                let gain = self.noise_gain_prev + (self.noise_gain - self.noise_gain_prev) * 0.25;
                let mut nz = shaped * gain;
                if self.voicing == Voicing::Voiced && self.cast.noise_mod_depth > 0.0 {
                    let d = self.cast.noise_mod_depth;
                    let am = 1.0 - 0.5 * d + 0.5 * d * sin_turns(ph_of(n, current, f0_syn));
                    nz *= am;
                }
                v += nz * noise_amp;
            }
            hop[(n - s) as usize] = v;
        }
        // Level match. The envelope is a smoothed spectrum, so summing its harmonics lands systematically below
        // the source: the 5 ms lifter flattens the formant peaks, and every partial follows the flattened curve.
        // A Cast must not change how loud he is, so the hop is trimmed to the input frame's own RMS, smoothed
        // over 30 ms so the trim cannot chatter. Unvoiced frames are left alone: this stage renders them as
        // silence by design, and a level trim must not try to make silence as loud as speech.
        if self.voicing == Voicing::Voiced {
            let mut ri = 0.0f32;
            for v in hop.iter() {
                ri += v * v;
            }
            let realised = (ri / HOP as f32).sqrt();
            // The hop's own input samples, not the whole analysis window: the window reaches 21 ms back, and a
            // trim that follows a level 21 ms behind the audio it is trimming shows up as an envelope error.
            let mut ei = 0.0f32;
            for n in 0..HOP {
                let v = self.sample(s + n as u64);
                ei += v * v;
            }
            let in_rms = (ei / HOP as f32).sqrt();
            let out_rms = (expected_rms * expected_rms + 0.5 * noise_amp * noise_amp).sqrt();
            if in_rms > 1e-7 && out_rms > 1e-9 {
                let target = (in_rms / out_rms).clamp(0.05, 20.0);
                // Two things keep the trim from becoming its own artefact: the target is smoothed over 10 ms, so
                // the gain cannot follow the hop-to-hop fluctuation of the rendered hop's own RMS, and the gain
                // ramps across the hop instead of stepping at the boundary, because a step once per hop is a
                // 188 Hz amplitude modulation the source does not have.
                // 10 ms smoothing on the target, and the gain ramped across the hop so there is no step at the
                // boundary. Measured both ways: following the target exactly made the pitch worse without making
                // the envelope better, so the smoother stays.
                // 10 ms. Measured on the real clip: instantaneous 2.05 dB, 3 ms 2.04, 10 ms 1.83, 20 ms 2.08, so
                // this is the best of the four and the sweep is closed.
                let target = if self.level <= 0.0 { target } else { 0.587 * self.level + 0.413 * target };
                let prev = if self.level <= 0.0 { target } else { self.level };
                for (n, v) in hop.iter_mut().enumerate() {
                    *v *= prev + (target - prev) * (n + 1) as f32 / HOP as f32;
                }
                self.level = target;
                self.dbg = (n_part as u16, out_rms, realised, in_rms, target, f0_syn);
            }
        }
        if self.mark_n > 0 {
            self.prev_mark = self.marks[self.mark_n - 1];
        } else {
            self.prev_mark = current;
        }
        hop
    }

    fn next_rand(&mut self) -> f32 {
        // xorshift32: cheap, deterministic, and the same on every platform.
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        (x >> 8) as f32 / 16_777_216.0
    }

    // ---- FFT: radix 2, in place, on self.re / self.im ----

    fn fft(&mut self, inverse: bool) {
        let n = FFT_N;
        let mut j = 0usize;
        for i in 1..n {
            let mut bit = n >> 1;
            while j & bit != 0 {
                j ^= bit;
                bit >>= 1;
            }
            j |= bit;
            if i < j {
                self.re.swap(i, j);
                self.im.swap(i, j);
            }
        }
        let mut len = 2usize;
        while len <= n {
            let half = len / 2;
            let step = n / len;
            for i in (0..n).step_by(len) {
                for k in 0..half {
                    let (wr, wi) = (self.tw_re[k * step], self.tw_im[k * step]);
                    let (wr, wi) = if inverse { (wr, -wi) } else { (wr, wi) };
                    let a = i + k;
                    let b = a + half;
                    let xr = self.re[b] * wr - self.im[b] * wi;
                    let xi = self.re[b] * wi + self.im[b] * wr;
                    self.re[b] = self.re[a] - xr;
                    self.im[b] = self.im[a] - xi;
                    self.re[a] += xr;
                    self.im[a] += xi;
                }
            }
            len <<= 1;
        }
        if inverse {
            let inv = 1.0 / n as f32;
            for i in 0..n {
                self.re[i] *= inv;
                self.im[i] *= inv;
            }
        }
    }
}

/// Phase in turns of the most recent mark at sample `n`, for the noise branch's amplitude modulation.
fn ph_of(n: u64, mark: u64, f0: f32) -> f32 {
    let t = n.saturating_sub(mark) as f32 * f0 / FS as f32;
    t - t.floor()
}

/// The 70 Hz floor and its bounded hold (D-25), as a pure function of one hop's estimate and the hold state so the
/// behaviour can be unit-tested against a sequence of estimates and not only through a recording.
///
/// Under the floor the estimate is a guess, and a guess must not move the character: hold the last pitch at or above
/// the floor, so a dropped voice cannot flip the output. The hold is bounded at `HOLD_HOPS` (200 ms), then it settles
/// at the floor and stays there until an estimate at or above the floor comes back, which resets the hold at once.
/// An unbounded hold would freeze the render at the last pitch above the floor while a genuinely sustained low note
/// went on moving under it, which is a stuck character rather than a predictable one.
fn floor_hold(f0: f32, stable: &mut f32, held: &mut u32) -> f32 {
    if f0 > 0.0 && f0 < F0_FLOOR {
        if *stable > 0.0 && *held < HOLD_HOPS {
            *held += 1;
            return *stable;
        }
        // Settled: saturate the counter rather than clearing it, or the next frame would start holding the old
        // pitch again and the output would alternate between the last stable pitch and the floor every 200 ms.
        *held = HOLD_HOPS;
        return F0_FLOOR;
    }
    *held = 0;
    if f0 >= F0_FLOOR {
        *stable = f0;
    }
    f0
}

fn median5(v: &[f32; 5]) -> f32 {
    let mut a = *v;
    for i in 1..5 {
        let mut j = i;
        while j > 0 && a[j - 1] > a[j] {
            a.swap(j - 1, j);
            j -= 1;
        }
    }
    a[2]
}

/// Catmull-Rom from the 65-point log grid to the 257-point one; the 65 points land on every fourth fine point.
fn catmull_rom(src: &[f32; N_ENV], dst: &mut [f32; ENV_FINE]) {
    let n = N_ENV as f32;
    for (i, slot) in dst.iter_mut().enumerate() {
        let x = i as f32 / (ENV_FINE - 1) as f32 * (n - 1.0);
        let i1 = x.floor() as isize;
        let t = x - i1 as f32;
        let p0 = src[(i1 - 1).clamp(0, N_ENV as isize - 1) as usize];
        let p1 = src[i1.clamp(0, N_ENV as isize - 1) as usize];
        let p2 = src[(i1 + 1).clamp(0, N_ENV as isize - 1) as usize];
        let p3 = src[(i1 + 2).clamp(0, N_ENV as isize - 1) as usize];
        *slot = 0.5
            * ((2.0 * p1)
                + (-p0 + p2) * t
                + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t * t
                + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t * t * t);
    }
}

/// Sine of a phase in turns, from a 2048-entry table with linear interpolation: one multiply and one add per
/// partial per sample instead of a libm call on the audio thread.
fn sin_turns(turns: f32) -> f32 {
    const N: usize = 2048;
    let x = turns - turns.floor();
    let idx = x * N as f32;
    let i = (idx as usize) & (N - 1);
    let f = idx - idx.floor();
    let a = SIN_TABLE[i];
    let b = SIN_TABLE[(i + 1) & (N - 1)];
    a + (b - a) * f
}

static SIN_TABLE: [f32; 2048] = sin_table();

const fn sin_table() -> [f32; 2048] {
    // A const fn cannot call sin(), so the table is a Taylor series at compile time: after the fold into
    // [-pi, pi], twelve terms are past f32 resolution.
    let mut t = [0.0f32; 2048];
    let mut i = 0;
    while i < 2048 {
        let mut x = 2.0 * std::f64::consts::PI * (i as f64) / 2048.0;
        while x > std::f64::consts::PI {
            x -= 2.0 * std::f64::consts::PI;
        }
        while x < -std::f64::consts::PI {
            x += 2.0 * std::f64::consts::PI;
        }
        let mut term = x;
        let mut sum = x;
        let mut n = 1.0f64;
        while n < 12.0 {
            term *= -x * x / ((2.0 * n) * (2.0 * n + 1.0));
            sum += term;
            n += 1.0;
        }
        t[i] = sum as f32;
        i += 1;
    }
    t
}

#[cfg(test)]
mod floor_tests {
    use super::*;

    #[test]
    fn hold_is_bounded_then_settles_then_resets() {
        let (mut stable, mut held) = (0.0f32, 0u32);
        for _ in 0..10 {
            assert!((floor_hold(120.0, &mut stable, &mut held) - 120.0).abs() < 1e-3);
        }
        assert_eq!(held, 0, "an estimate above the floor leaves no hold");
        for n in 0..HOLD_HOPS {
            let out = floor_hold(60.0, &mut stable, &mut held);
            assert!((out - 120.0).abs() < 1e-3, "hold frame {n} gave {out}, want the last stable pitch");
        }
        for n in 0..(4 * HOLD_HOPS) {
            let out = floor_hold(60.0, &mut stable, &mut held);
            assert!((out - F0_FLOOR).abs() < 1e-3, "settle frame {n} gave {out}, want the floor");
        }
        let out = floor_hold(118.0, &mut stable, &mut held);
        assert!((out - 118.0).abs() < 1e-3, "an estimate above the floor must pass straight through, got {out}");
        assert_eq!(held, 0, "the hold resets the moment an estimate comes back above the floor");
        assert!((stable - 118.0).abs() < 1e-3);
        let out = floor_hold(55.0, &mut stable, &mut held);
        assert!((out - 118.0).abs() < 1e-3, "the hold restarts from the new stable pitch, got {out}");
    }

    #[test]
    fn a_voice_that_starts_below_the_floor_has_nothing_to_hold() {
        let (mut stable, mut held) = (0.0f32, 0u32);
        let out = floor_hold(62.0, &mut stable, &mut held);
        assert!((out - F0_FLOOR).abs() < 1e-3, "settled at {out} with no history, want the floor");
        assert_eq!(held, HOLD_HOPS);
    }

    #[test]
    fn an_unvoiced_hop_passes_through_and_keeps_the_last_stable_pitch() {
        let (mut stable, mut held) = (0.0f32, 0u32);
        floor_hold(130.0, &mut stable, &mut held);
        let out = floor_hold(0.0, &mut stable, &mut held);
        assert_eq!(out, 0.0, "unvoiced must stay unvoiced");
        assert_eq!(held, 0);
        assert!((stable - 130.0).abs() < 1e-3);
    }
}
