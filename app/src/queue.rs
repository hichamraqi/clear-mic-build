//! Adaptive audio-queue guard, shared by the capture and render paths. Pure and device-free.
//!
//! A fixed depth limit is wrong for every machine: a virtual cable already stands at 50-80 ms before
//! any audio is processed, so a fixed "safe" line either counts normal cable depth as backlog or lets
//! the ring reach its edge before anything is logged. The guard learns the standing depth of the route
//! from the running session, warns when the queue grows past it, and - on a ring it may trim - acts a
//! reserve below the edge, while the newest audio can still be played instead of the session stopping.
//!
//! Depths are milliseconds of queued audio.

/// Audio allowed above the learned standing depth before the guard warns.
pub const MARGIN_MS: usize = 40;
/// Newest audio kept after a trim: two 10 ms frames, the same rule the capture ring uses.
pub const TRIM_MS: usize = 20;
/// The guard acts this far below the ring's own edge, never at the edge itself.
pub const RESERVE_MS: usize = 20;
/// Observations spent learning the standing depth (300 frames is about three seconds).
pub const LEARN_OBSERVATIONS: u64 = 300;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Depth is within the learned standing depth plus the margin.
    Ok,
    /// The depth just crossed the warning line. Returned once per crossing, so the log gets one line.
    Warn { depth_ms: usize, limit_ms: usize },
    /// The depth reached the ring edge minus the reserve: discard all but the newest `to_ms`.
    Trim { to_ms: usize },
}

pub struct QueueGuard {
    capacity_ms: usize,
    floor_ms: usize,
    learning: Vec<usize>,
    learned: bool,
    warned: bool,
    warnings: u64,
    trims: u64,
    trim: bool,
}

