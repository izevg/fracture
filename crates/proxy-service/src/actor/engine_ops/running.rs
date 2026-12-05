//! Physical-route, restart, disable and exit paths for [`crate::actor::ServiceActor`].

use std::time::Instant;

use proxy_core::{ConnectionMode, IpcErrorKind, IpcResponse, ProxyError};

use crate::error::engine_error;
use crate::ops::status::{cached_proxy_status, snapshot_from_memory};
use crate::strategy::{self, XrayRuntime};
use crate::subscription::apply::{regenerate_xray_config, xray_config_lacks_telemetry};
use crate::subscription::fetch::cancelled_error;

use crate::actor::ServiceActor;

impl ServiceActor {
    /// Tunnel only: re-bind xray and re-apply routes when the physical default
    /// route moved to another interface. Traffic leaves via the physical interface
    /// between the restore and the next Ready (documented limitation).
    ///
    /// Order: detect (read-only) -> restore routes -> commit the new interface ->
    /// regenerate config -> restart. A failed restore leaves the interface
    /// uncommitted so the next poll detects the move again. Once the routes are
    /// restored (`proxy_enabled == false`, the poll disarms itself) every later
    /// failure goes through the supervisor retry path, never a silent dead end.
    pub(in crate::actor) async fn poll_physical_route(&mut self) {
        let strategy = self.state.strategy();
        let env = self.state.strategy_env();
        let Ok(Some(change)) =
            strategy::run_blocking(strategy, env, |s, _| s.physical_change()).await
        else {
            return;
        };
        if let Err(error) = self.restore_os().await {
            tracing::warn!(error = %error, "route restore before re-bind failed");
            self.state.last_error = Some(error);
            self.publish();
            return;
        }
        self.state.strategy().commit_physical(&change.interface);
        // The rebind changes the interface, not the carousel's choice.
        let overlay = self.state.xray_runtime.connect_overlay.take();
        self.state.xray_runtime = XrayRuntime {
            connect_overlay: overlay,
            ..change.runtime
        };
        if let Err(error) = self.regenerate_config_cancellable().await {
            // Display is the user message only; the validator stderr lives in the debug context.
            tracing::warn!(
                code = %error.code,
                detail = error.debug_context.as_deref().unwrap_or(""),
                "config regeneration after physical route change failed"
            );
            self.fail_rebind(error).await;
            self.publish();
            return;
        }
        if let Err(error) = self.restart_via_supervisor().await {
            // Already routed through `handle_child_failure` (retry or give-up).
            tracing::warn!(error = %error, "re-bind after physical route change failed");
        }
        self.publish();
    }

    pub(in crate::actor) async fn regenerate_config_cancellable(
        &mut self,
    ) -> Result<(), ProxyError> {
        crate::actor::cancellable(
            self.cancel_rx.clone(),
            regenerate_xray_config(&mut self.state),
            || Err(cancelled_error()),
        )
        .await
        .map(|_| ())
    }

    /// The routes are already restored but the engine cannot be re-bound: stop the
    /// stale child and let the supervisor schedule a retry (or give up).
    async fn fail_rebind(&mut self, error: ProxyError) {
        // Fail closed with a typed, visible cause: routes are already restored, so
        // the user sees the failure instead of a silent dead engine.
        let error = ProxyError::with_debug(
            IpcErrorKind::Engine,
            "tunnel.rebind_failed",
            "Tunnel re-bind after a network change failed",
            format!(
                "{}: {}",
                error.code,
                error
                    .debug_context
                    .as_deref()
                    .unwrap_or(&error.user_message)
            ),
        );
        self.state.last_error = Some(error.clone());
        self.supervisor
            .kill_child(&mut self.state.xray_engine)
            .await;
        self.sync_exit_watch();
        self.listening = false;
        self.handle_child_failure(None, Some(error)).await;
    }

    pub(in crate::actor) fn physical_poll_armed(&self) -> bool {
        self.state.proxy_enabled
            && self.supervisor.desired_connected
            && self.state.strategies().active_mode() == ConnectionMode::Tunnel
    }

