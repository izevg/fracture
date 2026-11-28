//! Quality-collapse detection and re-probe budget. canon.connect-carousel C7.
//!
//! Pure state machines: the actor feeds samples and clocks, owns the counters.

use std::time::{Duration, Instant};

use proxy_core::xray::connect::probe::{REPROBE_COOLDOWN_SECS, REPROBE_MAX_PER_SESSION};
use proxy_core::ProxyError;

/// Consecutive "active outbound not alive" samples that count as collapse.
pub const DEAD_SAMPLES_LIMIT: u32 = 3;
/// Downlink stall with growing uplink that counts as collapse.
pub const STALL_WINDOW_MS: i64 = 60_000;

/// One observation of the running session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QualitySample {
    /// Observatory verdict for the active outbound; `None` = no data yet.
    pub alive: Option<bool>,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub at_ms: i64,
}

#[derive(Debug, Default)]
pub struct CollapseDetector {
    dead_streak: u32,
    last: Option<(u64, u64)>,
    stall_since_ms: Option<i64>,
}

impl CollapseDetector {
    /// Returns true once per detected collapse and resets itself.
    pub fn observe(&mut self, sample: QualitySample) -> bool {
        match sample.alive {
            Some(false) => self.dead_streak += 1,
            Some(true) => self.dead_streak = 0,
            None => {}
        }
        let stalled = self.update_stall(sample);
        if self.dead_streak >= DEAD_SAMPLES_LIMIT || stalled {
            self.reset();
            return true;
        }
        false
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    fn update_stall(&mut self, sample: QualitySample) -> bool {
        let previous = self.last.replace((sample.rx_bytes, sample.tx_bytes));
        let Some((rx0, tx0)) = previous else {
            return false;
        };
        let counters_reset = sample.rx_bytes < rx0 || sample.tx_bytes < tx0;
        if counters_reset || sample.rx_bytes > rx0 || sample.tx_bytes == tx0 {
            // Downlink moved, or nothing was sent: not a stall.
            self.stall_since_ms = None;
            return false;
        }
        let since = *self.stall_since_ms.get_or_insert(sample.at_ms);
        sample.at_ms - since >= STALL_WINDOW_MS
    }
}

/// Why an automatic re-probe was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReprobeDenied {
    Cooldown,
    SessionLimit,
}

/// Cooldown and per-session cap for automatic re-probes.
#[derive(Debug, Default)]
pub struct ReprobeBudget {
    last: Option<Instant>,
    used: u32,
}

impl ReprobeBudget {
    /// Starts a re-probe if allowed; counts it.
    pub fn try_start(&mut self, now: Instant) -> Result<(), ReprobeDenied> {
        if self.used >= REPROBE_MAX_PER_SESSION {
            return Err(ReprobeDenied::SessionLimit);
        }
        if self.last.is_some_and(|at| {
            now.saturating_duration_since(at) < Duration::from_secs(REPROBE_COOLDOWN_SECS)
        }) {
            return Err(ReprobeDenied::Cooldown);
        }
        self.last = Some(now);
        self.used += 1;
        Ok(())
    }

    /// Pretends the cooldown has passed; the per-session cap stays (tests).
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn expire_cooldown(&mut self) {
        self.last = None;
    }

    /// A new user-initiated session starts with a fresh budget.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn used(&self) -> u32 {
        self.used
    }
}

/// Everything the command actor tracks for the carousel between commands.
#[derive(Debug, Default)]
pub struct CarouselState {
    pub collapse: CollapseDetector,
    pub reprobe: ReprobeBudget,
    pub last_sample: Option<Instant>,
    /// Typed condition to show next to a connected session (exhausted / unavailable).
    pub warning: Option<ProxyError>,
    /// `connect.reprobe_exhausted` was already surfaced for this session (log once).
    pub exhausted_reported: bool,
    /// The Enable in flight has proof of egress (a carousel PASS or a passed egress
    /// gate); nothing is left to prove. Reset at the start of every Enable.
    pub egress_proven: bool,
}

impl CarouselState {
    /// An explicit Connect starts a new session: fresh budget, nothing reported yet.
    pub fn begin_session(&mut self) {
        self.reprobe.reset();
        self.exhausted_reported = false;
    }

