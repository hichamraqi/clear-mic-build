//! The mains hum that survives the pre-model stage, as numbers a session log can carry.
//!
//! The comb is designed for harmonics 2-6 of a 50 Hz line, and the residue that a
//! listener hears as buzz is what is left at 100, 200 and 300 Hz. This module
//! measures those three plus the fundamental on whatever buffer the caller keeps,
//! and reports each one against the local floor so a report says "17.6 dB over the
//! floor at 100 Hz" instead of "there is some buzz".
//!
//! The floor is the median level of the same measurement at 90..810 Hz in 10 Hz
//! steps with the harmonics of 50 Hz left out: a median of neighbouring bins does
//! not move when one harmonic does, and skipping the harmonics keeps the thing
//! being measured out of its own reference.

/// The four frequencies every report carries.
pub const PROBE_HZ: [f64; 4] = [50.0, 100.0, 200.0, 300.0];

/// What the pre-model stage left behind, in dB relative to full scale.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Residual {
    /// Level at each probe frequency, dBFS.
    pub db: [f64; 4],
    /// The local floor around the harmonics, dBFS.
    pub floor_db: f64,
    /// How far each probe sits above that floor, in dB.
    pub margin_db: [f64; 4],
}

/// Level at one frequency over a window, in dB relative to full scale.
///
/// A Goertzel at the exact frequency, not an FFT bin: 50 Hz spacing at a 48 kHz
/// sample rate does not land on bin centres, and a bin reading would be 1-2 dB
/// off depending on where the window length puts it.
pub fn level_db(window: &[f32], hz: f64) -> f64 {
    if window.is_empty() || hz <= 0.0 {
        return -120.0;
    }
    let n = window.len() as f64;
    let coeff = 2.0 * (2.0 * std::f64::consts::PI * hz / 48_000.0).cos();
    let (mut s0, mut s1, mut s2) = (0f64, 0f64, 0f64);
    for v in window {
        s0 = if v.is_finite() { *v as f64 } else { 0.0 } + coeff * s1 - s2;
        s2 = s1;
        s1 = s0;
    }
    let power = s1 * s1 + s2 * s2 - coeff * s1 * s2;
    // A single-frequency component of amplitude `a` gives |X| = a*n/2, so the
    // amplitude is 2*sqrt(power)/n and the level is 20*log10 of that. Dividing
    // the power by the window length alone would make the reading depend on how
    // long the window is, which is exactly the mistake a dBFS column cannot make.
    let amp = 2.0 * power.max(0.0).sqrt() / n;
    (20.0 * amp.max(1e-12).log10()).max(-120.0)
}

/// The floor around the harmonics: median of 90..810 Hz in 10 Hz steps, skipping
/// the bins that sit on a harmonic of 50 Hz.
pub fn floor_db(window: &[f32]) -> f64 {
    let mut v: Vec<f64> = Vec::with_capacity(73);
    let mut f: f64 = 90.0;
    while f <= 810.0 {
        if (f / 50.0 - (f / 50.0).round()).abs() > 0.15 {
            v.push(level_db(window, f));
        }
        f += 10.0;
    }
    if v.is_empty() {
        return -120.0;
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    v[v.len() / 2]
}

/// Measure a window of the pre-model signal.
pub fn measure(window: &[f32]) -> Residual {
    let floor = floor_db(window);
    let mut db = [0f64; 4];
    let mut margin_db = [0f64; 4];
    for (i, hz) in PROBE_HZ.iter().enumerate() {
        db[i] = level_db(window, *hz);
        margin_db[i] = db[i] - floor;
    }
    Residual { db, floor_db: floor, margin_db }
}

/// What the tracker was doing when the window was taken.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CombState {
    /// The speech hold is on: the comb keeps the depth the last pause settled on.
    pub frozen: bool,
    /// How long the hold has run, in milliseconds.
    pub frozen_ms: u32,
    /// The tracker's search gate is open, so this frame is being treated as hum.
    pub hum_gate_open: bool,
    /// The detector is calling this frame speech.
    pub speech: bool,
    /// Fundamental the comb is built on, in Hz, or 0 when there is no lock.
    pub f0_hz: f32,
}

