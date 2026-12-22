//! Toggle B: minimum-statistics spectral floor.
//!
//! Pure and standalone on purpose: no live audio path calls it and no application default changes.
//! It is built to the module-3 contract so the pipeline can wire it in later without edits:
//!
//! - Input: the frame after A, A's per-band depth array (positive dB, 64 bands), and the VAD view.
//! - Output: the filtered frame plus the per-band gain array for metrics.
//! - 48 kHz mono f32, 480-sample frames, caller-owned buffers, fixed state, no allocation after
//!   `new()`, no locks, no IO, deterministic, `reset()`.
//! - Bypass (`Params::enabled == false`, the default) is bit-exact passthrough while the analysis
//!   state keeps updating, so switching on is immediate.
//!
//! Design (muse hum report, Toggle B):
//! - 64 log bands from the shared grid in `bands` (40 Hz to 8 kHz).
//! - Per band the noise PSD is tracked with minimum statistics over a sliding 1.5 s window of
//!   recursively smoothed band powers: no VAD needed, and the estimate still moves between phonemes.
//! - Per band gain is Wiener-style with over-subtraction 1.0, smoothed across adjacent bands and in
//!   time (50 ms attack, 200 ms release) so the floor cannot ring as musical noise.
//! - Floors: -12 dB, raised to -6 dB where A already cut more than 6 dB, and to -4 dB above 300 Hz
//!   during confident speech. The shared pre-model budget caps A depth plus B attenuation at
//!   24 dB below 300 Hz and 18 dB above it, so B can never starve a band A already worked on.
//! - Applied as a 960-point STFT over the 480-sample frame, zero-padded into a 1024-point FFT,
//!   sqrt-Hann analysis and synthesis at 50% overlap (the overlap-add sums to exactly 1).
//!
//! The output lags the input by 480 samples (10 ms). The first ~1.5 s converge while the
//! minimum-statistics window fills; the offline harness discards that span. Bin resolution at
//! 1024/48 kHz is 46.9 Hz, so the lowest log bands share a bin; the wandering tonal comb is A's job.

use crate::bands::{self, BAND_COUNT};

pub const FRAME: usize = 480;
pub const DELAY_SAMPLES: usize = 480;

const FFT: usize = 1024;
const WINDOW: usize = 960;
const BINS: usize = FFT / 2 + 1;
const POWER_SMOOTH: f32 = 0.8;
/// Bias applied to the minimum. The minimum of an already smoothed power sits far below the mean,
/// so Martin's 1.5 only bought extra speech attenuation here; 0.75 is what lands stationary
/// broadband noise at 6.1 dB down in the harness, inside the 4-8 dB the report expects.
const MIN_BIAS: f32 = 0.75;
const ATTACK: f32 = 0.818_730_7; // exp(-10 ms / 50 ms), used when the gain has to drop
const RELEASE: f32 = 0.951_229_4; // exp(-10 ms / 200 ms), used when the gain may rise
const SILENCE: f32 = 1e-20;

/// What B reads from the VAD module's output (module 1). Only these fields are needed.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Speech {
    pub speech: bool,
    /// 0..1, `clamp((energy_db - floor_db - 5) / 10)` as the addendum defines it.
    pub confidence: f32,
    pub onset: bool,
}

/// A's per-band depth contract: positive dB of attenuation, one value per band, zeros when A is off.
pub type CombDepths = [f32; BAND_COUNT];

/// Plain parameter struct. Defaults are today's behaviour: bypassed, so the frame passes untouched.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Params {
    pub enabled: bool,
    /// Deepest gain when nothing else applies.
    pub floor_db: f32,
    /// Floor where A already cut more than `comb_trigger_db`.
    pub floor_with_comb_db: f32,
    pub comb_trigger_db: f32,
    /// Floor above `speech_floor_hz` while the VAD confidence is at least `confident`.
    pub floor_speech_db: f32,
    pub speech_floor_hz: f32,
    pub confident: f32,
    /// Cap on A depth plus B attenuation, per band, before the model, above `budget_split_hz`.
    pub budget_db: f32,
    /// Cap below `budget_split_hz`: A works hardest on the hum down there and speech energy is low.
    pub budget_low_db: f32,
    pub budget_split_hz: f32,
    pub over_subtraction: f32,
    pub min_window_frames: usize,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            enabled: false,
            floor_db: -12.0,
            floor_with_comb_db: -6.0,
            comb_trigger_db: 6.0,
            floor_speech_db: -4.0,
            speech_floor_hz: 300.0,
            confident: 0.7,
            budget_db: 18.0,
            budget_low_db: 24.0,
            budget_split_hz: 300.0,
            over_subtraction: 1.0,
            min_window_frames: 150,
        }
    }
}

