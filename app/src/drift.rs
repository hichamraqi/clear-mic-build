//! Audio clock against the app clock. Pure and device-free.
//!
//! Each processed frame is 10 ms of microphone audio, but the app measures wall-clock time. A capture
//! device that runs slightly fast or slow makes the two clocks separate, and a heartbeat scheduled on
//! the wall clock then drifts away from the audio it describes (the "1008 ms" heartbeat).
//!
//! The difference is measured **between two beats**, not from the start of the session: a constant
//! offset (startup time before the first frame, a late wake-up) is not drift, and measuring absolutely
//! would report it as drift for the whole session. A single early sample is not reported either: the
//! estimate needs `MIN_SAMPLES` beats before it can warn, and it is clamped to a physically possible
//! range so a wrong number can never be acted on.

/// One processed frame is this much audio.
pub const NOMINAL_FRAME_MS: u64 = 10;
/// Frames in one audio second: the heartbeat unit.
pub const BEAT_FRAMES: u64 = 100;
/// A difference this large is worth a log line: 1000 ppm is about 3.6 seconds an hour.
pub const WARN_PPM: i64 = 1000;
/// Beats needed before the estimate may warn: one or two samples are noise, not a clock.
pub const MIN_SAMPLES: u64 = 5;
/// Largest difference a sound card can plausibly have (10%); anything outside is a measurement fault.
pub const MAX_PPM: i64 = 100_000;
/// A single beat further off than this is a stall (a late wake-up), not a clock: it is skipped instead
/// of being averaged in, because one 200 ms stall on one beat would read as 200 000 ppm.
pub const ACCEPT_PPM: i64 = 5_000;

#[derive(Default)]
pub struct Drift {
    ppm: i64,
    worst_ppm: i64,
    samples: u64,
    last: Option<(u64, u64)>,
}

impl Drift {
    /// `frames` processed frames against `wall_ms` of app-clock time, both cumulative since the session
    /// began. Only the change since the previous call is measured. Returns the smoothed difference in
    /// parts per million (positive: the audio clock is slower than the app clock).
    pub fn observe(&mut self, frames: u64, wall_ms: u64) -> i64 {
        let previous = self.last.replace((frames, wall_ms));
        let Some((prev_frames, prev_wall)) = previous else {
            // The first call only sets the reference point.
            return self.ppm;
        };
        let delta_frames = frames.saturating_sub(prev_frames);
        let delta_wall = wall_ms.saturating_sub(prev_wall);
        let expected = delta_frames.saturating_mul(NOMINAL_FRAME_MS);
        if expected == 0 || delta_wall == 0 {
            return self.ppm;
        }
        let raw = ((delta_wall as i128 - expected as i128) * 1_000_000 / expected as i128) as i64;
        let raw = raw.clamp(-MAX_PPM, MAX_PPM);
        if raw.abs() > ACCEPT_PPM {
            // A stalled or late beat measures the scheduler, not the sound card.
            return self.ppm;
        }
        self.ppm = if self.samples == 0 { raw } else { self.ppm + (raw - self.ppm) / 8 };
        if self.ppm.abs() > self.worst_ppm.abs() {
            self.worst_ppm = self.ppm;
        }
        self.samples += 1;
        self.ppm
    }
    pub fn ppm(&self) -> i64 {
        self.ppm
    }
    pub fn worst_ppm(&self) -> i64 {
        self.worst_ppm
    }
    pub fn samples(&self) -> u64 {
        self.samples
    }
    /// True only when the estimate has enough beats behind it and is still over the line.
    pub fn over_warn(&self) -> bool {
        self.samples >= MIN_SAMPLES && self.ppm.abs() >= WARN_PPM
    }
    /// One-audio-second beats due after `frames` processed frames. Driving the heartbeat from this
    /// keeps it on the audio clock, so it stays at one beat per second of audio however the two
    /// clocks differ and however long a frame takes to process.
    pub fn beats_due(&self, frames: u64) -> u64 {
        frames / BEAT_FRAMES
    }
    /// App-clock milliseconds mapped onto the audio clock.
    pub fn audio_ms(&self, wall_ms: u64) -> u64 {
        let scale = (1_000_000 + self.ppm).max(1) as u128;
        ((wall_ms as u128 * 1_000_000) / scale) as u64
    }
}

/// Window for the render-rate estimate: long enough that one packet of quantisation is small, short
/// enough that the estimate follows a microphone warming up inside a call.
pub const RATE_WINDOW_MS: u64 = 120_000;
/// One point per second. Fifteen points are enough for a usable seed (about 170 ppm with the counter's
/// 10 ms blocks); sixty bring it to about 8 ppm, which is the accuracy the loop applies.
pub const RATE_MIN_POINTS: usize = 15;
/// Points at which the estimate is settled enough for the narrow dead-band.
pub const RATE_SETTLED_POINTS: usize = 60;
/// Samples in one audio second, the unit the queue is measured in.
pub const SAMPLE_RATE: f64 = 48_000.0;