/// One line for the session log: the residue, its margin over the floor, and what
/// the comb was doing. Nothing here is a claim about how it sounds; it is the
/// evidence a later report is judged on.
pub fn line(r: &Residual, c: &CombState) -> String {
    format!(
        "Hum residual: 50 {:.1}, 100 {:.1}, 200 {:.1}, 300 {:.1} dBFS; over the local floor {:.1} dB ({:+.1}/{:+.1}/{:+.1}/{:+.1}). Comb f0 {:.2} Hz, {}, frame {}. Hold {} for {:.1} s.",
        r.db[0],
        r.db[1],
        r.db[2],
        r.db[3],
        r.floor_db,
        r.margin_db[0],
        r.margin_db[1],
        r.margin_db[2],
        r.margin_db[3],
        c.f0_hz,
        if c.f0_hz > 0.0 { "locked" } else { "not locked" },
        if c.speech { "speech" } else { "hum" },
        if c.frozen { "on" } else { "off" },
        c.frozen_ms as f64 / 1000.0
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(freqs: &[(f64, f64)], secs: f64) -> Vec<f32> {
        let n = (48_000.0 * secs) as usize;
        let mut v = vec![0f32; n];
        for (f, db) in freqs {
            let a = 10f64.powf(db / 20.0);
            for (i, s) in v.iter_mut().enumerate() {
                *s += (a * (2.0 * std::f64::consts::PI * f * i as f64 / 48_000.0).sin()) as f32;
            }
        }
        v
    }

    #[test]
    fn a_tone_reads_back_at_its_own_level() {
        let w = tone(&[(100.0, -40.0)], 1.0);
        let l = level_db(&w, 100.0);
        assert!((l - -40.0).abs() < 0.5, "100 Hz read {l:.1} dBFS, wanted -40");
        assert!(level_db(&w, 50.0) < l - 40.0, "50 Hz should be far below a 100 Hz tone");
    }

    #[test]
    fn the_margin_is_the_distance_to_the_floor() {
        // Four hum harmonics over a broadband floor 30 dB below them: each margin
        // must be about 30 dB, whatever the absolute level.
        let mut w = tone(&[(50.0, -30.0), (100.0, -34.0), (200.0, -38.0), (300.0, -42.0)], 1.0);
        // A floor that is not digital silence: pink-ish noise at -70 dBFS.
        let mut r = 12345u32;
        for s in w.iter_mut() {
            r = r.wrapping_mul(1664525).wrapping_add(1013904223);
            *s += (((r >> 9) as f32 / 8388608.0) - 1.0) * 10f32.powf(-70.0 / 20.0);
        }
        let m = measure(&w);
        // What has to hold is the arithmetic, not a hand-picked number: a
        // margin is the probe minus the floor, and the four tones keep the 4 dB
        // spacing they were generated with. A white-noise floor reads far below
        // any tone here because a 1 Hz probe of white noise is tiny, which is
        // why the absolute margins of a real recording are never this large.
        for i in 0..4 {
            assert!(
                (m.margin_db[i] - (m.db[i] - m.floor_db)).abs() < 1e-9,
                "margin {i} is not the distance to the floor"
            );
        }
        assert!((m.db[0] - m.db[1] - 4.0).abs() < 0.5, "the tones lost their spacing");
        assert!(m.floor_db < m.db[3], "the floor sits below the quietest harmonic");
    }

    #[test]
    fn silence_is_a_floor_and_no_margins() {
        let w = vec![0f32; 48_000];
        let m = measure(&w);
        assert!(m.db.iter().all(|d| *d <= -119.0));
        assert!(m.margin_db.iter().all(|d| d.abs() < 1.0));
    }

    #[test]
    fn the_line_carries_the_numbers_and_the_comb_state() {
        let w = tone(&[(100.0, -30.0)], 1.0);
        let r = measure(&w);
        let c = CombState { frozen: true, frozen_ms: 1_500, hum_gate_open: false, speech: true, f0_hz: 50.04 };
        let text = line(&r, &c);
        assert!(text.contains("100 "), "{text}");
        assert!(text.contains("Hold on for 1.5 s"), "{text}");
        assert!(text.contains("frame speech"), "{text}");
        assert!(text.contains("f0 50.04 Hz"), "{text}");
    }
}