    /// The OS proxy is applied and the engine is believed up: probe it.
    pub(in crate::actor) fn health_poll_armed(&self) -> bool {
        self.state.proxy_enabled && self.listening && self.supervisor.desired_connected
    }

    /// Safety net for an inbound that died (or never was ours) while the OS proxy
    /// points at it. After `health_miss_limit` consecutive failed probes the OS state
    /// is restored FIRST, then the engine goes through the normal failure policy
    /// (backoff restart re-applies the proxy on the next Ready).
    pub(in crate::actor) async fn poll_inbound_health(&mut self) {
        let port = self.state.config.local_port;
        let alive =
            self.state.xray_engine.is_running() && self.state.xray_engine.is_listening(port).await;
        if alive {
            self.health_misses = 0;
            if self.relay.is_none() {
                self.poll_connect_quality().await;
            }
            return;
        }
        self.health_misses = self.health_misses.saturating_add(1);
        if self.health_misses < self.supervisor.config.health_miss_limit {
            return;
        }
        self.health_misses = 0;
        tracing::warn!(port, "mixed inbound is not answering; restoring OS proxy");
        if let Err(error) = self.restore_os().await {
            tracing::warn!(error = %error, "health restore failed");
            self.state.last_error = Some(error);
        }
        self.supervisor
            .kill_child(&mut self.state.xray_engine)
            .await;
        self.sync_exit_watch();
        self.listening = false;
        let cause = ProxyError::new(
            IpcErrorKind::Engine,
            "engine.inbound_lost",
            "Xray inbound stopped answering while connected",
        );
        self.handle_child_failure(None, Some(cause)).await;
        self.publish();
    }

    /// Before spawning a child: an orphan from a dead service would hold the port,
    /// and an oversized error log must not grow further.
    pub(in crate::actor) async fn prepare_engine_start(&self) {
        crate::runtime::hygiene::orphans::reap_orphans(
            self.state.xray_engine.xray_bin().to_path_buf(),
        )
        .await;
        crate::runtime::hygiene::log_cap::cap_xray_error_log(
            self.state.xray_error_log_path.clone(),
        )
        .await;
    }

    /// The connection is over for good: forget per-session state.
    pub(in crate::actor) fn end_session(&mut self) {
        self.state.strategy().end_session();
        self.state.xray_runtime = XrayRuntime::default();
        self.state.connect_status = None;
        crate::telemetry::sampler::reset_session();
        crate::telemetry::paths::set_active_path(None);
    }

    pub(in crate::actor) fn fail_enable(&mut self, error: ProxyError) {
        self.enable_started_at = None;
        if let Some(reply) = self.enable_reply.take() {
            let _ = reply.send(vec![IpcResponse::err(error)]);
        }
    }

    pub(in crate::actor) async fn disable(&mut self) -> Vec<IpcResponse> {
        self.supervisor.desired_connected = false;
        self.restart_at = None;
        self.fail_enable(ProxyError::new(
            IpcErrorKind::Internal,
            "engine.cancelled",
            "Enable cancelled by DisableProxy",
        ));

        // Disconnect always stops the child; a restore failure is reported, never a reason to keep xray running.
        let restored = self.restore_os().await;
        let _ = self
            .supervisor
            .stop_child(&mut self.state.xray_engine)
            .await;
        self.state.xray_engine.reap_if_exited();
        self.sync_exit_watch();
        self.release_relay().await;
        self.listening = false;
        // Nothing runs any more, so no method is described (also when the restore failed).
        self.state.connect_status = None;
        crate::telemetry::sampler::reset_session();
        crate::telemetry::paths::set_active_path(None);
        if restored.is_ok() {
            self.end_session();
        } else {
            self.state.xray_runtime = XrayRuntime::default();
        }
        let responses = match restored {
            Ok(()) => vec![IpcResponse::ok()],
            Err(proxy_error) => {
                self.state.last_error = Some(proxy_error.clone());
                vec![IpcResponse::err(proxy_error)]
            }
        };
        self.publish();
        responses
    }

