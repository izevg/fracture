//! Xray supervisor: explicit engine state, unexpected-exit restart, backoff.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use proxy_core::ServiceState;

use crate::runtime::engine::{EngineError, XrayEngine};

/// Lifecycle of the supervised xray child.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineState {
    Stopped,
    Starting,
    Ready,
    Failed { code: Option<i32>, at_ms: u64 },
}

impl EngineState {
    pub fn is_running(self) -> bool {
        matches!(self, Self::Starting | Self::Ready)
    }
}

#[derive(Debug, Clone)]
pub struct SupervisorConfig {
    pub backoff: [Duration; 5],
    pub max_restarts: u8,
    /// Reset `restart_attempt` only after the child stayed Ready this long.
    pub stable_ready: Duration,
    /// Tunnel mode: how often the physical default route is checked.
    pub physical_poll: Duration,
    /// Tunnel mode: how long the tun device may take to appear.
    pub tun_up_budget: Duration,
    /// While connected: how often the mixed inbound is probed.
    pub health_poll: Duration,
    /// Consecutive failed probes after which the OS proxy is restored.
    pub health_miss_limit: u8,
}

impl Default for SupervisorConfig {
    fn default() -> Self {
        Self {
            backoff: [
                Duration::from_secs(1),
                Duration::from_secs(2),
                Duration::from_secs(5),
                Duration::from_secs(10),
                Duration::from_secs(10),
            ],
            max_restarts: 5,
            stable_ready: Duration::from_secs(30),
            physical_poll: Duration::from_secs(5),
            tun_up_budget: crate::strategy::TUN_UP_BUDGET,
            health_poll: Duration::from_secs(2),
            health_miss_limit: 3,
        }
    }
}

impl SupervisorConfig {
    pub fn test_fast() -> Self {
        Self {
            backoff: [Duration::from_millis(10); 5],
            max_restarts: 5,
            stable_ready: Duration::from_millis(40),
            physical_poll: Duration::from_millis(30),
            tun_up_budget: Duration::from_millis(600),
            health_poll: Duration::from_millis(30),
            health_miss_limit: 3,
        }
    }

    pub fn backoff_for(&self, attempt: u8) -> Duration {
        let idx = usize::from(attempt.min(4));
        self.backoff[idx]
    }
}

/// Owns restart policy and derives [`ServiceState`] from the child.
pub struct XraySupervisor {
    pub state: EngineState,
    pub desired_connected: bool,
    pub restart_attempt: u8,
    pub gave_up: bool,
    pub config: SupervisorConfig,
    ready_since: Option<Instant>,
}

impl XraySupervisor {
    pub fn new(config: SupervisorConfig) -> Self {
        Self {
            state: EngineState::Stopped,
            desired_connected: false,
            restart_attempt: 0,
            gave_up: false,
            config,
            ready_since: None,
        }
    }

    pub fn service_state(&self) -> ServiceState {
        if self.gave_up {
            ServiceState::Error
        } else {
            ServiceState::Running
        }
    }

    pub async fn start_child(&mut self, engine: &mut XrayEngine) -> Result<(), EngineError> {
        engine.start().await?;
        self.mark_starting();
        Ok(())
    }

    pub(crate) async fn start_inline(
        &mut self,
        engine: &mut XrayEngine,
        config: &[u8],
    ) -> Result<(), EngineError> {
        engine.start_inline(config).await?;
        self.mark_starting();
        Ok(())
    }

    fn mark_starting(&mut self) {
        self.state = EngineState::Starting;
        self.gave_up = false;
    }

    /// Restart the child through the supervisor (stop + start). Used by every
    /// config-driven restart so Starting/exit-watch state stays consistent.
    pub(crate) async fn restart_child(
        &mut self,
        engine: &mut XrayEngine,
    ) -> Result<(), EngineError> {
        self.ready_since = None;
        engine.restart().await?;
        self.state = EngineState::Starting;
        self.gave_up = false;
        Ok(())
    }

    /// Kill a child that failed health (e.g. never listened) without resetting
    /// the crash budget; the caller follows with [`Self::plan_restart`].
    pub(crate) async fn kill_child(&mut self, engine: &mut XrayEngine) {
        let _ = engine.stop().await;
        engine.reap_if_exited();
    }

    pub async fn stop_child(&mut self, engine: &mut XrayEngine) -> Result<(), EngineError> {
        engine.stop().await?;
        self.state = EngineState::Stopped;
        self.restart_attempt = 0;
        self.ready_since = None;
        Ok(())
    }

    pub fn mark_ready(&mut self) {
        self.mark_ready_at(Instant::now());
    }