impl QueueGuard {
    /// A guard for a ring the caller may trim (the capture ring).
    pub fn new(capacity_ms: usize) -> Self {
        Self::with_trim(capacity_ms, true)
    }
    /// A guard for a ring that may only be reported (the render ring: dropping audio there is a gap).
    pub fn warning_only(capacity_ms: usize) -> Self {
        Self::with_trim(capacity_ms, false)
    }
    fn with_trim(capacity_ms: usize, trim: bool) -> Self {
        Self {
            capacity_ms,
            floor_ms: 0,
            learning: Vec::with_capacity(LEARN_OBSERVATIONS as usize),
            learned: false,
            warned: false,
            warnings: 0,
            trims: 0,
            trim,
        }
    }
    /// Forgets what it learned: a different device has a different standing depth.
    pub fn reset_learning(&mut self) {
        let trim = self.trim;
        *self = Self::with_trim(self.capacity_ms, trim);
    }
    /// The standing latency learned in the learning window: the median depth, not the smallest one,
    /// so a single quiet moment cannot set the line for the whole session.
    pub fn floor_ms(&self) -> usize {
        self.floor_ms
    }
    pub fn warnings(&self) -> u64 {
        self.warnings
    }
    pub fn trims(&self) -> u64 {
        self.trims
    }
    /// The line this guard warns at: the learned standing depth plus the margin.
    pub fn warn_line_ms(&self) -> usize {
        self.floor_ms().saturating_add(MARGIN_MS)
    }
    /// The line this guard acts at: a reserve below the ring edge.
    pub fn act_line_ms(&self) -> usize {
        self.capacity_ms.saturating_sub(RESERVE_MS)
    }
    pub fn observe(&mut self, depth_ms: usize) -> Verdict {
        if !self.learned {
            self.learning.push(depth_ms);
            if self.learning.len() as u64 >= LEARN_OBSERVATIONS {
                let mut seen = self.learning.clone();
                seen.sort_unstable();
                self.floor_ms = seen[seen.len() / 2];
                self.learning.clear();
                self.learned = true;
            }
            return Verdict::Ok;
        }
        let edge = self.act_line_ms();
        if depth_ms >= edge {
            if !self.trim {
                return self.warn_once(depth_ms, edge);
            }
            self.warned = false;
            self.trims += 1;
            return Verdict::Trim { to_ms: TRIM_MS.min(edge) };
        }
        if depth_ms > self.warn_line_ms() {
            return self.warn_once(depth_ms, self.warn_line_ms());
        }
        self.warned = false;
        Verdict::Ok
    }
    /// Reports the depth that was actually measured, not the line it crossed.
    fn warn_once(&mut self, depth_ms: usize, limit_ms: usize) -> Verdict {
        if self.warned {
            return Verdict::Ok;
        }
        self.warned = true;
        self.warnings += 1;
        Verdict::Warn { depth_ms, limit_ms }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs the learning phase at a standing depth of `floor_ms`.
    fn learned(guard: &mut QueueGuard, floor_ms: usize) {
        for _ in 0..LEARN_OBSERVATIONS {
            assert_eq!(guard.observe(floor_ms), Verdict::Ok);
        }
    }

    #[test]
    fn learns_the_standing_depth_and_ignores_it() {
        let mut g = QueueGuard::new(320);
        learned(&mut g, 70);
        assert_eq!(g.floor_ms(), 70);
        assert_eq!(g.warn_line_ms(), 110);
        assert_eq!(g.act_line_ms(), 300);
        // Normal cable depth is not backlog: no warning and no trim, however long it lasts.
        for _ in 0..10_000 {
            assert_eq!(g.observe(70), Verdict::Ok);
            assert_eq!(g.observe(105), Verdict::Ok);
        }
        assert_eq!(g.warnings(), 0);
        assert_eq!(g.trims(), 0);
    }

    #[test]
    fn warns_once_per_crossing() {
        let mut g = QueueGuard::new(320);
        learned(&mut g, 60);
        assert!(matches!(g.observe(120), Verdict::Warn { limit_ms: 100, .. }));
        // Still above the line: no second line in the log for the same crossing.
        for _ in 0..50 {
            assert_eq!(g.observe(130), Verdict::Ok);
        }
        assert_eq!(g.warnings(), 1);
        // Back under the line, then over again: a new crossing is logged.
        assert_eq!(g.observe(60), Verdict::Ok);
        assert!(matches!(g.observe(105), Verdict::Warn { limit_ms: 100, .. }));
        assert_eq!(g.warnings(), 2);
    }

    #[test]
    fn trims_a_reserve_below_the_edge_not_at_it() {
        let mut g = QueueGuard::new(320);
        learned(&mut g, 60);
        // 280 ms is under the act line (300): it is reported, and the backlog still plays late.
        assert!(matches!(g.observe(280), Verdict::Warn { limit_ms: 100, .. }));
        assert_eq!(g.trims(), 0);
        // At the act line the guard trims to the newest 20 ms instead of letting the ring fill.
        assert_eq!(g.observe(300), Verdict::Trim { to_ms: 20 });
        assert_eq!(g.trims(), 1);
        assert_eq!(g.observe(320), Verdict::Trim { to_ms: 20 });
        assert_eq!(g.trims(), 2);
    }

    #[test]
    fn a_warning_only_guard_never_asks_to_trim() {
        // The render ring must not drop audio: it reports at the act line and nothing else.
        let mut g = QueueGuard::warning_only(120);
        learned(&mut g, 50);
        assert_eq!(g.act_line_ms(), 100);
        assert!(matches!(g.observe(100), Verdict::Warn { limit_ms: 100, .. }));
        assert_eq!(g.observe(119), Verdict::Ok);
        assert_eq!(g.trims(), 0);
        assert_eq!(g.warnings(), 1);
    }

    #[test]
    fn learning_phase_never_warns_or_trims_and_takes_the_median() {
        let mut g = QueueGuard::new(320);
        // Startup prefill and one quiet moment are learned, not acted on.
        assert_eq!(g.observe(280), Verdict::Ok);
        assert_eq!(g.observe(0), Verdict::Ok);
        assert_eq!(g.warnings(), 0);
        assert_eq!(g.trims(), 0);
        // The median of the window is the standing depth, so one quiet frame does not set the line.
        assert_eq!(g.floor_ms(), 0);
    }

    #[test]
    fn a_new_device_starts_learning_again() {
        let mut g = QueueGuard::new(320);
        learned(&mut g, 60);
        assert_eq!(g.floor_ms(), 60);
        g.reset_learning();
        assert_eq!(g.floor_ms(), 0);
        // The old line is gone until the new device has been learned.
        assert_eq!(g.observe(200), Verdict::Ok);
        learned(&mut g, 90);
        assert_eq!(g.floor_ms(), 90);
        assert!(matches!(g.observe(140), Verdict::Warn { depth_ms: 140, limit_ms: 130 }));
    }

    #[test]
    fn the_warning_reports_the_depth_that_was_measured() {
        let mut g = QueueGuard::new(320);
        learned(&mut g, 50);
        assert_eq!(g.observe(145), Verdict::Warn { depth_ms: 145, limit_ms: 90 });
    }
    #[test]
    fn sustained_pressure_stays_bounded_and_trim_only_happens_at_the_edge() {
        // A sawtooth backlog over a long session: the guard must never panic, must warn once per
        // crossing, and must ask for a trim only when the ring is actually at its edge.
        let mut g = QueueGuard::new(320);
        learned(&mut g, 60);
        assert_eq!(g.act_line_ms(), 300);
        let (mut warns, mut trims) = (0u64, 0u64);
        for n in 0..100_000usize {
            match g.observe((n % 400).min(319)) {
                Verdict::Warn { limit_ms, .. } => {
                    assert_eq!(limit_ms, 100);
                    warns += 1;
                }
                Verdict::Trim { to_ms } => {
                    assert_eq!(to_ms, 20);
                    trims += 1;
                }
                Verdict::Ok => {}
            }
        }
        assert_eq!(g.warnings(), warns);
        assert_eq!(g.trims(), trims);
        assert!(warns > 0 && trims > 0);
    }

    #[test]
    fn a_stall_after_learning_warns_then_clears_at_the_line() {
        let mut g = QueueGuard::new(320);
        learned(&mut g, 60);
        assert_eq!(g.observe(160), Verdict::Warn { depth_ms: 160, limit_ms: 100 });
        assert_eq!(g.observe(90), Verdict::Ok);
        // Exactly on the line is not past it, and does not count as a second crossing.
        assert_eq!(g.observe(100), Verdict::Ok);
        assert_eq!(g.warnings(), 1);
        assert_eq!(g.observe(101), Verdict::Warn { depth_ms: 101, limit_ms: 100 });
        assert_eq!(g.warnings(), 2);
    }
}
