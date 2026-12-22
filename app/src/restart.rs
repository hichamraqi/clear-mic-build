//! Restart-loop guard for an in-process audio-engine restart. Pure and device-free.
//!
//! A device fault (the microphone stops delivering frames, or a WinMM call fails) must not end the
//! program: the engine is re-opened inside the same process. But a fault that repeats means the
//! machine cannot run the session at all, and retrying forever would look like a working app that
//! never produces audio. Three restarts inside five minutes are allowed; the fourth request is refused
//! and the session stops with a message the member can act on.

use std::collections::VecDeque;

/// Sliding window for restart accounting.
pub const WINDOW_MS: u64 = 300_000;
/// Restarts allowed inside the window before the session stops instead of looping.
pub const MAX_IN_WINDOW: usize = 3;
/// How long a session waits for a disconnected device to come back before it stops. While it waits the
/// window stays open, the status line counts the wait, and a re-plug resumes the session by itself.
pub const DEVICE_WAIT_SECS: u64 = 60;
/// Shown to the member when a restart is refused.
pub const REFUSED_TEXT: &str =
    "The audio engine restarted three times in five minutes, so it is stopped instead of looping. Check the microphone and the virtual cable, then press Start.";
/// Shown to the member when the device never came back inside the wait.
pub const GONE_TEXT: &str =
    "The microphone stayed disconnected, so the session stopped [R-13]. Plug it back in and press Start: the window stays open and your settings are kept.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Restart {
    /// The restart may go ahead; `count` restarts have happened inside the window, this one included.
    Allowed { count: usize },
    /// Refused: the window already holds the maximum.
    Refused { count: usize },
}

#[derive(Default)]
pub struct Guard {
    times: VecDeque<u64>,
    total: u64,
}

impl Guard {
    /// Asks to restart the engine at `now_ms` (milliseconds since the session began).
    pub fn request(&mut self, now_ms: u64) -> Restart {
        while self.times.front().is_some_and(|&t| now_ms.saturating_sub(t) > WINDOW_MS) {
            self.times.pop_front();
        }
        if self.times.len() >= MAX_IN_WINDOW {
            return Restart::Refused { count: self.times.len() };
        }
        self.times.push_back(now_ms);
        self.total += 1;
        Restart::Allowed { count: self.times.len() }
    }
    /// Restarts still inside the window.
    pub fn recent(&self) -> usize {
        self.times.len()
    }
    /// Restarts made in the whole session.
    pub fn total(&self) -> u64 {
        self.total
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_restarts_are_allowed_and_the_fourth_is_refused() {
        let mut g = Guard::default();
        assert_eq!(g.request(1_000), Restart::Allowed { count: 1 });
        assert_eq!(g.request(60_000), Restart::Allowed { count: 2 });
        assert_eq!(g.request(61_000), Restart::Allowed { count: 3 });
        assert_eq!(g.request(62_000), Restart::Refused { count: 3 });
        assert_eq!(g.total(), 3);
        assert_eq!(g.recent(), 3);
    }

    #[test]
    fn the_window_slides_so_an_old_restart_does_not_block_forever() {
        let mut g = Guard::default();
        assert_eq!(g.request(0), Restart::Allowed { count: 1 });
        assert_eq!(g.request(10_000), Restart::Allowed { count: 2 });
        assert_eq!(g.request(20_000), Restart::Allowed { count: 3 });
        // Five minutes and a millisecond after the first one, the other two are still inside.
        assert_eq!(g.request(WINDOW_MS + 1), Restart::Allowed { count: 3 });
        assert_eq!(g.total(), 4);
    }

    #[test]
    fn a_burst_of_requests_cannot_get_past_the_limit() {
        let mut g = Guard::default();
        for _ in 0..50 {
            let _ = g.request(5_000);
        }
        assert_eq!(g.total(), MAX_IN_WINDOW as u64);
        assert_eq!(g.request(5_001), Restart::Refused { count: 3 });
    }

    #[test]
    fn the_messages_tell_the_member_what_to_do() {
        assert!(REFUSED_TEXT.contains("three times in five minutes"));
        assert!(REFUSED_TEXT.contains("press Start"));
        assert!(GONE_TEXT.contains("[R-13]"));
        assert!(GONE_TEXT.contains("stays open"));
        assert_eq!(DEVICE_WAIT_SECS, 60);
    }
}