    pub(in crate::actor) async fn restart_engine(&mut self) -> Vec<IpcResponse> {
        let should_regenerate = self.state.config.subscription_source.is_some()
            && xray_config_lacks_telemetry(&self.state.xray_config_path);
        if should_regenerate {
            let cancel = self.cancel_rx.clone();
            let regenerated =
                crate::actor::cancellable(cancel, regenerate_xray_config(&mut self.state), || {
                    Err(cancelled_error())
                })
                .await;
            if let Err(error) = regenerated {
                return vec![IpcResponse::err(error)];
            }
        }

        if !self.state.xray_config_path.exists() {
            let error = ProxyError::new(
                IpcErrorKind::NotFound,
                "config.not_found",
                "Xray configuration file not found",
            );
            self.state.last_error = Some(error.clone());
            self.publish();
            return vec![IpcResponse::err(error)];
        }

        if !self.supervisor.desired_connected {
            self.supervisor.state = crate::runtime::supervisor::EngineState::Stopped;
            self.enable_started_at = None;
            self.restart_at = None;
            self.publish();
            return vec![IpcResponse::ok()];
        }

        match self.restart_via_supervisor().await {
            Ok(()) => vec![IpcResponse::ok()],
            Err(error) => vec![IpcResponse::err(error)],
        }
    }

    /// The only place that restarts a running child. Spawn failure feeds the
    /// supervisor's restart/give-up policy instead of leaving a stale state.
    pub(in crate::actor) async fn restart_via_supervisor(&mut self) -> Result<(), ProxyError> {
        self.restart_at = None;
        if !self.supervisor.desired_connected {
            self.stop_undesired_child().await;
            return Ok(());
        }
        if self.state.proxy_enabled
            && self.state.strategy().requires_desktop_session()
            && self.relay.is_none()
        {
            self.restore_os().await?;
        }
        if self.relay.is_some() {
            self.restore_os().await?;
            self.supervisor
                .stop_child(&mut self.state.xray_engine)
                .await
                .map_err(engine_error)?;
            self.release_relay().await;
            self.carousel.egress_proven = false;
        }
        match self
            .supervisor
            .restart_child(&mut self.state.xray_engine)
            .await
        {
            Ok(()) => {
                // Keep Xray log file offset intact: xray-error.log is append-only and
                // auto-resets only when cap_xray_error_log() rotates it.
                tracing::info!("xray engine restarted");
                crate::telemetry::sampler::reset_session();
                crate::telemetry::paths::set_active_path(None);
                self.sync_exit_watch();
                self.listening = false;
                self.enable_started_at = Some(Instant::now());
                self.state.last_error = None;
                self.publish();
                Ok(())
            }
            Err(error) => {
                let proxy_error = engine_error(error);
                self.sync_exit_watch();
                self.listening = false;
                self.handle_child_failure(None, Some(proxy_error.clone()))
                    .await;
                self.publish();
                Err(proxy_error)
            }
        }
    }

    /// A child must not run (or sit in `Starting`) while nobody wants it.
    async fn stop_undesired_child(&mut self) {
        let _ = self
            .supervisor
            .stop_child(&mut self.state.xray_engine)
            .await;
        self.state.xray_engine.reap_if_exited();
        self.sync_exit_watch();
        self.release_relay().await;
        self.listening = false;
        self.enable_started_at = None;
        self.restart_at = None;
        self.publish();
    }

    /// Performs the restart requested by a config/subscription mutation and
    /// reports a failed restart as the command's final response (also returned).
    pub(in crate::actor) async fn apply_pending_restart(
        &mut self,
        responses: &mut Vec<IpcResponse>,
    ) -> Option<ProxyError> {
        if !std::mem::take(&mut self.state.engine_restart_requested) {
            return None;
        }
        if let Err(error) = self.restart_via_supervisor().await {
            let failure = IpcResponse::err(error.clone());
            match responses.last_mut() {
                Some(last @ (IpcResponse::Ok | IpcResponse::Subscription { .. })) => {
                    *last = failure
                }
                _ => responses.push(failure),
            }
            return Some(error);
        }
        None
    }