/// The render device's rate, measured from the driver's queue depth.
///
/// The render sink is a virtual capture driver: it reports how many bytes are waiting, never where it
/// has played to, so the app cannot read the consumer's clock directly. Queue depth is a phase, not a
/// rate, and a loop closed on phase alone can only react to a mismatch after it has moved the queue.
/// The slope of the depth over a long window is the rate itself: what the app produced minus what the
/// device took, in samples per second.
///
/// The driver moves its counter one packet at a time (1920 bytes = 480 samples). Over the two-minute
/// window that is +/- 83 ppm of raw noise, and a least-squares fit over the 120 points brings it to
/// about +/- 8 ppm: small enough to sit under a real mismatch of a few hundred ppm, and it needs no
/// driver change and no playback position.
#[derive(Default)]
pub struct QueueRate {
    points: std::collections::VecDeque<(u64, u64)>,
}

impl QueueRate {
    /// `t_ms` since the session began and the queue depth in samples waiting for the device.
    pub fn push(&mut self, t_ms: u64, queued: u64) {
        if self.points.back().is_some_and(|&(last, _)| t_ms < last) {
            // The session restarted: the old points describe another queue.
            self.points.clear();
        }
        self.points.push_back((t_ms, queued));
        while self.points.front().is_some_and(|&(t, _)| t_ms.saturating_sub(t) > RATE_WINDOW_MS) {
            self.points.pop_front();
        }
    }
    /// Correction the measured slope implies, in ppm, or `None` until the window holds enough points.
    /// Positive: the queue is falling, so the device is taking samples faster than the app produces them.
    pub fn ppm(&self) -> Option<f64> {
        if self.points.len() < RATE_MIN_POINTS {
            return None;
        }
        let n = self.points.len() as f64;
        let mut sum_t = 0.0;
        let mut sum_q = 0.0;
        for &(t, q) in &self.points {
            sum_t += t as f64 / 1000.0;
            sum_q += q as f64;
        }
        let (mean_t, mean_q) = (sum_t / n, sum_q / n);
        let mut num = 0.0;
        let mut den = 0.0;
        for &(t, q) in &self.points {
            let dt = t as f64 / 1000.0 - mean_t;
            num += dt * (q as f64 - mean_q);
            den += dt * dt;
        }
        if den <= 0.0 {
            return None;
        }
        let ppm = -(num / den) / SAMPLE_RATE * 1_000_000.0;
        ppm.is_finite().then(|| ppm.clamp(-MAX_PPM as f64, MAX_PPM as f64))
    }
    pub fn points(&self) -> usize {
        self.points.len()
    }
    /// True once the window holds enough points for the narrow dead-band.
    pub fn settled(&self) -> bool {
        self.points.len() >= RATE_SETTLED_POINTS
    }
}

/// Produced frames in the mode-A window: ten seconds of audio, measured on the audio clock.
pub const POSITION_WINDOW_FRAMES: u64 = 48_000 * 10;

/// The consumer clock, read from the render device's own playback position.
///
/// `waveOutGetPosition` with `TIME_SAMPLES` returns the samples the device has played since the stream
/// opened, one count per channel, in a DWORD: it wraps after about 24.9 hours at 48 kHz, so every
/// difference is taken with wrapping arithmetic and a difference that cannot be a real advance is a
/// fault, not drift.
///
/// The window is measured in produced frames, not on the wall clock: one sample of position over ten
/// seconds of produced audio is 1/480 000, so the estimate is good to about two parts per million
/// without any timer in it.
#[derive(Default)]
pub struct ConsumerRate {
    start: Option<(u32, u64)>,
    ppm: Option<f64>,
    previous: Option<f64>,
}
/// Two windows must agree this closely before the estimate is used: the first window of a session
/// includes the moment the device was still paused, which would read as a large negative rate.
pub const AGREE_PPM: f64 = 50.0;