/// Radix-2 complex FFT in place on split arrays; `tw_i` holds the forward (negative) sine.
fn radix2(re: &mut [f32; FFT], im: &mut [f32; FFT], rev: &[u16; FFT], tw_r: &[f32; FFT / 2], tw_i: &[f32; FFT / 2], inverse: bool) {
    for i in 0..FFT {
        let j = rev[i] as usize;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= FFT {
        let half = len / 2;
        let step = FFT / len;
        for start in (0..FFT).step_by(len) {
            for k in 0..half {
                let t = k * step;
                let wr = tw_r[t];
                let wi = if inverse { -tw_i[t] } else { tw_i[t] };
                let (a, b) = (start + k, start + k + half);
                let tr = re[b] * wr - im[b] * wi;
                let ti = re[b] * wi + im[b] * wr;
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
            }
        }
        len *= 2;
    }
    if inverse {
        let scale = 1.0 / FFT as f32;
        for n in 0..FFT {
            re[n] *= scale;
            im[n] *= scale;
        }
    }
}

pub struct SpectralFloor {
    params: Params,
    ana: [f32; WINDOW],
    tail: [f32; FRAME],
    win: [f32; WINDOW],
    re: [f32; FFT],
    im: [f32; FFT],
    rev: [u16; FFT],
    tw_r: [f32; FFT / 2],
    tw_i: [f32; FFT / 2],
    edges: [(u16, u16); BAND_COUNT],
    band_of_bin: [i8; BINS],
    centre_hz: [f32; BAND_COUNT],
    smooth: [f32; BAND_COUNT],
    target: [f32; BAND_COUNT],
    gain: [f32; BAND_COUNT],
    ring: Box<[[f32; BAND_COUNT]; 150]>,
    pos: usize,
    filled: usize,
    frames: u64,
}

impl Default for SpectralFloor {
    fn default() -> Self {
        Self::new(Params::default())
    }
}

impl SpectralFloor {
    pub fn new(params: Params) -> Self {
        let mut s = Self {
            params,
            ana: [0.0; WINDOW],
            tail: [0.0; FRAME],
            win: [0.0; WINDOW],
            re: [0.0; FFT],
            im: [0.0; FFT],
            rev: [0; FFT],
            tw_r: [0.0; FFT / 2],
            tw_i: [0.0; FFT / 2],
            edges: [(0, 1); BAND_COUNT],
            band_of_bin: [-1; BINS],
            centre_hz: [0.0; BAND_COUNT],
            smooth: [0.0; BAND_COUNT],
            target: [1.0; BAND_COUNT],
            gain: [1.0; BAND_COUNT],
            ring: Box::new([[0.0; BAND_COUNT]; 150]),
            pos: 0,
            filled: 0,
            frames: 0,
        };
        for n in 0..WINDOW {
            s.win[n] = (0.5 - 0.5 * (std::f32::consts::TAU * n as f32 / WINDOW as f32).cos()).sqrt();
        }
        for k in 0..FFT / 2 {
            let a = std::f32::consts::TAU * k as f32 / FFT as f32;
            s.tw_r[k] = a.cos();
            s.tw_i[k] = -a.sin();
        }
        let bits = FFT.trailing_zeros();
        for i in 0..FFT {
            s.rev[i] = (i as u16).reverse_bits() >> (16 - bits);
        }
        for band in 0..BAND_COUNT {
            let lo = ((bands::edge_hz(band) / bands::SAMPLE_RATE * FFT as f32).round() as usize).min(BINS - 1);
            let hi = ((bands::edge_hz(band + 1) / bands::SAMPLE_RATE * FFT as f32).round() as usize).max(lo + 1).min(BINS);
            s.edges[band] = (lo as u16, hi as u16);
            s.centre_hz[band] = bands::centre_hz(band);
            for bin in lo..hi {
                s.band_of_bin[bin] = band as i8;
            }
        }
        s
    }

    pub fn params(&self) -> Params {
        self.params
    }

    /// Parameters are read at frame boundaries only, so a change never lands mid-frame.
    pub fn set_params(&mut self, params: Params) {
        self.params = params;
    }

    /// One 10 ms frame in, one 10 ms frame out. The output lags the input by `DELAY_SAMPLES`.
    pub fn process_frame(&mut self, input: &[f32], comb: &CombDepths, speech: Speech, out: &mut [f32]) -> Result<(), &'static str> {
        if input.len() != FRAME || out.len() != FRAME {
            return Err("Frame length must be 480 samples");
        }
        if input.iter().any(|x| !x.is_finite()) {
            return Err("Non-finite input");
        }
        self.ana.copy_within(FRAME.., 0);
        self.ana[FRAME..].copy_from_slice(input);
        for n in 0..WINDOW {
            self.re[n] = self.ana[n] * self.win[n];
            self.im[n] = 0.0;
        }
        for n in WINDOW..FFT {
            self.re[n] = 0.0;
            self.im[n] = 0.0;
        }
        radix2(&mut self.re, &mut self.im, &self.rev, &self.tw_r, &self.tw_i, false);
        self.update_gains(comb, speech);
        if !self.params.enabled {
            // Bypass: the analysis above still ran, the samples pass through untouched.
            out.copy_from_slice(input);
            self.tail = [0.0; FRAME];
            self.frames = self.frames.saturating_add(1);
            return Ok(());
        }
        for bin in 0..BINS {
            let band = self.band_of_bin[bin];
            let g = if band < 0 { 1.0 } else { self.gain[band as usize] };
            self.re[bin] *= g;
            self.im[bin] *= g;
        }
        for bin in 1..FFT / 2 {
            self.re[FFT - bin] = self.re[bin];
            self.im[FFT - bin] = -self.im[bin];
        }
        radix2(&mut self.re, &mut self.im, &self.rev, &self.tw_r, &self.tw_i, true);
        for n in 0..FRAME {
            out[n] = self.tail[n] + self.re[n] * self.win[n];
            self.tail[n] = self.re[FRAME + n] * self.win[FRAME + n];
        }
        self.frames = self.frames.saturating_add(1);
        Ok(())
    }

    /// Floor for one band: the deepest gain allowed once the A depth, the confident-speech rule and
    /// the shared 18 dB budget are applied.
    fn floor_for(&self, band: usize, comb: &CombDepths, speech: Speech) -> f32 {
        let p = &self.params;
        let mut floor_db = p.floor_db;
        if comb[band] > p.comb_trigger_db {
            floor_db = floor_db.max(p.floor_with_comb_db);
        }
        if speech.confidence >= p.confident && self.centre_hz[band] > p.speech_floor_hz {
            floor_db = floor_db.max(p.floor_speech_db);
        }
        let mut floor = 10f32.powf(floor_db / 20.0);
        // The shared cap is 24 dB below the split (where A carries the hum) and 18 dB above it.
        let budget = if self.centre_hz[band] <= p.budget_split_hz { p.budget_low_db } else { p.budget_db };
        let remaining = (budget - comb[band]).clamp(0.0, budget);
        if remaining < budget {
            floor = floor.max(10f32.powf(-remaining / 20.0));
        }
        floor.min(1.0)
    }

    fn update_gains(&mut self, comb: &CombDepths, speech: Speech) {
        let window = self.params.min_window_frames.clamp(1, 150);
        let slot = self.pos;
        for band in 0..BAND_COUNT {
            let (lo, hi) = self.edges[band];
            let (lo, hi) = (lo as usize, hi as usize);
            let mut sum = 0.0;
            for bin in lo..hi {
                sum += self.re[bin] * self.re[bin] + self.im[bin] * self.im[bin];
            }
            let power = sum / (hi - lo) as f32;
            self.smooth[band] = POWER_SMOOTH * self.smooth[band] + (1.0 - POWER_SMOOTH) * power;
            self.ring[slot][band] = self.smooth[band];
        }
        self.filled = (self.filled + 1).min(window);
        let mut raw = [1.0f32; BAND_COUNT];
        let mut floors = [1.0f32; BAND_COUNT];
        for band in 0..BAND_COUNT {
            let mut minimum = f32::MAX;
            for f in 0..self.filled {
                let v = self.ring[f][band];
                if v < minimum {
                    minimum = v;
                }
            }
            let noise = minimum * MIN_BIAS;
            let power = self.smooth[band];
            let floor = self.floor_for(band, comb, speech);
            floors[band] = floor;
            raw[band] = if power <= SILENCE {
                1.0
            } else if power <= self.params.over_subtraction * noise {
                floor
            } else {
                ((power - self.params.over_subtraction * noise) / power).max(floor)
            };
        }
        // Adjacent-band smoothing keeps one band from jumping alone, which is what musical noise is.
        // The floor is re-applied afterwards: the shared budget is a hard cap, smoothing cannot
        // push a band past what A already spent.
        for band in 0..BAND_COUNT {
            let left = raw[band.saturating_sub(1)];
            let right = raw[(band + 1).min(BAND_COUNT - 1)];
            self.target[band] = (0.25 * left + 0.5 * raw[band] + 0.25 * right).max(floors[band]);
        }
        for band in 0..BAND_COUNT {
            let target = self.target[band];
            let previous = self.gain[band];
            let smoothed = if target < previous {
                ATTACK * previous + (1.0 - ATTACK) * target
            } else {
                RELEASE * previous + (1.0 - RELEASE) * target
            };
            // The shared budget is a hard cap, so the floor binds after the time smoothing as well.
            // Without this a sudden jump in A's depth leaves B's slow release holding a gain deeper
            // than the cap allows for as long as the release takes to climb back.
            self.gain[band] = smoothed.max(floors[band]);
        }
        self.pos = (self.pos + 1) % window;
    }

    /// Analysis-only spectrum of one 960-sample window, with the same window and plan as the path
    /// above. Used by the offline harness and the tests; it never touches the running state.
    pub fn spectrum(&self, samples: &[f32; WINDOW], out: &mut [f32; BINS]) {
        let mut re = [0.0; FFT];
        let mut im = [0.0; FFT];
        for n in 0..WINDOW {
            re[n] = samples[n] * self.win[n];
        }
        radix2(&mut re, &mut im, &self.rev, &self.tw_r, &self.tw_i, false);
        for bin in 0..BINS {
            out[bin] = re[bin] * re[bin] + im[bin] * im[bin];
        }
    }

    pub fn band_gain(&self, band: usize) -> f32 {
        self.gain[band]
    }

    /// Positive dB of attenuation B is applying to this band right now.
    pub fn band_attenuation_db(&self, band: usize) -> f32 {
        -20.0 * self.gain[band].max(1e-6).log10()
    }

    pub fn band_range_hz(&self, band: usize) -> (f32, f32) {
        let (lo, hi) = self.edges[band];
        (lo as f32 * bands::SAMPLE_RATE / FFT as f32, hi as f32 * bands::SAMPLE_RATE / FFT as f32)
    }

    pub fn frames(&self) -> u64 {
        self.frames
    }

    pub fn reset(&mut self) {
        self.ana = [0.0; WINDOW];
        self.tail = [0.0; FRAME];
        self.re = [0.0; FFT];
        self.im = [0.0; FFT];
        self.smooth = [0.0; BAND_COUNT];
        self.target = [1.0; BAND_COUNT];
        self.gain = [1.0; BAND_COUNT];
        self.ring = Box::new([[0.0; BAND_COUNT]; 150]);
        self.pos = 0;
        self.filled = 0;
        self.frames = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Lcg(u64);

    impl Lcg {
        fn new(seed: u64) -> Self {
            Self(seed)
        }
        fn next_u32(&mut self) -> u32 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (self.0 >> 33) as u32
        }
        fn gauss(&mut self) -> f32 {
            let u1 = (self.next_u32() as f64 + 1.0) / (u32::MAX as f64 + 1.0);
            let u2 = self.next_u32() as f64 / u32::MAX as f64;
            ((-2.0 * u1.ln()).sqrt() * (std::f64::consts::TAU * u2).cos()) as f32
        }
    }

    fn white(n: usize, seed: u64, level: f32) -> Vec<f32> {
        let mut rng = Lcg::new(seed);
        (0..n).map(|_| level * rng.gauss()).collect()
    }

    fn pink(n: usize, seed: u64, level: f32) -> Vec<f32> {
        let mut rng = Lcg::new(seed);
        let (mut b0, mut b1, mut b2) = (0.0f64, 0.0f64, 0.0f64);
        (0..n)
            .map(|_| {
                let w = rng.gauss() as f64;
                b0 = 0.99765 * b0 + w * 0.0990460;
                b1 = 0.96300 * b1 + w * 0.2965164;
                b2 = 0.57000 * b2 + w * 1.0526913;
                (level as f64 * (b0 + b1 + b2 + w * 0.1848) * 0.3) as f32
            })
            .collect()
    }

    /// Wandering fundamental (46-54 Hz, 2 s period) with the measured harmonic decay.
    fn hum(n: usize, level: f32) -> Vec<f32> {
        const DB: [f32; 8] = [-7.7, -14.1, -19.0, -19.3, -23.6, -28.0, -32.0, -36.0];
        let mut phase = 0.0f64;
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            let t = i as f64 / 48000.0;
            let f0 = 50.0 + 4.0 * (std::f64::consts::TAU * t / 2.0).sin();
            phase += std::f64::consts::TAU * f0 / 48000.0;
            let mut v = 0.0f64;
            for (h, db) in DB.iter().enumerate() {
                v += 10f64.powf(*db as f64 / 20.0) * (phase * (h as f64 + 1.0)).sin();
            }
            out.push((level as f64 * v * 0.25) as f32);
        }
        out
    }

    fn mix(parts: &[&[f32]]) -> Vec<f32> {
        let n = parts.iter().map(|p| p.len()).min().unwrap();
        (0..n).map(|i| parts.iter().map(|p| p[i]).sum()).collect()
    }

    fn on() -> Params {
        Params { enabled: true, ..Params::default() }
    }

    /// Shared pre-model cap for a band: 24 dB below 300 Hz, 18 dB above it.
    fn cap_db(band: usize) -> f32 {
        if bands::centre_hz(band) <= 300.0 {
            24.0
        } else {
            18.0
        }
    }

    fn run(floor: &mut SpectralFloor, signal: &[f32], comb: &CombDepths, speech: Speech) -> (Vec<f32>, Vec<[f32; BAND_COUNT]>) {
        let mut out = Vec::with_capacity(signal.len());
        let mut gains = Vec::with_capacity(signal.len() / FRAME);
        for chunk in signal.chunks_exact(FRAME) {
            let mut y = [0.0; FRAME];
            floor.process_frame(chunk, comb, speech, &mut y).unwrap();
            out.extend_from_slice(&y);
            gains.push(floor.gain);
        }
        (out, gains)
    }

    fn rms(signal: &[f32], from: usize) -> f32 {
        let slice = &signal[from.min(signal.len())..];
        (slice.iter().map(|x| (x * x) as f64).sum::<f64>() / slice.len().max(1) as f64).sqrt() as f32
    }

    fn energy_db(signal: &[f32], from: usize, to: usize) -> f32 {
        let e: f64 = signal[from.min(signal.len())..to.min(signal.len())].iter().map(|x| (x * x) as f64).sum();
        10.0 * (e.max(1e-20) as f32).log10()
    }

    /// Spectral kurtosis per bin (stationary Gaussian noise sits at 0; sparse on/off tones push it
    /// up, which is what musical noise looks like) plus the density of isolated peaks standing 6 dB
    /// above both neighbours.
    fn artefacts(floor: &SpectralFloor, signal: &[f32], skip: usize) -> (f32, f32, f32) {
        let mut sum = vec![0.0f64; BINS];
        let mut sumsq = vec![0.0f64; BINS];
        let mut frames = 0usize;
        let mut peaks = 0usize;
        let mut counted = 0usize;
        let mut start = skip;
        while start + WINDOW <= signal.len() {
            let mut window = [0.0f32; WINDOW];
            window.copy_from_slice(&signal[start..start + WINDOW]);
            let mut power = [0.0f32; BINS];
            floor.spectrum(&window, &mut power);
            for bin in 0..BINS {
                let v = power[bin] as f64;
                sum[bin] += v;
                sumsq[bin] += v * v;
            }
            for bin in 1..BINS - 1 {
                if power[bin] > 0.0 && power[bin] >= 4.0 * power[bin - 1] && power[bin] >= 4.0 * power[bin + 1] {
                    peaks += 1;
                }
                counted += 1;
            }
            frames += 1;
            start += FRAME;
        }
        let mut kurtosis_sum = 0.0f64;
        let mut kurtosis_max: f64 = 0.0;
        let mut bins = 0usize;
        for bin in 1..BINS - 1 {
            let mean = sum[bin] / frames as f64;
            if mean <= 0.0 {
                continue;
            }
            let sk = (sumsq[bin] / frames as f64) / (mean * mean) - 2.0;
            kurtosis_sum += sk;
            if sk > kurtosis_max {
                kurtosis_max = sk;
            }
            bins += 1;
        }
        ((kurtosis_sum / bins as f64) as f32, kurtosis_max as f32, peaks as f32 / counted as f32)
    }

    /// The spec's digital musical-noise measure on the gain array B reports: a band whose
    /// attenuation stands more than 10 dB above both neighbours and vanishes again inside 300 ms.
    /// Counting raw FFT bins instead would only measure the noise's own Gaussian fluctuation.
    fn transient_peak_rate(gains: &[[f32; BAND_COUNT]]) -> f32 {
        const MAX_RUN: usize = 30; // 300 ms at 10 ms per frame
        let mut run = vec![0usize; BAND_COUNT];
        let mut events = 0usize;
        for frame in gains {
            let db: Vec<f32> = frame.iter().map(|g| -20.0 * g.max(1e-6).log10()).collect();
            for band in 1..BAND_COUNT - 1 {
                let peak = db[band] >= db[band - 1] + 10.0 && db[band] >= db[band + 1] + 10.0;
                if peak {
                    run[band] += 1;
                } else if run[band] > 0 {
                    if run[band] < MAX_RUN {
                        events += 1;
                    }
                    run[band] = 0;
                }
            }
        }
        events as f32 / (gains.len() as f32 * 0.01)
    }

    #[allow(dead_code)]
    fn spectral_peak_rate(floor: &SpectralFloor, signal: &[f32], skip: usize) -> f32 {
        const MAX_RUN: usize = 30; // 300 ms at 10 ms per frame
        let frames = signal.len().saturating_sub(skip + WINDOW) / FRAME + 1;
        if frames == 0 {
            return 0.0;
        }
        let mut run = vec![0usize; BINS];
        let mut events = 0usize;
        for f in 0..frames {
            let start = skip + f * FRAME;
            let mut window = [0.0f32; WINDOW];
            window.copy_from_slice(&signal[start..start + WINDOW]);
            let mut power = [0.0f32; BINS];
            floor.spectrum(&window, &mut power);
            for bin in 1..BINS - 1 {
                let peak = power[bin] > 0.0 && power[bin] >= 10.0 * power[bin - 1] && power[bin] >= 10.0 * power[bin + 1];
                if peak {
                    run[bin] += 1;
                } else if run[bin] > 0 {
                    if run[bin] < MAX_RUN {
                        events += 1;
                    }
                    run[bin] = 0;
                }
            }
        }
        events as f32 / (frames as f32 * 0.01)
    }

    /// Mean power in the three bins around one frequency, over the analysed span.
    fn tone_power(floor: &SpectralFloor, signal: &[f32], skip: usize, hz: f32) -> f32 {
        let bin = ((hz / bands::SAMPLE_RATE * FFT as f32).round() as usize).clamp(1, BINS - 2);
        let mut total = 0.0f64;
        let mut frames = 0usize;
        let mut start = skip;
        while start + WINDOW <= signal.len() {
            let mut window = [0.0f32; WINDOW];
            window.copy_from_slice(&signal[start..start + WINDOW]);
            let mut power = [0.0f32; BINS];
            floor.spectrum(&window, &mut power);
            total += (power[bin - 1] + power[bin] + power[bin + 1]) as f64;
            frames += 1;
            start += FRAME;
        }
        (total / frames.max(1) as f64) as f32
    }

    /// Mean power in the module's own band, 40 Hz to 8 kHz, over the analysed span.
    fn in_band_power(floor: &SpectralFloor, signal: &[f32], skip: usize) -> f32 {
        let mut total = 0.0f64;
        let mut frames = 0usize;
        let mut start = skip;
        while start + WINDOW <= signal.len() {
            let mut window = [0.0f32; WINDOW];
            window.copy_from_slice(&signal[start..start + WINDOW]);
            let mut power = [0.0f32; BINS];
            floor.spectrum(&window, &mut power);
            total += power[1..171].iter().sum::<f32>() as f64;
            frames += 1;
            start += FRAME;
        }
        (total / frames.max(1) as f64) as f32
    }

    #[test]
    fn stationary_noise_drops_four_to_eight_db() {
        let input = white(5 * 48_000, 1, 0.1);
        let mut floor = SpectralFloor::new(on());
        let (out, gains) = run(&mut floor, &input, &[0.0; BAND_COUNT], Speech::default());
        let skip = 2 * 48_000;
        // Measured in the module's own band: above 8 kHz the stage is a deliberate passthrough.
        let drop = 10.0 * (in_band_power(&floor, &input, skip) / in_band_power(&floor, &out, skip)).log10();
        println!("stationary white noise: {drop:.1} dB down inside 40 Hz - 8 kHz");
        assert!((4.0..=8.0).contains(&drop), "stationary noise dropped {drop} dB, outside 4-8 dB");

        // Every band must stay inside the floor's working range: a real cut, never past -12 dB.
        let steady = &gains[gains.len() - 100..];
        for band in 0..BAND_COUNT {
            let mean: f32 = steady.iter().map(|f| f[band]).sum::<f32>() / steady.len() as f32;
            let attenuation = -20.0 * mean.log10();
            assert!(attenuation <= 12.0 + 1e-3, "band {band} cut {attenuation:.2} dB, past the -12 dB floor");
            assert!(attenuation >= 1.0, "band {band} barely moved: {attenuation:.2} dB");
        }
    }

    fn musical_noise_guard(label: &str, signal: &[f32]) {
        let mut floor = SpectralFloor::new(on());
        let (out, gains) = run(&mut floor, signal, &[0.0; BAND_COUNT], Speech::default());
        let skip = 2 * 48_000 + WINDOW; // drop the 1.5 s convergence, analyse the last 3 s
        let (in_mean, in_max, in_peaks) = artefacts(&floor, signal, skip);
        let (out_mean, out_max, out_peaks) = artefacts(&floor, &out, skip);
        let rate_in = spectral_peak_rate(&floor, signal, skip);
        let rate_out = spectral_peak_rate(&floor, &out, skip);
        let gain_rate = transient_peak_rate(&gains);
        println!(
            "{label}: spectral kurtosis mean in/out {in_mean:.3}/{out_mean:.3} max {in_max:.3}/{out_max:.3}; \
             isolated peaks {in_peaks:.4}/{out_peaks:.4}; spectral transient peaks/s {rate_in:.1}/{rate_out:.1};              gain transient peaks/s {gain_rate:.2}"
        );
        assert!(out_mean < 1.0, "{label}: mean spectral kurtosis {out_mean} shows musical noise");
        assert!(out_max < 6.0, "{label}: peak spectral kurtosis {out_max} shows an on/off component");
        assert!(out_mean <= in_mean + 0.5, "{label}: kurtosis rose from {in_mean} to {out_mean}");
        assert!(out_peaks <= in_peaks * 1.5 + 0.01, "{label}: isolated peaks grew from {in_peaks} to {out_peaks}");
        assert!(rate_out <= rate_in * 1.2 + 2.0, "{label}: spectral transient peaks grew from {rate_in} to {rate_out}");
        assert!(gain_rate < 2.0, "{label}: {gain_rate} gain transient peaks per second, target under 2");
    }

    #[test]
    fn white_noise_gains_no_musical_noise() {
        musical_noise_guard("white", &white(5 * 48_000, 21, 0.1));
    }

    #[test]
    fn pink_noise_gains_no_musical_noise() {
        musical_noise_guard("pink", &pink(5 * 48_000, 22, 0.1));
    }

    #[test]
    fn mixed_wandering_hum_gains_no_musical_noise() {
        let broadband = white(5 * 48_000, 23, 0.03);
        let tonal = hum(5 * 48_000, 0.3);
        musical_noise_guard("hum+broadband", &mix(&[&broadband, &tonal]));
    }

    #[test]
    fn steady_silence_keeps_gain_steady() {
        // Gain spread per band over a steady noise floor has to stay under 3 dB.
        let input = mix(&[&white(6 * 48_000, 24, 0.03), &hum(6 * 48_000, 0.2)]);
        let mut floor = SpectralFloor::new(on());
        let (_out, gains) = run(&mut floor, &input, &[0.0; BAND_COUNT], Speech::default());
        let tail = &gains[gains.len() - 200..];
        let mut worst = 0.0f32;
        for band in 0..BAND_COUNT {
            let values: Vec<f32> = tail.iter().map(|f| -20.0 * f[band].log10()).collect();
            let mean = values.iter().sum::<f32>() / values.len() as f32;
            let variance = values.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / values.len() as f32;
            worst = worst.max(variance.sqrt());
        }
        println!("steady silence: worst per-band gain standard deviation {worst:.2} dB");
        assert!(worst < 3.0, "band gain spread reached {worst} dB in steady silence");
    }

    #[test]
    fn hum_comb_comes_down() {
        let input = mix(&[&white(5 * 48_000, 51, 0.03), &hum(5 * 48_000, 0.25)]);
        let mut floor = SpectralFloor::new(on());
        let (out, _gains) = run(&mut floor, &input, &[0.0; BAND_COUNT], Speech::default());
        let skip = 2 * 48_000 + WINDOW;
        let mut drops = Vec::new();
        for hz in [50.0, 100.0, 150.0, 200.0, 250.0] {
            let drop = 10.0 * (tone_power(&floor, &input, skip, hz) / tone_power(&floor, &out, skip, hz)).log10();
            println!("hum {hz:5.0} Hz: {drop:.1} dB down");
            drops.push(drop);
        }
        assert!(drops.iter().all(|d| *d > 3.0), "a hum harmonic barely moved: {drops:?}");
    }

    /// Voiced bursts (110-150 Hz with formants), gaps, and a fricative in every fifth slot.
    fn speechlike(n: usize) -> Vec<f32> {
        let mut out = Vec::with_capacity(n);
        let mut rng = Lcg::new(11);
        let mut slot = 0usize;
        let mut phase = 0.0f64;
        while out.len() < n {
            let voiced = slot % 5 != 4;
            let len = if voiced { 10_560 } else { 3_360 }; // 220 ms voiced, 70 ms fricative
            for i in 0..len {
                if out.len() >= n {
                    break;
                }
                let t = i as f64 / 48000.0;
                let sample = if voiced {
                    let f0 = 110.0 + 40.0 * (std::f64::consts::TAU * t * 0.7).sin();
                    phase += std::f64::consts::TAU * f0 / 48000.0;
                    let mut v = 0.0f64;
                    for h in 1..=40 {
                        let f = f0 * h as f64;
                        if f > 7000.0 {
                            break;
                        }
                        let formant = 1.0
                            + 3.0 * (-((f - 700.0) / 200.0).powi(2)).exp()
                            + 2.0 * (-((f - 1200.0) / 250.0).powi(2)).exp()
                            + 1.5 * (-((f - 2600.0) / 400.0).powi(2)).exp();
                        v += formant / h as f64 * (phase * h as f64).sin();
                    }
                    (v * 0.05 * (1.0 - (std::f64::consts::TAU * t / 0.22).cos()).min(1.0)) as f32
                } else {
                    0.02 * rng.gauss() * (i as f32 / len as f32).sin()
                };
                out.push(sample);
            }
            for _ in 0..5_760 {
                if out.len() >= n {
                    break;
                }
                out.push(0.0); // 120 ms gap
            }
            slot += 1;
        }
        out.truncate(n);
        out
    }

    struct SpeechReport {
        snr_in: f32,
        snr_out: f32,
        mean_gain: f32,
        worst_gain: f32,
        correlation: f32,
        p95_above_300: f32,
        voiced: usize,
    }

    fn speech_case(clean: &[f32], noise: &[f32], speech: Speech) -> SpeechReport {
        let noisy = mix(&[clean, noise]);
        let mut floor = SpectralFloor::new(on());
        let (out, gains) = run(&mut floor, &noisy, &[0.0; BAND_COUNT], speech);
        let skip = 2 * 48_000;
        let aligned_out = &out[skip..];
        let aligned_clean = &clean[skip - FRAME..clean.len() - FRAME];
        let aligned_noisy = &noisy[skip - FRAME..noisy.len() - FRAME];
        let clean_energy = energy_db(aligned_clean, 0, aligned_clean.len());
        let noise_only: Vec<f32> = aligned_noisy.iter().zip(aligned_clean).map(|(n, c)| n - c).collect();
        let residual: Vec<f32> = aligned_out.iter().zip(aligned_clean).map(|(o, c)| o - c).collect();
        let snr_in = clean_energy - energy_db(&noise_only, 0, noise_only.len());
        let snr_out = clean_energy - energy_db(&residual, 0, residual.len());

        let frame_db: Vec<f32> = (0..clean.len() / FRAME).map(|i| energy_db(&clean, i * FRAME, i * FRAME + FRAME)).collect();
        let loudest = frame_db.iter().cloned().fold(f32::MIN, f32::max);
        let speech_bands: Vec<usize> = (0..BAND_COUNT).filter(|b| floor.band_range_hz(*b).1 > 300.0).collect();
        let (mut voiced, mut total, mut worst) = (0usize, 0.0f32, 1.0f32);
        let mut above_300 = Vec::new();
        for (index, frame) in gains.iter().enumerate().skip(skip / FRAME) {
            if frame_db[index] < loudest - 12.0 {
                continue;
            }
            let mean: f32 = speech_bands.iter().map(|b| frame[*b]).sum::<f32>() / speech_bands.len() as f32;
            total += mean;
            worst = worst.min(mean);
            voiced += 1;
            above_300.push(-20.0 * mean.max(1e-6).log10());
        }
        above_300.sort_by(f32::total_cmp);
        let p95_above_300 = if above_300.is_empty() { 0.0 } else { above_300[(above_300.len() * 95 / 100).min(above_300.len() - 1)] };

        let (mut x, mut y) = (Vec::new(), Vec::new());
        let mut start = skip;
        while start + WINDOW <= out.len() && start + WINDOW <= clean.len() {
            let mut power = [0.0f32; BINS];
            let mut window = [0.0f32; WINDOW];
            window.copy_from_slice(&clean[start..start + WINDOW]);
            floor.spectrum(&window, &mut power);
            x.push(power[7..73].iter().sum::<f32>());
            window.copy_from_slice(&out[start..start + WINDOW]);
            floor.spectrum(&window, &mut power);
            y.push(power[7..73].iter().sum::<f32>());
            start += FRAME;
        }
        let mx = x.iter().sum::<f32>() / x.len() as f32;
        let my = y.iter().sum::<f32>() / y.len() as f32;
        let (mut cov, mut vx, mut vy) = (0.0f64, 0.0f64, 0.0f64);
        for (a, b) in x.iter().zip(&y) {
            cov += (*a as f64 - mx as f64) * (*b as f64 - my as f64);
            vx += (*a as f64 - mx as f64).powi(2);
            vy += (*b as f64 - my as f64).powi(2);
        }
        SpeechReport {
            snr_in,
            snr_out,
            mean_gain: total / voiced.max(1) as f32,
            worst_gain: worst,
            correlation: (cov / (vx.sqrt() * vy.sqrt())) as f32,
            p95_above_300,
            voiced,
        }
    }

    fn report(label: &str, r: &SpeechReport) {
        println!(
            "{label}: snr in {:.2} dB out {:.2} dB; voiced {}; mean gain {:.1} dB, worst {:.1} dB; \
             correlation {:.4}; p95 attenuation above 300 Hz {:.1} dB",
            r.snr_in,
            r.snr_out,
            r.voiced,
            20.0 * r.mean_gain.log10(),
            20.0 * r.worst_gain.log10(),
            r.correlation,
            r.p95_above_300
        );
    }

    #[test]
    fn speech_above_the_hum_is_left_alone() {
        let clean = speechlike(6 * 48_000);
        let noise = mix(&[&white(clean.len(), 31, 0.01), &hum(clean.len(), 0.08)]);
        let r = speech_case(&clean, &noise, Speech::default());
        report("speech above hum", &r);
        assert!(r.voiced > 100, "voiced frames not found: {}", r.voiced);
        assert!(r.mean_gain > 0.6, "speech attenuated to {:.1} dB", 20.0 * r.mean_gain.log10());
        assert!(r.snr_out >= r.snr_in - 0.5, "snr fell from {} to {}", r.snr_in, r.snr_out);
        assert!(r.correlation > 0.85, "band envelope correlation {:.4}", r.correlation);
    }

    #[test]
    fn speech_buried_in_hum_is_helped_not_wrecked() {
        let clean = speechlike(6 * 48_000);
        let noise = mix(&[&white(clean.len(), 31, 0.03), &hum(clean.len(), 0.25)]);
        let r = speech_case(&clean, &noise, Speech::default());
        report("speech buried", &r);
        assert!(r.snr_out > r.snr_in, "snr did not improve: {} -> {}", r.snr_in, r.snr_out);
        assert!(r.correlation > 0.85, "band envelope correlation {:.4}", r.correlation);
        assert!(r.worst_gain >= 10f32.powf(-12.5 / 20.0), "a voiced frame fell to {:.1} dB", 20.0 * r.worst_gain.log10());
    }

    #[test]
    fn confident_speech_keeps_above_300hz_under_ten_db() {
        let clean = speechlike(6 * 48_000);
        let noise = mix(&[&white(clean.len(), 33, 0.03), &hum(clean.len(), 0.25)]);
        let confident = Speech { speech: true, confidence: 1.0, onset: false };
        let r = speech_case(&clean, &noise, confident);
        report("confident speech", &r);
        assert!(r.p95_above_300 < 10.0, "p95 attenuation above 300 Hz during speech {:.1} dB", r.p95_above_300);
        // The -4 dB speech floor is the binding limit there, so nothing should reach the -12 dB floor.
        assert!(r.worst_gain >= 10f32.powf(-6.0 / 20.0), "confident speech hit {:.1} dB", 20.0 * r.worst_gain.log10());
    }

    #[test]
    fn comb_depths_raise_the_floor_and_hold_the_budget() {
        let input = mix(&[&white(4 * 48_000, 61, 0.08), &hum(4 * 48_000, 0.25)]);
        let mut comb = [0.0; BAND_COUNT];
        for band in 10..20 {
            comb[band] = 8.0; // A cut 8 dB: B may not go past -6 dB, total must stay under 18
        }
        for band in 30..40 {
            comb[band] = 15.0; // A cut 15 dB: B may only add 3 dB
        }
        let mut floor = SpectralFloor::new(on());
        let (_out, gains) = run(&mut floor, &input, &comb, Speech::default());
        let tail = &gains[gains.len() - 100..];
        let mut deepest_8 = 0.0f32;
        let mut deepest_15 = 0.0f32;
        for band in 0..BAND_COUNT {
            let mean: f32 = tail.iter().map(|f| f[band]).sum::<f32>() / tail.len() as f32;
            let attenuation = -20.0 * mean.log10();
            if (10..20).contains(&band) {
                deepest_8 = deepest_8.max(attenuation);
            }
            if (30..40).contains(&band) {
                deepest_15 = deepest_15.max(attenuation);
            }
            assert!(
                comb[band] + attenuation <= cap_db(band) + 0.05,
                "band {band}: total pre-model {:.1} dB over the {} dB cap",
                comb[band] + attenuation,
                cap_db(band)
            );
        }
        println!("comb 8 dB bands: B deepest {deepest_8:.1} dB (limit 6); comb 15 dB bands: B deepest {deepest_15:.1} dB (limit 3)");
        assert!(deepest_8 <= 6.5, "B cut {deepest_8:.1} dB where A already cut 8 dB");
        assert!(deepest_15 <= 3.5, "B cut {deepest_15:.1} dB where A already cut 15 dB");
    }

    #[test]
    fn budget_holds_when_comb_depth_jumps_in() {
        // A's depth can appear between one frame and the next; B's slow release must not hold a gain
        // deeper than the shared cap allows while it climbs back.
        let input = mix(&[&white(4 * 48_000, 91, 0.08), &hum(4 * 48_000, 0.25)]);
        let mut floor = SpectralFloor::new(on());
        let zero = [0.0; BAND_COUNT];
        let mut jumped = [0.0; BAND_COUNT];
        for band in 30..40 {
            jumped[band] = 15.0;
        }
        let mut out = [0.0; FRAME];
        let (mut worst, mut over, mut frames) = (0.0f32, 0usize, 0usize);
        for (index, chunk) in input.chunks_exact(FRAME).enumerate() {
            let comb = if index >= 200 { &jumped } else { &zero };
            floor.process_frame(chunk, comb, Speech::default(), &mut out).unwrap();
            if index < 200 {
                continue;
            }
            frames += 1;
            let (mut worst_frame, mut band_max) = (0.0f32, 0usize);
            for band in 0..BAND_COUNT {
                let total = comb[band] + floor.band_attenuation_db(band);
                if total > worst_frame {
                    worst_frame = total;
                    band_max = band;
                }
            }
            worst = worst.max(worst_frame);
            if comb[band_max] + floor.band_attenuation_db(band_max) > cap_db(band_max) + 0.05 {
                over += 1;
            }
        }
        println!("comb jump 0 -> 15 dB: worst pre-model {worst:.2} dB, frames over the cap {over}/{frames}");
        assert_eq!(over, 0, "{over} of {frames} frames broke the 18 dB cap (worst {worst:.2} dB)");
    }

    #[test]
    fn low_band_budget_is_24_db_and_high_band_stays_18() {
        // A now cuts 22 dB at the hum; below 300 Hz B is allowed to add on top up to 24 dB total,
        // above 300 Hz the shared cap stays 18 dB, so there B must add nothing at all.
        let input = mix(&[&white(4 * 48_000, 95, 0.05), &hum(4 * 48_000, 0.3)]);
        let low = bands::band_of_hz(50.0);
        let high = bands::band_of_hz(1000.0);
        let mut comb = [0.0; BAND_COUNT];
        comb[low] = 22.0;
        comb[high] = 22.0;
        let mut floor = SpectralFloor::new(on());
        let (_out, gains) = run(&mut floor, &input, &comb, Speech::default());
        let tail = &gains[gains.len() - 100..];
        let attenuation = |band: usize| {
            let mean: f32 = tail.iter().map(|f| f[band]).sum::<f32>() / tail.len() as f32;
            -20.0 * mean.log10()
        };
        let (b_low, b_high) = (attenuation(low), attenuation(high));
        println!(
            "50 Hz band (band {low}): A 22 dB + B {b_low:.1} = {:.1} dB total, cap {:.0}; \
             1 kHz band (band {high}): A 22 dB + B {b_high:.1} = {:.1} dB total, cap {:.0}",
            22.0 + b_low,
            cap_db(low),
            22.0 + b_high,
            cap_db(high)
        );
        assert!(22.0 + b_low >= 21.5, "50 Hz band stopped at {:.1} dB, clamped by the 18 dB cap", 22.0 + b_low);
        assert!(22.0 + b_low <= 24.05, "50 Hz band reached {:.1} dB, over the 24 dB cap", 22.0 + b_low);
        assert!(b_high <= 0.05, "1 kHz band added {b_high:.2} dB on top of A's 22 dB, over the 18 dB cap");
    }

    #[test]
    fn bypass_is_bit_exact_and_analysis_keeps_running() {
        let input = mix(&[&white(2 * 48_000, 71, 0.08), &hum(2 * 48_000, 0.2)]);
        let mut floor = SpectralFloor::new(Params::default());
        assert!(!floor.params().enabled);
        let (out, gains) = run(&mut floor, &input, &[0.0; BAND_COUNT], Speech::default());
        assert_eq!(out, input, "bypassed frames must pass through bit-exact");
        let last = gains.last().unwrap();
        assert!(last.iter().any(|g| *g < 0.9), "analysis did not keep updating while bypassed");

        // Switching on mid-stream is immediate and starts from the running state.
        floor.set_params(on());
        let mut y = [0.0; FRAME];
        floor.process_frame(&input[..FRAME], &[0.0; BAND_COUNT], Speech::default(), &mut y).unwrap();
        assert!(y.iter().any(|x| *x != 0.0));
    }

    #[test]
    fn deterministic_and_resets() {
        let input = mix(&[&white(48_000, 81, 0.08), &hum(48_000, 0.2)]);
        let mut a = SpectralFloor::new(on());
        let mut b = SpectralFloor::new(on());
        let (out_a, _) = run(&mut a, &input, &[0.0; BAND_COUNT], Speech::default());
        let (out_b, _) = run(&mut b, &input, &[0.0; BAND_COUNT], Speech::default());
        assert_eq!(out_a, out_b, "two identical runs must be bit-identical");
        a.reset();
        assert_eq!(a.frames(), 0);
        assert!(a.band_gain(0) == 1.0);
        let (out_again, _) = run(&mut a, &input, &[0.0; BAND_COUNT], Speech::default());
        assert_eq!(out_a, out_again, "reset must return the module to its starting state");
    }

    #[test]
    fn rejects_bad_frames() {
        let mut floor = SpectralFloor::new(on());
        assert!(floor.process_frame(&[0.0; 4], &[0.0; BAND_COUNT], Speech::default(), &mut [0.0; FRAME]).is_err());
        let mut bad = [0.0; FRAME];
        bad[3] = f32::NAN;
        assert!(floor.process_frame(&bad, &[0.0; BAND_COUNT], Speech::default(), &mut [0.0; FRAME]).is_err());
    }

    #[test]
    fn realtime_factor_fits_the_frame_budget() {
        let signal = mix(&[&white(20 * 48_000, 41, 0.08), &hum(20 * 48_000, 0.2)]);
        let mut floor = SpectralFloor::new(on());
        let mut times = Vec::with_capacity(signal.len() / FRAME);
        let mut out = [0.0; FRAME];
        for chunk in signal.chunks_exact(FRAME) {
            let t = std::time::Instant::now();
            floor.process_frame(chunk, &[0.0; BAND_COUNT], Speech::default(), &mut out).unwrap();
            times.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        let count = times.len();
        let sum: f64 = times.iter().sum();
        times.sort_by(f64::total_cmp);
        let rtf = sum / count as f64 / 10.0;
        println!(
            "spectral floor RTF: mean {rtf:.5} ({:.4} ms/frame), p95 {:.4} ms, p99 {:.4} ms, max {:.4} ms, frames {count}, build {}",
            sum / count as f64,
            times[count * 95 / 100],
            times[count * 99 / 100],
            times[count - 1],
            if cfg!(debug_assertions) { "debug" } else { "release" }
        );
        // Debug builds carry no optimisation, so the budget only binds where it is meaningful.
        if !cfg!(debug_assertions) {
            assert!(rtf < 0.04, "stage alone needs RTF {rtf}, over the 0.04 budget");
        }
    }
}
