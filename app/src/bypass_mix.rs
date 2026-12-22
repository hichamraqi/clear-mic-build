//! The live bypass as a crossfade: while it is on the call hears the microphone itself, held back to the
//! instant of speech the filtered chain would have delivered, so turning it on or off is a 12 ms fade and
//! not a step in the waveform.
//!
//! Two things made the step the reviewer measured on the first version. The filtered chain answers late: the
//! pitch stage's queue plus the prebuffer are about a tenth of a second, so handing the call the microphone at
//! the current instant cut that time out of the stream, and the cut landed wherever the sentence happened to
//! be, up to the clip's own peak. And the two sides are different signals, so changing from one to the other
//! in a single sample is a discontinuity by construction.
//!
//! So the raw side is delayed by the chain's own delay, which keeps the timeline continuous, and the two sides
//! are mixed over 12 ms with equal-power weights (sin/cos), the same length the pitch stage already uses when it
//! leaves neutral. Both directions take the same time, so the control behaves the same on and off.
//!
//! Off is bit-identical: at the bottom of the fade the output is the filtered frame, sample for sample. At the
//! top it is the microphone's own sample, sample for sample, just held back by the same delay the filter has,
//! which is what "the same instant of speech" means.

/// Length of the crossfade: 12 ms at 48 kHz, the length of the stage's own resume crossfade.
pub const FADE_SAMPLES: usize = 576;

/// A delay line for the raw side plus the mix position, advanced one sample at a time so a fade can start and
/// finish inside a frame and both directions cost exactly `FADE_SAMPLES` samples.
pub struct BypassMix {
    /// The microphone, held back by `delay` samples so it lines up with the filtered output.
    ring: Vec<f32>,
    pos: usize,
    delay: usize,
    /// Where the mix is between the two sides: 0 is fully filtered, `FADE_SAMPLES` is fully raw.
    level: usize,
}

impl BypassMix {
    pub fn new(delay: usize) -> Self {
        Self { ring: vec![0.0; delay], pos: 0, delay, level: 0 }
    }

    /// Change the delay the raw side is held back by, in samples. Refused while the bypass is fading or fully
    /// on: moving the read point then would cut the audio. While the filter is fully in the raw side is unused,
    /// so moving it costs nothing. Returns true when the delay changed.
    pub fn set_delay(&mut self, delay: usize) -> bool {
        if self.level != 0 || delay == self.delay {
            return false;
        }
        self.delay = delay;
        self.ring = vec![0.0; delay];
        self.pos = 0;
        true
    }

    pub fn delay(&self) -> usize {
        self.delay
    }

    /// 0 while the filter is fully in, `FADE_SAMPLES` while the raw microphone is fully out, between the two
    /// during a fade.
    pub fn level(&self) -> usize {
        self.level
    }

    /// True once the raw microphone is what the caller hears, with no trace of the filtered side left.
    pub fn is_raw(&self) -> bool {
        self.level >= FADE_SAMPLES
    }