    /// Fresh quality baseline for a session that just became Ready.
    pub fn begin_watch(&mut self) {
        self.collapse.reset();
        self.last_sample = Some(Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(alive: Option<bool>, rx: u64, tx: u64, at_ms: i64) -> QualitySample {
        QualitySample {
            alive,
            rx_bytes: rx,
            tx_bytes: tx,
            at_ms,
        }
    }

    #[test]
    fn three_dead_samples_in_a_row_collapse_and_a_live_one_resets() {
        let mut d = CollapseDetector::default();
        assert!(!d.observe(sample(Some(false), 0, 0, 0)));
        assert!(!d.observe(sample(Some(false), 0, 0, 10)));
        assert!(!d.observe(sample(Some(true), 0, 0, 20)));
        assert!(!d.observe(sample(Some(false), 0, 0, 30)));
        assert!(!d.observe(sample(Some(false), 0, 0, 40)));
        assert!(d.observe(sample(Some(false), 0, 0, 50)));
        // Detector rearmed after firing.
        assert!(!d.observe(sample(Some(false), 0, 0, 60)));
    }

    #[test]
    fn missing_observatory_data_never_counts_as_dead() {
        let mut d = CollapseDetector::default();
        for i in 0..10 {
            assert!(!d.observe(sample(None, 0, 0, i * 10_000)));
        }
    }

    #[test]
    fn zero_downlink_with_growing_uplink_for_60s_collapses() {
        let mut d = CollapseDetector::default();
        assert!(!d.observe(sample(Some(true), 1_000, 100, 0)));
        assert!(!d.observe(sample(Some(true), 1_000, 200, 10_000)));
        assert!(!d.observe(sample(Some(true), 1_000, 300, 40_000)));
        assert!(!d.observe(sample(Some(true), 1_000, 400, 69_999)));
        assert!(d.observe(sample(Some(true), 1_000, 500, 70_000)));
    }

    #[test]
    fn downlink_progress_or_idle_uplink_resets_the_stall_window() {
        let mut d = CollapseDetector::default();
        d.observe(sample(Some(true), 1_000, 100, 0));
        d.observe(sample(Some(true), 1_000, 200, 10_000));
        // Downlink moved.
        assert!(!d.observe(sample(Some(true), 2_000, 300, 50_000)));
        assert!(!d.observe(sample(Some(true), 2_000, 400, 60_000)));
        // Idle (no uplink growth) restarts the window.
        assert!(!d.observe(sample(Some(true), 2_000, 400, 100_000)));
        assert!(!d.observe(sample(Some(true), 2_000, 500, 110_000)));
        assert!(!d.observe(sample(Some(true), 2_000, 600, 160_000)));
        assert!(d.observe(sample(Some(true), 2_000, 700, 170_000)));
    }

    #[test]
    fn counter_reset_is_not_a_stall() {
        let mut d = CollapseDetector::default();
        d.observe(sample(Some(true), 5_000, 5_000, 0));
        d.observe(sample(Some(true), 5_000, 6_000, 10_000));
        assert!(!d.observe(sample(Some(true), 0, 10, 80_000)));
    }

    #[test]
    fn budget_enforces_cooldown_then_session_cap() {
        let mut b = ReprobeBudget::default();
        let t0 = Instant::now();
        assert_eq!(b.try_start(t0), Ok(()));
        assert_eq!(
            b.try_start(t0 + Duration::from_secs(REPROBE_COOLDOWN_SECS - 1)),
            Err(ReprobeDenied::Cooldown)
        );
        let t1 = t0 + Duration::from_secs(REPROBE_COOLDOWN_SECS);
        assert_eq!(b.try_start(t1), Ok(()));
        let t2 = t1 + Duration::from_secs(REPROBE_COOLDOWN_SECS);
        assert_eq!(b.try_start(t2), Ok(()));
        assert_eq!(b.used(), 3);
        let t3 = t2 + Duration::from_secs(REPROBE_COOLDOWN_SECS * 10);
        assert_eq!(b.try_start(t3), Err(ReprobeDenied::SessionLimit));
        b.reset();
        assert_eq!(b.try_start(t3), Ok(()));
    }
}