impl ConsumerRate {
    /// A position reading and the frames produced when it was taken. Returns the new estimate once a
    /// window has closed. A consumer that does not move while audio is produced returns `Err`: it is a
    /// stalled device, and reporting it as drift would hide it.
    pub fn observe(&mut self, played: u32, produced_frames: u64) -> Result<Option<f64>, &'static str> {
        let Some((start_played, start_frames)) = self.start else {
            self.start = Some((played, produced_frames));
            return Ok(None);
        };
        let frames = produced_frames.saturating_sub(start_frames);
        if frames < POSITION_WINDOW_FRAMES {
            return Ok(self.ppm);
        }
        let played_delta = played.wrapping_sub(start_played) as u64;
        if played_delta == 0 {
            self.start = Some((played, produced_frames));
            self.ppm = None;
            return Err("the render position did not move while audio was produced");
        }
        if played_delta > frames + frames / 4 + 48_000 {
            self.start = Some((played, produced_frames));
            self.ppm = None;
            return Err("the render position jumped backwards or wrapped past a plausible advance");
        }
        let ppm = (played_delta as f64 - frames as f64) / frames as f64 * 1_000_000.0;
        let ppm = ppm.clamp(-MAX_PPM as f64, MAX_PPM as f64);
        self.start = Some((played, produced_frames));
        let agrees = self.previous.is_some_and(|previous| (ppm - previous).abs() <= AGREE_PPM);
        self.previous = Some(ppm);
        if agrees {
            self.ppm = Some(ppm);
            Ok(Some(ppm))
        } else {
            // The first window, or a window that disagrees with the one before it, is not a rate yet.
            Ok(None)
        }
    }
    pub fn ppm(&self) -> Option<f64> {
        self.ppm
    }
    /// Forget the window. A skipped packet inside a window makes produced frames and played samples
    /// disagree by a whole block, which would read as a rate that never happened.
    pub fn reset(&mut self) {
        self.start = None;
        self.ppm = None;
        self.previous = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_render_position_measures_the_consumer_rate() {
        let mut c = ConsumerRate::default();
        let start = 1000u32;
        assert_eq!(c.observe(start, 0).unwrap(), None);
        let mut frames = 0u64;
        let mut published = None;
        // Two windows: the first only sets the reference, the second must agree with it to be used.
        while frames < 2 * POSITION_WINDOW_FRAMES {
            frames += 480;
            // The device has played half a sample per thousand more than the app produced: 500 ppm.
            let played = start.wrapping_add((frames + frames / 2_000) as u32);
            published = c.observe(played, frames).unwrap();
        }
        let ppm = published.expect("two agreeing windows must produce an estimate");
        assert!((ppm - 500.0).abs() < 60.0, "{ppm}");
    }

    #[test]
    fn a_paused_device_in_the_first_window_is_not_a_rate() {
        let mut c = ConsumerRate::default();
        let start = 1000u32;
        assert_eq!(c.observe(start, 0).unwrap(), None);
        // Window one: the device was still paused for the first 30 ms, which reads as a large negative rate.
        let mut frames = 0u64;
        let mut published = None;
        while frames < POSITION_WINDOW_FRAMES {
            frames += 480;
            let stalled = if frames <= 1_440 { 0 } else { frames - 1_440 };
            published = c.observe(start.wrapping_add(stalled as u32), frames).unwrap();
        }
        assert_eq!(published, None, "a window that includes the device starting is not a rate");
        // Windows two and three: the clocks match, and they agree with each other, so the estimate is used.
        // The device stays 1440 samples behind for good, so the position is continuous across windows.
        let mut published = None;
        while frames < 3 * POSITION_WINDOW_FRAMES {
            frames += 480;
            published = c.observe(start.wrapping_add(frames.saturating_sub(1_440) as u32), frames).unwrap();
        }
        let ppm = published.expect("two windows after the start must agree and be used");
        assert!(ppm.abs() < 5.0, "a device that started late then matched must read as no drift, got {ppm}");
    }

    #[test]
    fn a_wrapped_position_is_still_a_difference() {
        let mut c = ConsumerRate::default();
        let start = u32::MAX - 48_000; // just before the DWORD wraps, about 24.9 hours in
        assert_eq!(c.observe(start, 0).unwrap(), None);
        let mut frames = 0u64;
        let mut published = None;
        while frames < 2 * POSITION_WINDOW_FRAMES {
            frames += 480;
            let played = start.wrapping_add(frames as u32);
            published = c.observe(played, frames).unwrap();
        }
        let ppm = published.expect("two agreeing windows across a wrap must produce an estimate");
        assert!(ppm.abs() < 3.0, "a wrap at matching clocks must read as zero drift, got {ppm}");
    }

    #[test]
    fn a_stalled_consumer_is_a_fault_not_drift() {
        let mut c = ConsumerRate::default();
        assert_eq!(c.observe(7, 0).unwrap(), None);
        let err = c.observe(7, POSITION_WINDOW_FRAMES).unwrap_err();
        assert!(err.contains("did not move"), "{err}");
        assert_eq!(c.ppm(), None);
    }

    #[test]
    fn a_falling_queue_measures_the_device_rate() {
        let mut r = QueueRate::default();
        // The device takes 48 samples a second more than the app produces: 1000 ppm of mismatch.
        for second in 0..=120u64 {
            r.push(second * 1000, 8640 - 48 * second);
        }
        // Positive: the device is taking samples faster, so the app must produce faster too.
        let ppm = r.ppm().unwrap();
        assert!((ppm - 1000.0).abs() < 5.0, "{ppm}");
    }

    #[test]
    fn packet_quantisation_does_not_swamp_the_rate() {
        let mut r = QueueRate::default();
        // The driver moves its counter one packet (480 samples) at a time.
        for second in 0..=120u64 {
            let raw = 8640i64 - 48 * second as i64;
            let quantised = (raw / 480) * 480;
            r.push(second * 1000, quantised.max(0) as u64);
        }
        let ppm = r.ppm().unwrap();
        assert!((ppm - 1000.0).abs() < 60.0, "quantisation moved the estimate to {ppm}");
    }

    #[test]
    fn no_rate_before_the_window_is_full() {
        let mut r = QueueRate::default();
        for second in 0..RATE_MIN_POINTS as u64 - 1 {
            r.push(second * 1000, 2880);
        }
        assert!(r.ppm().is_none(), "{} points must not be a measurement", r.points());
        r.push(RATE_MIN_POINTS as u64 * 1000, 2880);
        assert!(r.ppm().is_some());
    }

    #[test]
    fn a_restarted_session_clears_the_window() {
        let mut r = QueueRate::default();
        for second in 0..=120u64 {
            r.push(second * 1000, 2880);
        }
        r.push(0, 2880);
        assert_eq!(r.points(), 1, "points from the old session must not shape the new one");
    }

    #[test]
    fn matching_clocks_report_no_drift() {
        let mut d = Drift::default();
        for second in 0..=60u64 {
            assert_eq!(d.observe(second * BEAT_FRAMES, second * 1000), 0);
        }
        assert!(!d.over_warn());
        assert_eq!(d.worst_ppm(), 0);
        assert_eq!(d.samples(), 60);
    }

    #[test]
    fn a_slow_audio_clock_is_measured_in_ppm() {
        let mut d = Drift::default();
        // 0.1% slow: every audio second takes 1001 ms of wall time.
        let mut ppm = 0;
        for second in 0..=60u64 {
            ppm = d.observe(second * BEAT_FRAMES, second * 1001);
        }
        assert_eq!(ppm, 1000);
        assert!(d.over_warn());
        assert_eq!(d.worst_ppm(), 1000);
    }

    #[test]
    fn a_constant_offset_is_not_drift() {
        let mut d = Drift::default();
        // Startup took 40 ms before the first beat, then the clocks matched exactly.
        for second in 0..=60u64 {
            assert_eq!(d.observe(second * BEAT_FRAMES, second * 1000 + 40), 0);
        }
        assert!(!d.over_warn(), "a fixed offset must not read as a clock difference");
    }

    #[test]
    fn one_late_wake_up_is_skipped_not_averaged() {
        let mut d = Drift::default();
        for second in 0..=30u64 {
            d.observe(second * BEAT_FRAMES, second * 1000);
        }
        // A single 200 ms stall on one beat is smoothed away, not reported as 2000 ppm.
        let after = d.observe(31 * BEAT_FRAMES, 31 * 1000 + 200);
        assert!(after.abs() < WARN_PPM, "{after}");
        assert!(!d.over_warn());
    }

    #[test]
    fn the_estimate_needs_several_beats_before_it_warns() {
        let mut d = Drift::default();
        d.observe(0, 0);
        d.observe(100, 1001);
        assert!(!d.over_warn(), "one sample is not a clock");
        for second in 2..=MIN_SAMPLES {
            d.observe(second * BEAT_FRAMES, second * 1001);
        }
        assert!(d.over_warn());
    }

    #[test]
    fn an_impossible_reading_is_refused_not_used() {
        let mut d = Drift::default();
        d.observe(0, 0);
        // 100 frames in one millisecond cannot be a sound card; it is a measurement fault, so the
        // estimate keeps the last good value and no sample is counted.
        assert_eq!(d.observe(100, 1), 0);
        assert_eq!(d.samples(), 0);
        assert!(!d.over_warn());
        // A believable beat is still taken afterwards.
        assert_eq!(d.observe(200, 1002), 1000);
        assert_eq!(d.samples(), 1);
    }

    #[test]
    fn beats_come_from_the_audio_clock_not_the_wall_clock() {
        let d = Drift::default();
        assert_eq!(d.beats_due(0), 0);
        assert_eq!(d.beats_due(99), 0);
        assert_eq!(d.beats_due(100), 1);
        assert_eq!(d.beats_due(1008), 10);
    }

    #[test]
    fn wall_time_maps_onto_audio_time() {
        let mut d = Drift::default();
        d.observe(0, 0);
        d.observe(100, 1001);
        assert_eq!(d.ppm(), 1000);
        // With the audio clock behind by 1000 ppm, 1001 ms of wall time is 1000 ms of audio.
        assert_eq!(d.audio_ms(1001), 1000);
        assert_eq!(Drift::default().audio_ms(5000), 5000);
    }
}