    /// Restart timer fired: respawn the child, or fail through the supervisor.
    pub(in crate::actor) async fn run_scheduled_restart(&mut self) {
        if !self.supervisor.desired_connected || self.supervisor.gave_up {
            return;
        }
        // The bind interface may have moved since the config was written.
        if self.state.xray_runtime.is_tunnel() {
            if let Err(error) = self.regenerate_config_cancellable().await {
                tracing::warn!(error = %error, "config regeneration before scheduled restart failed");
                self.handle_child_failure(None, Some(error)).await;
                self.publish();
                return;
            }
        }
        self.prepare_engine_start().await;
        match self
            .supervisor
            .start_child(&mut self.state.xray_engine)
            .await
        {
            Ok(()) => {
                self.sync_exit_watch();
                self.enable_started_at = Some(Instant::now());
            }
            Err(error) => {
                let proxy_error = engine_error(error);
                self.sync_exit_watch();
                self.handle_child_failure(None, Some(proxy_error)).await;
            }
        }
        self.publish();
    }

    /// Shared failure policy for exit, listen timeout and spawn failure.
    /// `cause` becomes `last_error` on give-up (default `engine.exited`).
    pub(super) async fn handle_child_failure(
        &mut self,
        code: Option<i32>,
        cause: Option<ProxyError>,
    ) {
        if self.relay.is_some() {
            self.release_relay().await;
            self.carousel.egress_proven = false;
        }
        if let Some(delay) = self.supervisor.plan_restart(code) {
            tracing::warn!(?code, ?delay, "xray failed; scheduling restart");
            self.restart_at = Some(Instant::now() + delay);
            // The listen budget restarts with the next child, not during backoff.
            self.enable_started_at = None;
            if let Some(cause) = cause {
                self.state.last_error = Some(cause);
            }
            // Do not leave the OS proxy pointing at a dead port during backoff;
            // the next Ready re-enables it.
            if self.state.proxy_enabled {
                if let Err(error) = self.restore_os().await {
                    tracing::warn!(error = %error, "backoff adapter restore failed");
                }
            }
        } else if self.supervisor.gave_up {
            self.restart_at = None;
            let error = cause.unwrap_or_else(|| {
                ProxyError::new(
                    IpcErrorKind::Internal,
                    "engine.exited",
                    "Xray exited repeatedly and will not be restarted",
                )
            });
            self.state.last_error = Some(error.clone());
            self.fail_enable(error);
            if let Err(restore_error) = self.restore_os().await {
                tracing::warn!(error = %restore_error, "give-up adapter restore failed");
                // Still pointing at a dead port: say so rather than claim restored.
                self.state.last_error = Some(restore_error);
            }
        }
    }

    pub(in crate::actor) async fn on_child_exit(&mut self, code: Option<i32>) {
        let was_stopped = matches!(
            self.supervisor.state,
            crate::runtime::supervisor::EngineState::Stopped
        );
        self.listening = false;
        self.state.xray_engine.reap_if_exited();
        self.sync_exit_watch();

        if was_stopped {
            self.publish();
            return;
        }

        self.handle_child_failure(code, None).await;
        self.publish();
    }

    /// The one restore operation; clears `proxy_enabled` only when it succeeded.
    pub(in crate::actor) async fn restore_os(&mut self) -> Result<(), ProxyError> {
        let strategy = self.state.strategy();
        let env = self.state.strategy_env();
        match strategy::run_blocking(strategy, env, |s, e| s.disconnect(e, None)).await {
            Ok(Ok(())) => {
                self.state.proxy_enabled = false;
                // The OS side is gone: the next Ready must apply it again.
                self.engine_swap = false;
                self.cached_proxy = cached_proxy_status(&self.state);
                Ok(())
            }
            Ok(Err(error)) | Err(error) => Err(error),
        }
    }

    pub(in crate::actor) fn publish(&mut self) {
        let mut snapshot = snapshot_from_memory(
            &self.state,
            &self.supervisor,
            self.listening,
            self.active_outbound.clone(),
            self.cached_proxy.clone(),
        );
        snapshot.tunnel = self.state.strategy().status();
        let _ = self.status_tx.send(snapshot);
    }
}