    /// One frame in, one frame out. `raw` is the captured microphone, `filtered` what the chain made of it, and
    /// `bypassed` the control's state for this frame. Both sides must be the same length as `out`.
    pub fn mix(&mut self, raw: &[f32], filtered: &[f32], bypassed: bool, out: &mut [f32]) {
        let n = out.len().min(raw.len()).min(filtered.len());
        let target = if bypassed { FADE_SAMPLES } else { 0 };
        for i in 0..n {
            let held = if self.delay == 0 {
                raw[i]
            } else {
                let past = self.ring[self.pos];
                self.ring[self.pos] = raw[i];
                self.pos += 1;
                if self.pos == self.ring.len() {
                    self.pos = 0;
                }
                past
            };
            if self.level < target {
                self.level += 1;
            } else if self.level > target {
                self.level -= 1;
            }
            out[i] = if self.level == 0 {
                filtered[i]
            } else if self.level >= FADE_SAMPLES {
                held
            } else {
                // Equal power: the weight on the side being left is the cosine, the weight on the side being
                // joined is the sine, so the two add to a constant power rather than a constant amplitude.
                let t = self.level as f32 / FADE_SAMPLES as f32;
                let a = (t * std::f32::consts::FRAC_PI_2).sin();
                let b = (t * std::f32::consts::FRAC_PI_2).cos();
                filtered[i] * b + held * a
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: usize = 480;
    const RATE: f32 = 48_000.0;

    fn sine(n: usize, f: f32) -> Vec<f32> {
        (0..n).map(|i| (2.0 * std::f32::consts::PI * f * i as f32 / RATE).sin() * 0.5).collect()
    }

    fn frames(x: &[f32]) -> impl Iterator<Item = &[f32]> {
        x.chunks(FRAME)
    }

    /// Off has to stay exactly what the chain produced: no gain, no rounding, no trace of the raw side.
    #[test]
    fn off_is_the_filtered_frame_bit_for_bit() {
        let raw = sine(FRAME * 8, 220.0);
        let filtered: Vec<f32> = raw.iter().map(|v| v * 0.25).collect();
        let mut m = BypassMix::new(4800);
        let mut out = vec![0.0f32; FRAME * 8];
        for (f, (r, y)) in frames(&raw).zip(frames(&filtered)).enumerate() {
            m.mix(r, y, false, &mut out[f * FRAME..(f + 1) * FRAME]);
        }
        assert_eq!(m.level(), 0);
        assert!(out.iter().zip(&filtered).all(|(a, b)| a.to_bits() == b.to_bits()));
    }

    /// On has to be the microphone itself, sample for sample, held back by exactly the delay.
    #[test]
    fn on_is_the_microphone_held_back_by_the_delay() {
        let delay = 4800;
        let n = FRAME * 40;
        let raw = sine(n, 220.0);
        let filtered = vec![0.0f32; n];
        let mut m = BypassMix::new(delay);
        let mut out = vec![0.0f32; n];
        for f in 0..40 {
            m.mix(&raw[f * FRAME..(f + 1) * FRAME], &filtered[f * FRAME..(f + 1) * FRAME], true, &mut out[f * FRAME..(f + 1) * FRAME]);
        }
        assert!(m.is_raw());
        // The fade is over long before the first frame ends; after that every sample is the microphone's own.
        for i in delay..n {
            assert_eq!(out[i].to_bits(), raw[i - delay].to_bits(), "sample {i} is not the delayed microphone");
        }
        // Before the delay line has filled, the held-back sample is silence, never the current one: the timeline
        // never jumps, it starts where the chain would have started.
        assert!(out[..delay].iter().all(|v| *v == 0.0));
    }

    /// A switch is a ramp of exactly FADE_SAMPLES samples in both directions, not a step.
    #[test]
    fn a_switch_is_a_ramp_in_both_directions() {
        let raw = vec![1.0f32; FRAME * 6];
        let filtered = vec![0.0f32; FRAME * 6];
        let mut m = BypassMix::new(0);
        let mut out = vec![0.0f32; FRAME * 6];
        for f in 0..6 {
            let on = (2..4).contains(&f);
            m.mix(&raw[f * FRAME..(f + 1) * FRAME], &filtered[f * FRAME..(f + 1) * FRAME], on, &mut out[f * FRAME..(f + 1) * FRAME]);
        }
        // The fade in lands exactly on the raw sample, one fade length after the control changed.
        assert!(out[2 * FRAME + FADE_SAMPLES - 1] > 0.999);
        assert!(out[2 * FRAME + FADE_SAMPLES] == 1.0);
        // The worst step anywhere is the fade's own slope, which is what makes it inaudible.
        let worst = (1..out.len()).map(|i| (out[i] - out[i - 1]).abs()).fold(0.0f32, f32::max);
        assert!(worst <= 2.0 / FADE_SAMPLES as f32, "worst step {worst}");
        // The fade out is the same length and ends exactly on the filtered sample.
        assert!(out[4 * FRAME + FADE_SAMPLES - 1] < 0.001);
        assert!(out[4 * FRAME + FADE_SAMPLES] == 0.0);
        assert_eq!(m.level(), 0);
    }

    /// Equal power: the two sides' weights satisfy a squared plus b squared equals one at every point.
    #[test]
    fn the_fade_holds_constant_power() {
        let ones = vec![1.0f32; FADE_SAMPLES + FRAME];
        let zeros = vec![0.0f32; FADE_SAMPLES + FRAME];
        let (mut a, mut b) = (BypassMix::new(0), BypassMix::new(0));
        let (mut wa, mut wb) = (vec![0.0f32; FADE_SAMPLES], vec![0.0f32; FADE_SAMPLES]);
        a.mix(&ones[..FADE_SAMPLES], &zeros[..FADE_SAMPLES], true, &mut wa);
        b.mix(&zeros[..FADE_SAMPLES], &ones[..FADE_SAMPLES], true, &mut wb);
        for i in 0..FADE_SAMPLES {
            let p = wa[i] * wa[i] + wb[i] * wb[i];
            assert!((p - 1.0).abs() < 1e-5, "sample {i} power {p}");
        }
    }

    /// The delay may not move while the raw side is in use: that would cut the audio.
    #[test]
    fn the_delay_cannot_move_mid_fade_or_while_raw() {
        let raw = vec![0.3f32; FRAME];
        let filtered = vec![0.0f32; FRAME];
        let mut m = BypassMix::new(480);
        let mut out = vec![0.0f32; FRAME];
        assert!(m.set_delay(960), "an idle mixer takes a new delay");
        m.mix(&raw, &filtered, true, &mut out);
        assert!(!m.set_delay(1440), "mid fade");
        m.mix(&raw, &filtered, true, &mut out);
        assert!(m.is_raw());
        assert!(!m.set_delay(1440), "while raw");
        m.mix(&raw, &filtered, false, &mut out);
        m.mix(&raw, &filtered, false, &mut out);
        assert_eq!(m.level(), 0);
        assert!(m.set_delay(1440), "back to idle");
        assert_eq!(m.delay(), 1440);
    }
}
