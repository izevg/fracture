//! Desktop health recovery after sleep/wake or stale OS proxy state.

use std::time::{Duration, Instant};

use proxy_core::{IpcCommand, ServiceState, StatusSnapshot};
use tauri::AppHandle;

use crate::ipc::{expect_ok, ipc_call, TrayError};
use crate::types::{RecoveryHint, StatusLabel, StatusView};

const RECOVERY_COOLDOWN: Duration = Duration::from_secs(30);
const MAX_CONSECUTIVE_FAILURES: u32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryKind {
    RestartEngine,
    DisableStaleProxy,
}

/// Tracks cooldown and failure budget for automatic recovery.
#[derive(Debug, Default)]
pub struct RecoveryState {
    last_attempt: Option<Instant>,
    consecutive_failures: u32,
    unrecoverable: bool,
    recovering: bool,
    current_kind: Option<RecoveryKind>,
}

impl RecoveryState {
    pub fn should_attempt(&self) -> bool {
        !self.unrecoverable && !self.recovering && self.cooldown_elapsed()
    }

    pub fn reset_cooldown(&mut self) {
        self.last_attempt = None;
    }

    pub fn record_healthy(&mut self) {
        self.last_attempt = None;
        self.consecutive_failures = 0;
        self.unrecoverable = false;
        self.recovering = false;
        self.current_kind = None;
    }

    pub fn begin_attempt(&mut self, kind: RecoveryKind) {
        self.recovering = true;
        self.current_kind = Some(kind);
        self.last_attempt = Some(Instant::now());
    }

    pub fn record_success(&mut self) {
        self.recovering = false;
        self.consecutive_failures = 0;
        self.unrecoverable = false;
        self.current_kind = None;
    }

    pub fn record_failure(&mut self) {
        self.recovering = false;
        self.consecutive_failures += 1;
        if self.consecutive_failures >= MAX_CONSECUTIVE_FAILURES {
            self.unrecoverable = true;
        }
    }

    pub fn is_unrecoverable(&self) -> bool {
        self.unrecoverable
    }

    fn cooldown_elapsed(&self) -> bool {
        self.last_attempt
            .map(|instant| Instant::now().duration_since(instant) >= RECOVERY_COOLDOWN)
            .unwrap_or(true)
    }
}

/// Detects broken proxy/engine combinations that warrant automatic recovery.
pub fn assess_health(snapshot: &StatusSnapshot) -> Option<RecoveryKind> {
    if snapshot.proxy.enabled && !snapshot.engine.listening {
        if matches!(
            snapshot.service.state,
            ServiceState::Stopped | ServiceState::Error
        ) {
            return Some(RecoveryKind::DisableStaleProxy);
        }
        return Some(RecoveryKind::RestartEngine);
    }
    None
}

pub async fn attempt_recovery(_app: &AppHandle, kind: RecoveryKind) -> Result<(), String> {
    match kind {
        RecoveryKind::RestartEngine => {
            let responses = ipc_call(IpcCommand::RestartEngine)
                .await
                .map_err(TrayError::into_message)?;
            expect_ok(&responses).map_err(TrayError::into_message)?;
            Ok(())
        }
        RecoveryKind::DisableStaleProxy => {
            let responses = ipc_call(IpcCommand::DisableProxy)
                .await
                .map_err(TrayError::into_message)?;
            expect_ok(&responses).map_err(TrayError::into_message)?;
            crate::commands::disable_current_user_proxy().await
        }
    }
}

pub fn apply_recovery_hint(view: &mut StatusView, state: &RecoveryState) {
    if state.recovering {
        view.recovery_hint = Some(RecoveryHint::Recovering);
        view.recovery_message = Some(recovering_message(state.current_kind));
        return;
    }

    let kind = assess_health(&view.snapshot);
    if kind.is_none() {
        view.recovery_hint = None;
        view.recovery_message = None;
        return;
    }

    let kind = kind.expect("kind checked above");
    view.recovery_hint = Some(recovery_hint_for_kind(kind));

    if state.is_unrecoverable() {
        view.label = StatusLabel::Error;
        view.recovery_message = Some(unrecoverable_message(kind));
    } else {
        view.recovery_message = None;
    }
}

fn recovery_hint_for_kind(kind: RecoveryKind) -> RecoveryHint {
    match kind {
        RecoveryKind::RestartEngine => RecoveryHint::RestartEngine,
        RecoveryKind::DisableStaleProxy => RecoveryHint::DisableProxy,
    }
}