    pub(crate) fn mark_ready_at(&mut self, now: Instant) {
        self.state = EngineState::Ready;
        self.gave_up = false;
        if self.ready_since.is_none() {
            self.ready_since = Some(now);
        }
    }

    /// Reset crash-budget only after the child stayed Ready for `stable_ready`.
    pub fn maybe_stabilize(&mut self) {
        let Some(since) = self.ready_since else {
            return;
        };
        if !matches!(self.state, EngineState::Ready) {
            return;
        }
        if since.elapsed() >= self.config.stable_ready {
            self.restart_attempt = 0;
        }
    }

    pub fn mark_failed(&mut self, code: Option<i32>) {
        self.ready_since = None;
        self.state = EngineState::Failed {
            code,
            at_ms: now_ms(),
        };
    }

    /// After an unexpected exit while the user still wants connected.
    /// Returns the backoff before the next start, or `None` if giving up.
    pub fn plan_restart(&mut self, code: Option<i32>) -> Option<Duration> {
        self.plan_restart_at(code, Instant::now())
    }

    /// Clock-injected [`Self::plan_restart`]. The stability decision reads
    /// `ready_since` BEFORE `mark_failed` clears it: a child that was Ready for
    /// `stable_ready` earns a fresh crash budget.
    pub(crate) fn plan_restart_at(&mut self, code: Option<i32>, now: Instant) -> Option<Duration> {
        let was_stable = self.state == EngineState::Ready
            && self.ready_since.is_some_and(|since| {
                now.saturating_duration_since(since) >= self.config.stable_ready
            });
        if was_stable {
            self.restart_attempt = 0;
        }
        self.mark_failed(code);
        if !self.desired_connected {
            return None;
        }
        if self.restart_attempt >= self.config.max_restarts {
            self.gave_up = true;
            return None;
        }
        let delay = self.config.backoff_for(self.restart_attempt);
        self.restart_attempt = self.restart_attempt.saturating_add(1);
        Some(delay)
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn five_restarts_then_give_up() {
        let mut supervisor = XraySupervisor::new(SupervisorConfig::test_fast());
        supervisor.desired_connected = true;
        for expected in 1..=5 {
            let delay = supervisor.plan_restart(Some(1));
            assert!(delay.is_some(), "restart {expected} should be scheduled");
            assert!(!supervisor.gave_up);
        }
        assert!(supervisor.plan_restart(Some(1)).is_none());
        assert!(supervisor.gave_up);
        assert_eq!(supervisor.service_state(), ServiceState::Error);
    }

    #[test]
    fn exits_after_stable_ready_never_give_up() {
        let mut supervisor = XraySupervisor::new(SupervisorConfig {
            stable_ready: Duration::from_secs(30),
            ..SupervisorConfig::test_fast()
        });
        supervisor.desired_connected = true;
        let mut now = Instant::now();
        for _ in 0..8 {
            supervisor.mark_ready_at(now);
            now += Duration::from_secs(31);
            assert!(supervisor.plan_restart_at(Some(1), now).is_some());
            assert!(!supervisor.gave_up);
            assert_eq!(supervisor.restart_attempt, 1);
        }
    }

    #[test]
    fn exits_before_stable_ready_still_give_up() {
        let mut supervisor = XraySupervisor::new(SupervisorConfig {
            stable_ready: Duration::from_secs(30),
            ..SupervisorConfig::test_fast()
        });
        supervisor.desired_connected = true;
        let mut now = Instant::now();
        for _ in 0..5 {
            supervisor.mark_ready_at(now);
            now += Duration::from_secs(5);
            assert!(supervisor.plan_restart_at(Some(1), now).is_some());
        }
        supervisor.mark_ready_at(now);
        assert!(supervisor.plan_restart_at(Some(1), now).is_none());
        assert!(supervisor.gave_up);
    }

    #[test]
    fn no_restart_when_user_disconnected() {
        let mut supervisor = XraySupervisor::new(SupervisorConfig::default());
        supervisor.desired_connected = false;
        assert!(supervisor.plan_restart(Some(9)).is_none());
        assert!(!supervisor.gave_up);
        assert!(matches!(
            supervisor.state,
            EngineState::Failed { code: Some(9), .. }
        ));
    }

    #[test]
    fn mark_ready_does_not_reset_attempts_until_stable() {
        let mut supervisor = XraySupervisor::new(SupervisorConfig {
            stable_ready: Duration::from_secs(30),
            ..SupervisorConfig::test_fast()
        });
        supervisor.desired_connected = true;
        supervisor.restart_attempt = 3;
        supervisor.mark_ready();
        supervisor.maybe_stabilize();
        assert_eq!(supervisor.restart_attempt, 3);
        assert_eq!(supervisor.state, EngineState::Ready);
    }
}
