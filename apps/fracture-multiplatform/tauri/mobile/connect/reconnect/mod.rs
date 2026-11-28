//! Collapse watchdog and controlled reconnect (canon.connect-carousel C8, amend1 R4/R6).
//!
//! A child of `connect`: it drives [`ConnectState`] and the shared session helpers of the
//! parent, and owns only the watchdog loop and the reconnect flow.

use std::future::Future;
use std::time::Duration;

use tauri::{AppHandle, Manager};

use super::collapse::{is_collapsed, ReprobeDecision};
use super::{now_unix, resolve, start_session, stop_session, stop_session_and_clear, ConnectState};
use crate::android::vpn_plugin::{self, AndroidVpnState, RelayLossReason};
use crate::mobile::{
    commit_resolved_discovery, commit_revoked_discovery, discovery, persistence, subscription,
    vpn_session_active, DiscoveryCommitMode, DiscoveryCommitToken, MobileFoundationState,
};

/// Reaction triggered when Kotlin's single lease/expiry owner reports a relay lease loss.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RelayLossAction {
    RefreshAndReconnect,
    ControlledReconnect,
    StopRevoked,
    StopWithdrawn,
}

pub(super) fn classify_relay_loss(reason: RelayLossReason) -> RelayLossAction {
    match reason {
        RelayLossReason::PermissionRevoked => RelayLossAction::StopRevoked,
        RelayLossReason::Withdrawn => RelayLossAction::StopWithdrawn,
        RelayLossReason::LeaseExpired => RelayLossAction::RefreshAndReconnect,
        RelayLossReason::NetworkChanged
        | RelayLossReason::TransportLost
        | RelayLossReason::BootstrapUnavailable
        | RelayLossReason::DnsFailed
        | RelayLossReason::PeerIncompatible
        | RelayLossReason::EndpointBlocked
        | RelayLossReason::DeadlineExceeded
        | RelayLossReason::Canceled
        | RelayLossReason::InternalError => RelayLossAction::ControlledReconnect,
    }
}

/// Watchdog poll period.
const WATCH_PERIOD: Duration = Duration::from_secs(10);
/// How long a controlled reconnect waits for the old session to go down.
const STOP_WAIT: Duration = Duration::from_secs(10);
const STOP_POLL: Duration = Duration::from_millis(200);

pub(super) fn spawn_watchdog(app: AppHandle, generation: u64) {
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(WATCH_PERIOD).await;
            let state = &app.state::<MobileFoundationState>().connect;
            if !state.is_current(generation) {
                return;
            }
            if let Some(active_relay) = state.active_relay() {
                let relay_app = app.clone();
                if let Ok(Ok(relay_status)) = tauri::async_runtime::spawn_blocking(move || {
                    vpn_plugin::get_relay_status(&relay_app, true)
                })
                .await
                {
                    if let Some(reason) = relay_status.last_loss_reason {
                        let same_session = relay_status
                            .last_loss_session_id
                            .as_deref()
                            .is_none_or(|sid| sid == active_relay.session_id);
                        let same_gen = relay_status
                            .last_loss_generation
                            .is_none_or(|g| u64::try_from(g).ok() == Some(generation));
                        let same_attempt =
                            match (active_relay.attempt_id, relay_status.last_loss_attempt_id) {
                                (Some(expected), Some(actual)) => expected == actual,
                                _ => true,
                            };
                        if same_session && same_gen && same_attempt {
                            state.clear_active_relay();
                            match classify_relay_loss(reason) {
                                RelayLossAction::StopRevoked | RelayLossAction::StopWithdrawn => {
                                    state.end_session();
                                    let _ = stop_session_and_clear(&app).await;
                                    return;
                                }
                                RelayLossAction::RefreshAndReconnect => {
                                    let foundation = app.state::<MobileFoundationState>();
                                    if refresh_discovery(
                                        &app,
                                        &foundation,
                                        foundation.commit_token(),
                                    )
                                    .await
                                        == DiscoveryRefresh::Revoked
                                    {
                                        return;
                                    }
                                    let _ =
                                        controlled_reconnect(&app, &foundation, generation).await;
                                    continue;
                                }
                                RelayLossAction::ControlledReconnect => {
                                    let foundation = app.state::<MobileFoundationState>();
                                    let _ =
                                        controlled_reconnect(&app, &foundation, generation).await;
                                    continue;
                                }
                            }
                        }
                    }
                }
            }
            let history = {
                let app = app.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    let status = vpn_plugin::get_vpn_status(&app)?;
                    if status.state != AndroidVpnState::Connected {
                        // Not up (reconnecting, stopped, error): nothing to judge, or nothing to watch.
                        return Ok((status, Vec::new()));
                    }
                    vpn_plugin::get_vpn_metrics_history(&app).map(|samples| (status, samples))
                })
                .await
            };
            let (status, samples) = match history {
                Ok(Ok(pair)) => pair,
                Ok(Err(error)) => {
                    log::warn!("[fracture] connect watchdog read failed: {error}");
                    continue;
                }
                Err(error) => {
                    log::warn!("[fracture] connect watchdog task failed: {error}");
                    continue;
                }
            };
            if !vpn_session_active(status.state) {
                return;
            }
            if !is_collapsed(&samples) {
                continue;
            }
            if !handle_collapse(&app, generation).await {
                return;
            }
        }
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DiscoveryRefresh {
    Committed(DiscoveryCommitToken),
    Revoked,
    Unavailable,
}

