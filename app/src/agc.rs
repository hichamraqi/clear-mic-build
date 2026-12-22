//! Input gain staging: lift a quiet microphone to the level the model was trained on, and take the same gain
//! back out after the chain, so the level that leaves the app is the level that came in.
//!
//! Measured on the owner's recording (2026-12-21): at −64 dBFS RMS the model returned digital silence. Lifting
//! the input to about −23 dBFS made it filter instead of gate. The lift is slow (3 dB per second) and never
//! follows a pause upward, so it cannot pump and cannot raise the noise floor while nobody is speaking.

/// Level the model expects, in dBFS RMS.
pub const TARGET_DBFS: f64 = -23.0;
/// The most the input may be lifted, in dB.
pub const MAX_LIFT_DB: f64 = 40.0;
/// Below this the frame counts as a pause: the gain is held, never raised on noise alone.
pub const SILENCE_DBFS: f64 = -70.0;
/// How fast the gain may move, in dB per second.
pub const SLEW_DB_PER_S: f64 = 3.0;
/// Averaging time for the input level, in seconds.
pub const AVERAGE_S: f64 = 5.0;

/// The input gain stage. One instance per session; `step` is called once per frame.
pub struct InputGain {
    mean_sq: f64,
    gain: f64,
    frames: u64,
    /// The most this session may lift, in dB. Lowered when the model is out of the path: with no filter behind
    /// it, a large lift raises the room noise instead of the voice, which is what the owner heard at 04:40Z.
    ceiling_db: f64,
}

impl Default for InputGain {
    fn default() -> Self { Self::new() }
}

impl InputGain {
    pub fn new() -> Self { Self { mean_sq: 0., gain: 1., frames: 0, ceiling_db: MAX_LIFT_DB } }

    /// Caps the lift for this session. A ceiling below the current gain pulls it back on the next step.
    pub fn set_ceiling_db(&mut self, db: f64) { self.ceiling_db = db.clamp(0., MAX_LIFT_DB); }

    /// The ceiling in dB.
    pub fn ceiling_db(&self) -> f64 { self.ceiling_db }

    /// Current gain in dB, rounded for display.
    pub fn db(&self) -> f64 { 20. * self.gain.log10() }

    /// Linear gain to multiply the frame by.
    pub fn gain(&self) -> f64 { self.gain }

    /// The level the stage is steering on, in dBFS RMS.
    pub fn input_dbfs(&self) -> f64 { if self.mean_sq > 0. { (10. * self.mean_sq.log10()).max(-120.) } else { -120. } }

    /// One frame: measures it, moves the gain one step, and returns the linear gain to apply.
    pub fn step(&mut self, frame: &[f32; crate::FRAME]) -> f64 {
        let ss: f64 = frame.iter().map(|v| *v as f64 * *v as f64).sum();
        let frame_sq = ss / crate::FRAME as f64;
        if self.frames == 0 { self.mean_sq = frame_sq } else {
            // One pole whose time constant is AVERAGE_S at 100 frames per second.
            let alpha = 1. / (AVERAGE_S * 100.);
            self.mean_sq += (frame_sq - self.mean_sq) * alpha;
        }
        self.frames = self.frames.saturating_add(1);
        let level = self.input_dbfs();
        // The frame itself must carry something too: a slow average would otherwise keep lifting the gain for
        // several seconds into a pause and pull the room noise up behind it.
        let frame_dbfs = if frame_sq > 0. { (10. * frame_sq.log10()).max(-120.) } else { -120. };
        if level > SILENCE_DBFS && frame_dbfs > SILENCE_DBFS {
            let want_db = (TARGET_DBFS - level).clamp(0., self.ceiling_db);
            let want = 10f64.powf(want_db / 20.);
            // 3 dB per second, at a hundred frames per second.
            let max_step = 10f64.powf((SLEW_DB_PER_S / 100.) / 20.) - 1.;
            let step = (want - self.gain).clamp(-self.gain * max_step, self.gain * max_step);
            self.gain = (self.gain + step).clamp(1., 10f64.powf(MAX_LIFT_DB / 20.));
        }
        self.gain
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FRAME;

    fn tone(amp: f32) -> [f32; FRAME] {
        let mut f = [0f32; FRAME];
        for (i, v) in f.iter_mut().enumerate() { *v = amp * (i as f32 * 0.05).sin(); }
        f
    }

    /// A quiet microphone is lifted toward the target, and the lift is capped.
    #[test]
    fn a_quiet_input_is_lifted_and_the_lift_is_capped() {
        let mut g = InputGain::new();
        // -64 dBFS RMS: amplitude about 0.0013 of full scale.
        let quiet = tone(0.0013);
        let mut db = 0.;
        for _ in 0..(100 * 20) { db = g.step(&quiet); }
        let lifted = 20. * db.log10();
        assert!(lifted > 20., "the quiet input was not lifted: {lifted:.1} dB");
        assert!(lifted <= MAX_LIFT_DB + 0.01, "the lift passed its cap: {lifted:.1} dB");
        let mut g = InputGain::new();
        for _ in 0..(100 * 60) { g.step(&tone(0.00001)); }
        assert!(g.db() <= MAX_LIFT_DB + 0.01, "a silent input must not be lifted past the cap: {:.1} dB", g.db());
    }

    /// It never turns the input down, and it moves slowly enough not to pump.
    #[test]
    fn a_loud_input_is_not_turned_down_and_the_slew_is_slow() {
        let mut g = InputGain::new();
        for _ in 0..(100 * 10) { g.step(&tone(0.5)); }
        assert!((g.db()).abs() < 0.01, "a loud input must stay where it is: {:.2} dB", g.db());
        let mut g = InputGain::new();
        let before = g.step(&tone(0.0013));
        let after = g.step(&tone(0.0013));
        let moved_db = 20. * (after / before).log10();
        assert!(moved_db <= SLEW_DB_PER_S / 100. + 1e-6, "the gain jumped {moved_db:.3} dB in one frame");
    }

    /// A pause never raises the gain: noise alone must not be amplified into the call.
    #[test]
    fn a_pause_holds_the_gain() {
        let mut g = InputGain::new();
        for _ in 0..(100 * 5) { g.step(&tone(0.0013)); }
        let lifted = g.db();
        for _ in 0..(100 * 10) { g.step(&tone(0.0000001)); }
        assert!(g.db() <= lifted + 0.01, "the gain rose on a pause: {lifted:.1} -> {:.1} dB", g.db());
    }
}
