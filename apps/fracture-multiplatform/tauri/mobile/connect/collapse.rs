//! Quality-collapse detection and re-probe budget (canon.connect-carousel C7).
//!
//! Pure policy, one owner: the counters live here, not in Kotlin. Android has no
//! observatory "alive" stream, so the collapse signal is the counter condition:
//! no downlink for [`COLLAPSE_WINDOW_MS`] while the uplink keeps growing.

use proxy_core::telemetry::metrics::AndroidVpnMetricsSample;
use proxy_core::xray::connect::probe::{REPROBE_COOLDOWN_SECS, REPROBE_MAX_PER_SESSION};

/// Zero-downlink window that counts as a collapse. canon.connect-carousel C7.
pub const COLLAPSE_WINDOW_MS: i64 = 60_000;

/// `true` when, inside the newest `COLLAPSE_WINDOW_MS`, the downlink counter did
/// not move while the uplink counter grew. Samples of other sessions and stale
/// samples are ignored; fewer samples than the window needs is never a collapse.
#[must_use]
pub fn is_collapsed(samples: &[AndroidVpnMetricsSample]) -> bool {
    let Some(latest) = samples
        .iter()
        .filter(|s| !s.stale)
        .max_by_key(|s| s.sampled_at)
    else {
        return false;
    };
    let window: Vec<&AndroidVpnMetricsSample> = samples
        .iter()
        .filter(|s| {
            !s.stale
                && s.session_id == latest.session_id
                && latest.sampled_at - s.sampled_at <= COLLAPSE_WINDOW_MS
        })
        .collect();
    let Some(oldest) = window.iter().min_by_key(|s| s.sampled_at) else {
        return false;
    };
    if latest.sampled_at - oldest.sampled_at < COLLAPSE_WINDOW_MS - COLLAPSE_SLACK_MS {
        return false;
    }
    window
        .iter()
        .all(|s| s.rx_bytes_total == latest.rx_bytes_total)
        && latest.tx_bytes_total > oldest.tx_bytes_total
}

/// Sampler jitter: the oldest sample may sit slightly inside the window.
const COLLAPSE_SLACK_MS: i64 = 5_000;

/// Whether an automatic re-probe may run now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReprobeDecision {
    Allowed,
    /// Within the cooldown of the previous re-probe.
    CoolingDown,
    /// The per-session cap is used up: keep the session, surface the typed error.
    Exhausted,
}

/// Per-session counters. Reset on every user-initiated connect.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ReprobeBudget {
    used: u32,
    last_unix: Option<u64>,
}

impl ReprobeBudget {
    #[must_use]
    pub fn decide(&self, now_unix: u64) -> ReprobeDecision {
        if self.used >= REPROBE_MAX_PER_SESSION {
            return ReprobeDecision::Exhausted;
        }
        match self.last_unix {
            Some(last) if now_unix.saturating_sub(last) < REPROBE_COOLDOWN_SECS => {
                ReprobeDecision::CoolingDown
            }
            _ => ReprobeDecision::Allowed,
        }
    }

    /// Counts a re-probe that is about to run.
    pub fn record(&mut self, now_unix: u64) {
        self.used = self.used.saturating_add(1);
        self.last_unix = Some(now_unix);
    }

    #[cfg(test)]
    #[must_use]
    pub fn used(&self) -> u32 {
        self.used
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proxy_core::MetricsSource;

    fn sample(at_s: i64, rx: u64, tx: u64) -> AndroidVpnMetricsSample {
        AndroidVpnMetricsSample {
            ping_ms: None,
            ping_sampled_at: None,
            rx_bytes_total: rx,
            tx_bytes_total: tx,
            rx_bps: None,
            tx_bps: None,
            sampled_at: at_s * 1000,
            source: MetricsSource::ProcessCounters,
            stale: false,
            connected_since: None,
            session_id: "s1".into(),
            seq: at_s as u64,
        }
    }

    #[test]
    fn healthy_traffic_is_not_a_collapse() {
        let samples: Vec<_> = (0..=70)
            .step_by(10)
            .map(|t| sample(t, t as u64 * 100, t as u64 * 10))
            .collect();
        assert!(!is_collapsed(&samples));
    }

    #[test]
    fn zero_downlink_with_growing_uplink_for_a_minute_is_a_collapse() {
        let samples: Vec<_> = (0..=70)
            .step_by(10)
            .map(|t| sample(t, 5_000, 100 + t as u64 * 50))
            .collect();
        assert!(is_collapsed(&samples));
    }

    #[test]
    fn idle_link_without_uplink_is_not_a_collapse() {
        let samples: Vec<_> = (0..=70)
            .step_by(10)
            .map(|t| sample(t, 5_000, 900))
            .collect();
        assert!(!is_collapsed(&samples));
    }

    #[test]
    fn window_shorter_than_a_minute_is_not_a_collapse() {
        let samples: Vec<_> = (0..=30)
            .step_by(10)
            .map(|t| sample(t, 5_000, 100 + t as u64 * 50))
            .collect();
        assert!(!is_collapsed(&samples));
    }

    #[test]
    fn late_downlink_inside_window_clears_the_collapse() {
        let mut samples: Vec<_> = (0..=70)
            .step_by(10)
            .map(|t| sample(t, 5_000, 100 + t as u64 * 50))
            .collect();
        samples.last_mut().expect("last").rx_bytes_total = 9_000;
        assert!(!is_collapsed(&samples));
    }

    #[test]
    fn stale_and_foreign_session_samples_are_ignored() {
        let mut samples: Vec<_> = (0..=70)
            .step_by(10)
            .map(|t| sample(t, 5_000, 100 + t as u64 * 50))
            .collect();
        samples[0].session_id = "old".into();
        samples[1].stale = true;
        // Remaining same-session window is 20..=70 = 50s < 55s needed.
        assert!(!is_collapsed(&samples));
    }

    #[test]
    fn budget_allows_cools_down_then_exhausts() {
        let mut budget = ReprobeBudget::default();
        assert_eq!(budget.decide(1_000), ReprobeDecision::Allowed);
        budget.record(1_000);
        assert_eq!(
            budget.decide(1_000 + REPROBE_COOLDOWN_SECS - 1),
            ReprobeDecision::CoolingDown
        );
        assert_eq!(
            budget.decide(1_000 + REPROBE_COOLDOWN_SECS),
            ReprobeDecision::Allowed
        );
        budget.record(2_000);
        budget.record(3_000);
        assert_eq!(budget.used(), REPROBE_MAX_PER_SESSION);
        assert_eq!(budget.decide(1_000_000), ReprobeDecision::Exhausted);
    }
}