/// Refreshes discovery through the same commit gate as a manual subscription refresh.
pub(super) async fn refresh_discovery(
    app: &AppHandle,
    foundation: &MobileFoundationState,
    token: DiscoveryCommitToken,
) -> DiscoveryRefresh {
    if !foundation.commit_token_matches(&token) {
        return DiscoveryRefresh::Unavailable;
    }
    let Some(committed_epoch) = token.discovery_epoch.checked_add(1) else {
        return DiscoveryRefresh::Unavailable;
    };
    let Ok(loaded) = discovery::load_discovery_state(app) else {
        return DiscoveryRefresh::Unavailable;
    };
    let Some(stored) = loaded.subscription else {
        return DiscoveryRefresh::Unavailable;
    };
    if stored.source_kind != "url" {
        return DiscoveryRefresh::Unavailable;
    }
    let Some(ref url) = stored.subscription_url else {
        return DiscoveryRefresh::Unavailable;
    };
    let url = url.trim().to_string();
    let prev_manifest = loaded
        .manifest
        .filter(|existing| discovery::normalized_url_eq(&existing.source_url, &url));
    let prev_watermark = loaded
        .watermarks
        .sources
        .get(&discovery::canonical_url_hash(&url));
    match subscription::fetch_subscription_with_discovery_checked(
        &url,
        prev_manifest.as_ref(),
        prev_watermark,
        loaded.watermarks.highest_clock_unix,
    )
    .await
    {
        Ok(resolved) => {
            if let Err(err) = commit_resolved_discovery(
                app,
                foundation,
                token,
                DiscoveryCommitMode::Refresh {
                    expected_url: &url,
                    port: stored.port,
                    selected_profile_tag: stored.selected_profile_tag.as_deref(),
                },
                resolved,
            )
            .await
            {
                log::warn!("[fracture] discovery commit skipped: {err}");
                return DiscoveryRefresh::Unavailable;
            }
            DiscoveryRefresh::Committed(DiscoveryCommitToken {
                sub_gen: token.sub_gen,
                discovery_epoch: committed_epoch,
            })
        }
        Err(discovery::DiscoveryError::Revoked(_)) => {
            if commit_revoked_discovery(app, foundation, token, &url).await {
                DiscoveryRefresh::Revoked
            } else {
                DiscoveryRefresh::Unavailable
            }
        }
        Err(_) => DiscoveryRefresh::Unavailable,
    }
}