fn recovering_message(kind: Option<RecoveryKind>) -> String {
    match kind {
        Some(RecoveryKind::RestartEngine) => "Перезапускаем ядро Xray…".to_string(),
        Some(RecoveryKind::DisableStaleProxy) => {
            "Отключаем устаревший системный прокси…".to_string()
        }
        None => "Восстанавливаем подключение…".to_string(),
    }
}

fn unrecoverable_message(kind: RecoveryKind) -> String {
    match kind {
        RecoveryKind::RestartEngine => {
            "Ядро Xray не отвечает после автоматических попыток восстановления. \
             Перезапустите ядро из меню трея или отключите прокси."
                .to_string()
        }
        RecoveryKind::DisableStaleProxy => "Системный прокси включён без службы Fracture. \
             Отключите прокси вручную из меню трея."
            .to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proxy_core::{EngineStatus, ProxyStatus, ServiceStatus};

    fn snapshot(proxy: ProxyStatus, engine: EngineStatus) -> StatusSnapshot {
        StatusSnapshot {
            service: ServiceStatus::default(),
            engine,
            proxy,
            ..Default::default()
        }
    }

    #[test]
    fn assess_health_disable_stale_when_proxy_on_service_stopped() {
        let snapshot = snapshot(
            ProxyStatus {
                enabled: true,
                user_proxy_enabled: true,
                ..Default::default()
            },
            EngineStatus {
                listening: false,
                ..Default::default()
            },
        );
        let mut snapshot = snapshot;
        snapshot.service.state = ServiceState::Stopped;
        assert_eq!(
            assess_health(&snapshot),
            Some(RecoveryKind::DisableStaleProxy)
        );
    }

    #[test]
    fn assess_health_restart_when_proxy_enabled_service_running_engine_down() {
        let mut snapshot = snapshot(
            ProxyStatus {
                enabled: true,
                user_proxy_enabled: true,
                ..Default::default()
            },
            EngineStatus {
                listening: false,
                ..Default::default()
            },
        );
        snapshot.service.state = ServiceState::Running;
        assert_eq!(assess_health(&snapshot), Some(RecoveryKind::RestartEngine));
    }

    #[test]
    fn assess_health_restart_when_proxy_enabled_engine_down() {
        let mut snapshot = snapshot(
            ProxyStatus {
                enabled: true,
                user_proxy_enabled: true,
                ..Default::default()
            },
            EngineStatus {
                listening: false,
                ..Default::default()
            },
        );
        snapshot.service.state = ServiceState::Running;
        assert_eq!(assess_health(&snapshot), Some(RecoveryKind::RestartEngine));
    }

    #[test]
    fn assess_health_restart_when_user_proxy_stale_engine_down() {
        let mut snapshot = snapshot(
            ProxyStatus {
                enabled: true,
                user_proxy_enabled: true,
                winhttp_enabled: true,
                ..Default::default()
            },
            EngineStatus {
                listening: false,
                ..Default::default()
            },
        );
        snapshot.service.state = ServiceState::Running;
        assert_eq!(assess_health(&snapshot), Some(RecoveryKind::RestartEngine));
    }

    #[test]
    fn assess_health_none_when_os_proxy_off_engine_down() {
        let snapshot = snapshot(
            ProxyStatus {
                enabled: false,
                user_proxy_enabled: true,
                ..Default::default()
            },
            EngineStatus::default(),
        );
        assert_eq!(assess_health(&snapshot), None);
    }

    #[test]
    fn assess_health_none_when_healthy() {
        let snapshot = snapshot(
            ProxyStatus {
                enabled: true,
                user_proxy_enabled: true,
                ..Default::default()
            },
            EngineStatus {
                listening: true,
                ..Default::default()
            },
        );
        assert_eq!(assess_health(&snapshot), None);
    }

    #[test]
    fn assess_health_none_when_fully_disabled() {
        let snapshot = snapshot(ProxyStatus::default(), EngineStatus::default());
        assert_eq!(assess_health(&snapshot), None);
    }

    #[test]
    fn recovery_state_stops_after_max_failures() {
        let mut state = RecoveryState::default();
        for _ in 0..MAX_CONSECUTIVE_FAILURES {
            state.begin_attempt(RecoveryKind::RestartEngine);
            state.record_failure();
        }
        assert!(state.is_unrecoverable());
        assert!(!state.should_attempt());
    }

    #[test]
    fn recovery_state_resets_on_healthy() {
        let mut state = RecoveryState::default();
        state.begin_attempt(RecoveryKind::RestartEngine);
        state.record_failure();
        state.record_healthy();
        assert!(!state.is_unrecoverable());
        assert!(state.should_attempt());
    }
}
