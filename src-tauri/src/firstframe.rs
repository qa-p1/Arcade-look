//! Instant surfaces (PERF-3): the time from a preview request to the window's first shown frame.
//!
//! One sample per showing: from the moment a request reached Look (Space in the file manager, the global
//! shortcut, another Arcade app's `look.preview`) to the moment the page has painted the preview and the
//! window is shown. `app.status` reports the last 20 as `status.firstFrameMs = {last, p95, samples}`.
//! This mirrors Arcade Link 1.4's `perf::FirstFrameStats` (same window, nearest-rank p95 and JSON), so the
//! module can give way to Link's once Look's Link pin reaches 1.4.

use std::collections::VecDeque;
use std::time::Instant;

use serde_json::{json, Value};

/// How many recent showings the percentile covers.
pub const WINDOW: usize = 20;

/// The last [`WINDOW`] request-to-first-frame times, in milliseconds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FirstFrameStats {
    samples: VecDeque<u32>,
}

impl FirstFrameStats {
    /// Adds one showing's time, dropping the oldest beyond the window.
    pub fn record(&mut self, ms: u32) {
        if self.samples.len() == WINDOW {
            self.samples.pop_front();
        }
        self.samples.push_back(ms);
    }

    /// Adds the time since `requested`, rounded up to whole milliseconds.
    pub fn record_since(&mut self, requested: Instant) -> u32 {
        let ms = requested
            .elapsed()
            .as_micros()
            .div_ceil(1000)
            .min(u128::from(u32::MAX)) as u32;
        self.record(ms);
        ms
    }

    pub fn last(&self) -> Option<u32> {
        self.samples.back().copied()
    }

    /// The 95th percentile (nearest rank: the `ceil(0.95 n)`-th smallest) of the samples kept.
    pub fn p95(&self) -> Option<u32> {
        if self.samples.is_empty() {
            return None;
        }
        let mut sorted: Vec<u32> = self.samples.iter().copied().collect();
        sorted.sort_unstable();
        let rank = (sorted.len() * 95).div_ceil(100).max(1);
        Some(sorted[rank - 1])
    }

    pub fn samples(&self) -> usize {
        self.samples.len()
    }

    /// `{"last": ms, "p95": ms, "samples": n}`; `last` and `p95` are null before the first showing.
    pub fn to_json(&self) -> Value {
        json!({"last": self.last(), "p95": self.p95(), "samples": self.samples()})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_stats_report_nulls() {
        let stats = FirstFrameStats::default();
        assert_eq!(
            stats.to_json(),
            json!({"last": null, "p95": null, "samples": 0})
        );
    }

    #[test]
    fn p95_is_the_nearest_rank_of_the_last_twenty() {
        let mut stats = FirstFrameStats::default();
        stats.record(40);
        assert_eq!((stats.last(), stats.p95()), (Some(40), Some(40)));
        // 1..=25: only 6..=25 stay; the 19th smallest of those is 24.
        let mut stats = FirstFrameStats::default();
        for ms in 1..=25 {
            stats.record(ms);
        }
        assert_eq!(stats.samples(), WINDOW);
        assert_eq!(stats.last(), Some(25));
        assert_eq!(stats.p95(), Some(24));
        assert_eq!(
            stats.to_json(),
            json!({"last": 25, "p95": 24, "samples": 20})
        );
    }

    #[test]
    fn one_slow_cold_open_in_twenty_does_not_set_the_p95() {
        let mut stats = FirstFrameStats::default();
        stats.record(900);
        for _ in 0..19 {
            stats.record(30);
        }
        assert_eq!(stats.p95(), Some(30));
        // Twenty-one samples: the first cold open leaves the window; one new slow one in twenty still
        // doesn't set the p95 (nearest rank 19 of 20), two do.
        stats.record(950);
        assert_eq!(stats.samples(), WINDOW);
        assert!(!stats.samples.contains(&900));
        assert_eq!((stats.last(), stats.p95()), (Some(950), Some(30)));
        stats.record(960);
        assert_eq!(stats.p95(), Some(950));
    }

    #[test]
    fn record_since_rounds_up() {
        let mut stats = FirstFrameStats::default();
        let ms = stats.record_since(Instant::now());
        assert!(ms <= 1000, "{ms}");
        assert_eq!(stats.last(), Some(ms));
    }
}