/// One collapse. Returns `false` when the watchdog must stop (budget used up or session gone).
async fn handle_collapse(app: &AppHandle, generation: u64) -> bool {
    let foundation = app.state::<MobileFoundationState>();
    let state = &foundation.connect;
    let now = now_unix();
    let decision = state.lock().budget.decide(now);
    match decision {
        ReprobeDecision::CoolingDown => return true,
        ReprobeDecision::Exhausted => {
            state.mark_reprobe_exhausted(generation);
            log::warn!("[fracture] connect re-probe budget used up; keeping session");
            return false;
        }
        ReprobeDecision::Allowed => {}
    }
    state.lock().budget.record(now);
    log::info!("[fracture] connect collapse detected: controlled reconnect with forced carousel");
    match controlled_reconnect(app, &foundation, generation).await {
        Ok(()) => true,
        Err(error) => {
            log::warn!("[fracture] controlled reconnect failed: {error}");
            state.is_current(generation) && vpn_session_active_now(app).await
        }
    }
}

/// Status read over JNI: off the async worker.
async fn vpn_session_active_now(app: &AppHandle) -> bool {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        vpn_plugin::get_vpn_status(&app).is_ok_and(|s| vpn_session_active(s.state))
    })
    .await
    .unwrap_or(false)
}

/// Where the Kotlin-side controlled-reconnect marker is driven from (the plugin in
/// production, a recorder in tests).
pub(super) trait ReconnectMarker {
    fn set(&self, on: bool) -> impl Future<Output = ()> + Send;
}

struct PluginMarker<'a>(&'a AppHandle);

impl ReconnectMarker for PluginMarker<'_> {
    async fn set(&self, on: bool) {
        let app = self.0.clone();
        let result =
            tauri::async_runtime::spawn_blocking(move || vpn_plugin::set_reconnecting(&app, on))
                .await;
        match result {
            Ok(Ok(())) => {}
            Ok(Err(error)) => log::warn!("[fracture] reconnect marker ({on}) failed: {error}"),
            Err(error) => log::warn!("[fracture] reconnect marker ({on}) task failed: {error}"),
        }
    }
}

/// Runs `flow` as a controlled reconnect: the marker is raised before the flow stops the
/// session and lowered on every exit (success, error, cancel), so Kotlin's pushed status
/// never shows Disconnected in between (amend1 R4). Flows are serialized by the connect
/// gate, so this never interleaves with a newer flow's marker.
async fn marked_reconnect<M: ReconnectMarker>(
    marker: &M,
    state: &ConnectState,
    generation: u64,
    flow: impl Future<Output = Result<(), String>>,
) -> Result<(), String> {
    let _decorating = state.reconnecting(generation);
    marker.set(true).await;
    let result = flow.await;
    marker.set(false).await;
    result
}

/// Stop → forced full carousel → start. Aborts quietly if the user acted meanwhile.
async fn controlled_reconnect(
    app: &AppHandle,
    foundation: &MobileFoundationState,
    generation: u64,
) -> Result<(), String> {
    let state = &foundation.connect;
    let _gate = state.gate.lock().await;
    if !state.is_current(generation) {
        return Ok(());
    }
    marked_reconnect(
        &PluginMarker(app),
        state,
        generation,
        reconnect_flow(app, state, generation),
    )
    .await
}

async fn reconnect_flow(
    app: &AppHandle,
    state: &ConnectState,
    generation: u64,
) -> Result<(), String> {
    let stored = discovery::load_subscription(app)?
        .ok_or_else(|| "No stored subscription to reconnect".to_string())?;
    let routing = persistence::load_routing(app)?;

    stop_session(app).await?;
    wait_session_down(app).await?;
    if !state.is_current(generation) {
        return Ok(());
    }

    let mut resolution = resolve(app, state, generation, &stored, &routing, true).await;
    if resolution.is_session_active() && state.is_current(generation) {
        // Kotlin still counts the old session as live: one more wait, one more try.
        log::info!("[fracture] probe refused (session active); waiting once more");
        wait_session_down(app).await?;
        resolution = resolve(app, state, generation, &stored, &routing, true).await;
    }
    if !state.is_current(generation) {
        return Ok(());
    }
    start_session(
        app,
        state,
        generation,
        &stored,
        &routing,
        &resolution,
        super::SessionStartOrigin::ControlledReconnect,
    )
    .await?;
    if !state.is_current(generation) {
        stop_session_and_clear(app).await?;
    }
    Ok(())
}

pub(super) async fn wait_session_down(app: &AppHandle) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + STOP_WAIT;
    loop {
        let probe_app = app.clone();
        let status =
            tauri::async_runtime::spawn_blocking(move || vpn_plugin::get_vpn_status(&probe_app))
                .await
                .map_err(|error| error.to_string())??;
        if !vpn_session_active(status.state) && status.state != AndroidVpnState::Disconnecting {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err("VPN session did not stop in time for a re-probe".to_string());
        }
        tokio::time::sleep(STOP_POLL).await;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    /// Records every marker write, in order.
    #[derive(Default)]
    struct Recorder(Mutex<Vec<bool>>);

    impl Recorder {
        fn log(&self) -> Vec<bool> {
            self.0.lock().unwrap().clone()
        }
    }

    impl ReconnectMarker for Recorder {
        async fn set(&self, on: bool) {
            self.0.lock().unwrap().push(on);
        }
    }

    #[tokio::test]
    async fn marker_is_raised_before_the_flow_and_lowered_after_success() {
        let (state, marker) = (ConnectState::default(), Recorder::default());
        let generation = state.begin_session(None);

        let result = marked_reconnect(&marker, &state, generation, async {
            // The flow (stop_session first) only runs with the marker already up.
            assert_eq!(marker.log(), [true]);
            Ok(())
        })
        .await;

        assert_eq!(result, Ok(()));
        assert_eq!(marker.log(), [true, false]);
    }

    #[tokio::test]
    async fn marker_is_lowered_when_the_flow_fails() {
        let (state, marker) = (ConnectState::default(), Recorder::default());
        let generation = state.begin_session(None);

        let result = marked_reconnect(&marker, &state, generation, async {
            Err("start failed".to_string())
        })
        .await;

        assert_eq!(result, Err("start failed".to_string()));
        assert_eq!(marker.log(), [true, false]);
        assert!(!state.lock().reconnecting);
    }

    #[tokio::test]
    async fn marker_is_lowered_when_the_user_cancels_mid_flow() {
        let (state, marker) = (ConnectState::default(), Recorder::default());
        let generation = state.begin_session(None);

        let result = marked_reconnect(&marker, &state, generation, async {
            state.end_session();
            Ok(())
        })
        .await;

        assert_eq!(result, Ok(()));
        assert_eq!(marker.log(), [true, false]);
        assert!(!state.is_current(generation));
    }

    #[test]
    fn relay_loss_classification_maps_terminal_vs_recoverable_reasons() {
        assert_eq!(
            classify_relay_loss(RelayLossReason::PermissionRevoked),
            RelayLossAction::StopRevoked
        );
        assert_eq!(
            classify_relay_loss(RelayLossReason::Withdrawn),
            RelayLossAction::StopWithdrawn
        );
        assert_eq!(
            classify_relay_loss(RelayLossReason::LeaseExpired),
            RelayLossAction::RefreshAndReconnect
        );
        assert_eq!(
            classify_relay_loss(RelayLossReason::NetworkChanged),
            RelayLossAction::ControlledReconnect
        );
        assert_eq!(
            classify_relay_loss(RelayLossReason::TransportLost),
            RelayLossAction::ControlledReconnect
        );
    }
}
