//! Enable / mode-switch paths for [`crate::actor::ServiceActor`].

use std::sync::atomic::Ordering;
use std::time::Instant;

use proxy_core::{ConnectionMode, IpcErrorKind, IpcResponse, ProxyError};

use crate::config::store;
use crate::error::{engine_error, store_error};
use crate::ops::status::cached_proxy_status;
use crate::strategy::{self, ConnectError, ConnectProgress, ReconcileError, Reconciled};
use crate::subscription::apply::{
    regenerate_xray_config, regenerate_xray_config_with_rules, stale_disk_config_reasons,
    xray_config_has_tun_inbound,
};
use crate::subscription::cache;
use crate::subscription::fetch::cancelled_error;
use crate::telemetry::metrics::refresh_active_outbound;

use crate::actor::{ServiceActor, LISTEN_BUDGET};

/// Why Enable keeps the xray config that is already on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::actor) enum DiskReuse {
    NoSubscription,
    NoCachedLinks,
}

impl DiskReuse {
    fn describe(self) -> &'static str {
        match self {
            Self::NoSubscription => "no subscription is installed",
            Self::NoCachedLinks => "no cached subscription links",
        }
    }
}

/// `None` = regenerate from `links`; `Some` = reuse the file, for this reason.
pub(in crate::actor) fn disk_reuse_reason(has_source: bool, links: &[String]) -> Option<DiskReuse> {
    if !has_source {
        Some(DiskReuse::NoSubscription)
    } else if links.is_empty() {
        Some(DiskReuse::NoCachedLinks)
    } else {
        None
    }
}

impl ServiceActor {
    /// Restores whatever a previous process left behind, for BOTH strategies: the
    /// configured mode may have changed while the service was down.
    pub(in crate::actor) async fn reconcile_startup(&mut self) {
        // No child of ours exists yet, so any re-parented engine is a leftover.
        crate::runtime::hygiene::orphans::reap_orphans(
            self.state.xray_engine.xray_bin().to_path_buf(),
        )
        .await;
        crate::connect::store_io::remove_stale_probe_config(&self.state.state_dir).await;
        let env = self.state.strategy_env();
        for strategy in self.state.strategies().both() {
            let mode = strategy.mode();
            let outcome =
                strategy::run_blocking(strategy, env.clone(), |s, e| s.reconcile_on_startup(e))
                    .await;
            match outcome {
                Ok(Ok(Reconciled::Restored)) => {
                    tracing::info!(?mode, "startup reconcile restored OS state from snapshot");
                }
                Ok(Ok(Reconciled::Clean)) => {}
                Ok(Err(ReconcileError { error, quarantined })) => {
                    tracing::warn!(?mode, error = %error, "startup reconcile failed");
                    self.state.last_error = Some(error);
                    if quarantined && mode == ConnectionMode::Proxy {
                        // The adapter still holds the quarantined snapshot in memory.
                        self.state.refresh_proxy_adapter();
                    }
                }
                Err(error) => self.state.last_error = Some(error),
            }
        }
        self.state.proxy_enabled = false;
        self.cached_proxy = cached_proxy_status(&self.state);
        self.regenerate_stale_config_at_startup().await;
    }

    /// An on-disk config from an older builder is rewritten once from the cached
    /// links (no fetch, no engine start). Without cached links it is left for
    /// Enable, which refuses to run it.
    async fn regenerate_stale_config_at_startup(&mut self) {
        if stale_disk_config_reasons(&self.state.xray_config_path)
            .await
            .is_empty()
        {
            return;
        }
        let Some(links) = cache::cached_links(&mut self.state)
            .await
            .filter(|links| !links.is_empty())
        else {
            return;
        };
        let state = &self.state;
        let result = regenerate_xray_config_with_rules(
            state,
            &links,
            state.config.local_port,
            &state.config.whitelist,
            &state.config.bypass,
            &state.config.transport_tuning,
            state.config.selected_profile_tag.as_deref(),
        )
        .await;
        match result {
            Ok(_) => tracing::info!("stale xray config regenerated at startup"),
            Err(error) => {
                tracing::warn!(error = %error, "stale xray config regeneration at startup failed");
            }
        }
    }

    pub(in crate::actor) async fn perform_shutdown(&mut self) {
        // Before anything else: no new OS enable may start, even from a blocking
        // task that outlives this actor.
        for strategy in self.state.strategies().both() {
            strategy.begin_shutdown();
        }
        self.supervisor.desired_connected = false;
        self.restart_at = None;
        self.fail_enable(ProxyError::new(
            IpcErrorKind::Internal,
            "engine.cancelled",
            "Enable cancelled by shutdown",
        ));
        if self.state.proxy_enabled && self.state.strategy().requires_desktop_session() {
            if let Err(error) = self.restore_os().await {
                tracing::warn!(%error, "desktop proxy restore before engine shutdown failed");
            }
        }
        let _ = self
            .supervisor
            .stop_child(&mut self.state.xray_engine)
            .await;
        self.state.xray_engine.reap_if_exited();
        self.sync_exit_watch();
        self.release_relay().await;
        self.listening = false;
        let env = self.state.strategy_env();
        let strategies = self.state.strategies().clone();
        let started = std::time::Instant::now();
        let restored = tokio::task::spawn_blocking(move || {
            strategy::restore_all_blocking(&strategies, &env, None)
        })
        .await;
        match restored {
            Ok(Ok(())) => {
                tracing::info!(
                    elapsed_ms = started.elapsed().as_millis() as u64,
                    "shutdown restore complete"
                );
                self.state.proxy_enabled = false;
                self.cached_proxy = cached_proxy_status(&self.state);
                self.end_session();
            }
            Ok(Err(error)) => tracing::warn!(error = %error, "shutdown restore failed"),
            Err(_) => tracing::warn!("shutdown restore worker failed"),
        }
        self.publish();
        self.shutdown_done.store(true, Ordering::SeqCst);
    }

    /// `generation` = the Disconnect generation this enable is bound to.
    pub(in crate::actor) async fn begin_enable(
        &mut self,
        generation: u64,
    ) -> Option<Vec<IpcResponse>> {
        self.begin_abortable(generation);
        self.carousel.egress_proven = false;
        // A Disconnect that overtook this queued Enable: nothing starts (R6).
        if self.connect_aborted() {
            self.publish();
            return Some(vec![IpcResponse::err(cancelled_error())]);
        }
        self.supervisor.desired_connected = true;
        self.supervisor.gave_up = false;
        self.restart_at = None;

        if !self.state.xray_engine.is_running() {
            if let Err(error) = self.prepare_runtime().await {
                self.supervisor.desired_connected = false;
                // A Disconnect that aborted the connect is not an error to show.
                if !self.connect_aborted() {
                    self.state.last_error = Some(error.clone());
                }
                self.publish();
                return Some(vec![IpcResponse::err(error)]);
            }
            let force_relay = self.preferred_binding_id.is_some()
                && self.state.strategy().mode() == ConnectionMode::Proxy;
            if force_relay {
                match self.try_relay().await {
                    Ok(true) => {
                        self.carousel.warning = None;
                        self.carousel.egress_proven = true;
                    }
                    Ok(false) => {
                        let error = ProxyError::new(
                            IpcErrorKind::NotFound,
                            "relay.binding_unavailable",
                            "Selected relay path is not available for the active profile",
                        );
                        self.supervisor.desired_connected = false;
                        self.state.last_error = Some(error.clone());
                        self.publish();
                        return Some(vec![IpcResponse::err(error)]);
                    }
                    Err(error) => {
                        self.supervisor.desired_connected = false;
                        if !self.connect_aborted() {
                            self.state.last_error = Some(error.clone());
                        }
                        self.publish();
                        return Some(vec![IpcResponse::err(error)]);
                    }
                }
            } else {
                self.prepare_engine_start().await;
                // Disconnect wins: no session starts after it (amend1 R6).
                if self.connect_aborted() {
                    self.supervisor.desired_connected = false;
                    self.publish();
                    return Some(vec![IpcResponse::err(cancelled_error())]);
                }
                if let Err(error) = self
                    .supervisor
                    .start_child(&mut self.state.xray_engine)
                    .await
                {
                    let proxy_error = engine_error(error);
                    self.state.last_error = Some(proxy_error.clone());
                    self.publish();
                    return Some(vec![IpcResponse::err(proxy_error)]);
                }
                self.sync_exit_watch();
            }
        }
        self.supervisor.state = crate::runtime::supervisor::EngineState::Starting;

        self.enable_started_at = Some(Instant::now());
        self.publish();
        None
    }

    pub(in crate::actor) async fn poll_listen(&mut self) {
        if !self.supervisor.desired_connected
            || self.supervisor.gave_up
            || self.restart_at.is_some()
        {
            return;
        }
        let port = self.state.config.local_port;
        // A listener only counts when OUR child is alive: a stale foreign listener on
        // the port must not trigger the OS proxy apply.
        if self.state.xray_engine.is_running() && self.state.xray_engine.is_listening(port).await {
            self.finish_enable_success().await;
            return;
        }
        if self
            .enable_started_at
            .is_some_and(|started| started.elapsed() >= LISTEN_BUDGET)
        {
            // A child that never listens is a failed child: kill it and let the
            // supervisor decide. The parked Enable fails only on give-up; during
            // backoff it stays parked and completes on the next Ready.
            let error = ProxyError::new(
                IpcErrorKind::Internal,
                "engine.not_listening",
                "Xray engine is not listening on the configured port",
            );
            self.supervisor
                .kill_child(&mut self.state.xray_engine)
                .await;
            self.sync_exit_watch();
            self.listening = false;
            self.handle_child_failure(None, Some(error)).await;
            self.publish();
        }
    }

    pub(in crate::actor) async fn finish_enable_success(&mut self) {
        if !self.supervisor.desired_connected {
            self.fail_enable(ProxyError::new(
                IpcErrorKind::Internal,
                "engine.cancelled",
                "Enable cancelled by DisableProxy",
            ));
            return;
        }

        let strategy = self.state.strategy();
        let tunnel = strategy.mode() == ConnectionMode::Tunnel;
        let desktop = strategy.requires_desktop_session();
        // Proxy mode only (tunnel-mode gate is a residual); an engine-only swap keeps a
        // session whose egress was already proven.
        if !tunnel && !self.engine_swap && !self.carousel.egress_proven && !self.egress_gate().await
        {
            return;
        }
        let env = self.state.strategy_env();
        // After an engine-only restart the proxy-mode OS state is still applied.
        let connected = if std::mem::take(&mut self.engine_swap) && !tunnel {
            Ok(ConnectProgress::Ready)
        } else {
            strategy::run_blocking(strategy, env, |s, e| s.connect(e))
                .await
                .unwrap_or_else(|error| Err(ConnectError::Failed(error)))
        };
        match connected {
            Ok(ConnectProgress::WaitingForInterface) => {
                let expired = self.enable_started_at.is_some_and(|started| {
                    started.elapsed() >= self.supervisor.config.tun_up_budget
                });
                if expired {
                    self.abort_connect(ProxyError::new(
                        IpcErrorKind::Engine,
                        "tunnel.interface_timeout",
                        "The tunnel interface did not come up in time",
                    ))
                    .await;
                }
            }
            Ok(ConnectProgress::Ready) => {
                if desktop && self.connect_aborted() {
                    self.abort_connect(cancelled_error()).await;
                    return;
                }
                if !self.supervisor.desired_connected {
                    if let Err(error) = self.restore_os().await {
                        tracing::warn!(error = %error, "restore after cancelled enable failed");
                    }
                    self.fail_enable(ProxyError::new(
                        IpcErrorKind::Internal,
                        "engine.cancelled",
                        "Enable cancelled by DisableProxy",
                    ));
                    self.publish();
                    return;
                }
                self.state.proxy_enabled = true;
                // A carousel that could not vouch for a method stays visible, typed.
                self.state.last_error = self.carousel.warning.take();
                self.begin_quality_watch();
                self.listening = true;
                self.supervisor.mark_ready();
                self.cached_proxy = cached_proxy_status(&self.state);
                self.active_outbound = self
                    .relay
                    .as_ref()
                    .map(|session| session.tag.clone())
                    .or_else(|| {
                        refresh_active_outbound(
                            &self.state.xray_config_path,
                            self.state.config.selected_profile_tag.as_deref(),
                        )
                    });
                crate::telemetry::sampler::begin_session(
                    uuid::Uuid::new_v4().to_string(),
                    chrono::Utc::now().timestamp_millis(),
                );
                let active_path = match self.relay.as_ref() {
                    Some(session) => (
                        session.binding_id.clone(),
                        proxy_core::telemetry::paths::TransportPathKind::from(session.provider),
                    ),
                    None => (
                        crate::telemetry::paths::DIRECT_PATH_ID.to_string(),
                        proxy_core::telemetry::paths::TransportPathKind::Direct,
                    ),
                };
                crate::telemetry::paths::set_active_path(Some(active_path));
                self.enable_started_at = None;
                // Publish before replying: the caller reads status right after the reply.
                self.publish();
                if let Some(reply) = self.enable_reply.take() {
                    let _ = reply.send(vec![IpcResponse::ok()]);
                }
            }
            Err(ConnectError::Cancelled) => {
                let error = ProxyError::new(
                    IpcErrorKind::Internal,
                    "engine.cancelled",
                    "Enable cancelled by shutdown",
                );
                if desktop || self.relay.is_some() {
                    self.abort_connect(error).await;
                    return;
                }
                self.fail_enable(error);
                self.publish();
            }
            Err(ConnectError::Failed(error)) if tunnel || desktop || self.relay.is_some() => {
                self.abort_connect(error).await;
            }
            Err(ConnectError::Failed(error)) => {
                self.state.last_error = Some(error.clone());
                self.fail_enable(error);
                self.publish();
            }
        }
    }

    /// D5: one probe through the session inbound before the OS proxy is applied.
    /// Returns false when the Enable ended here (unreachable egress or cancelled).
    async fn egress_gate(&mut self) -> bool {
        let port = self.state.config.local_port;
        let gate = self.state.egress_gate();
        let Some(outcome) = self.until_aborted(gate.check(port)).await else {
            self.supervisor.desired_connected = false;
            self.fail_enable(cancelled_error());
            self.publish();
            return false;
        };
        if outcome.passed {
            self.carousel.egress_proven = true;
            return true;
        }
        match self.try_relay().await {
            Ok(true) => {
                self.carousel.warning = None;
                self.carousel.egress_proven = true;
                return true;
            }
            Ok(false) => {}
            Err(error) => {
                self.abort_connect(error).await;
                return false;
            }
        }
        let detail = outcome.summary.join("; ");
        tracing::warn!(summary = %detail, "egress gate failed: the session inbound does not reach the network");
        let mut error = ProxyError::new(
            IpcErrorKind::EgressUnreachable,
            "connect.egress_unreachable",
            "The proxy engine started but traffic through it does not reach the network",
        );
        error.debug_context = Some(detail);
        self.abort_connect(error).await;
        false
    }

    /// A connect that cannot be completed is torn down completely: routes restored,
    /// xray stopped, nobody wants it any more.
    pub(in crate::actor) async fn abort_connect(&mut self, error: ProxyError) {
        self.supervisor.desired_connected = false;
        self.restart_at = None;
        let restored = self.restore_os().await;
        let _ = self
            .supervisor
            .stop_child(&mut self.state.xray_engine)
            .await;
        self.state.xray_engine.reap_if_exited();
        self.sync_exit_watch();
        self.release_relay().await;
        self.listening = false;
        if let Err(restore_error) = restored {
            tracing::warn!(error = %restore_error, "connect abort restore failed");
        } else {
            self.end_session();
        }
        self.state.last_error = Some(error.clone());
        // Publish before replying: the caller reads status right after the reply.
        self.publish();
        self.fail_enable(error);
    }

    /// Decides the xray config shape for the active strategy. The config is
    /// regenerated from the cached links on EVERY Enable (D4): an on-disk file from an
    /// older build or a previous mode is never trusted. Only a missing cache falls
    /// back to the file, loudly.
    async fn prepare_runtime(&mut self) -> Result<(), ProxyError> {
        let strategy = self.state.strategy();
        let tunnel = strategy.mode() == ConnectionMode::Tunnel;
        let stale_tunnel_config =
            !tunnel && xray_config_has_tun_inbound(&self.state.xray_config_path);
        let links = if tunnel || stale_tunnel_config {
            // These shapes cannot run on the old file: fetch if the cache is missing.
            crate::actor::cancellable(
                self.cancel_rx.clone(),
                cache::ensure_links(&mut self.state),
                || Err(cancelled_error()),
            )
            .await?
        } else {
            // Never fetches: no cached links, nothing to plan for.
            cache::cached_links(&mut self.state)
                .await
                .unwrap_or_default()
        };
        let has_source = self.state.config.subscription_source.is_some();
        let mut links = links;
        let mut reuse = disk_reuse_reason(has_source, &links);
        if reuse.is_some() {
            links = self.links_for_stale_disk_config().await?;
            reuse = disk_reuse_reason(has_source, &links);
        }
        if let Some(reason) = reuse {
            tracing::warn!("xray config reused from disk: {}", reason.describe());
        }
        let rewrite = reuse.is_none();
        // A user tuning profile only narrows the carousel to uTLS fingerprint
        // alternates; it must never leave a fingerprint that the pinned Xray cannot
        // use against the server unrecoverable (canon.proxy-dead-rc B).
        let carousel = rewrite;
        if let Some(reason) = reuse {
            tracing::info!("connect carousel skipped: {}", reason.describe());
        } else if !self.carousel_enabled() {
            tracing::info!(
                "connect carousel: transport tuning profile set, fingerprint alternates only"
            );
        }
        let env = self.state.strategy_env();
        let prepare_links = links.clone();
        let mut runtime =
            strategy::run_blocking(strategy, env, move |s, e| s.prepare(e, &prepare_links))
                .await??;
        runtime.connect_overlay = if carousel {
            self.run_connect_carousel(&links, &runtime).await?
        } else {
            self.state.connect_status = None;
            None
        };
        self.state.xray_runtime = runtime;
        if rewrite {
            crate::actor::cancellable(
                self.cancel_rx.clone(),
                regenerate_xray_config(&mut self.state),
                || Err(cancelled_error()),
            )
            .await?;
        }
        Ok(())
    }

    /// Enable is about to reuse the disk file. If an older builder wrote known-bad
    /// shapes into it, try once to get links (cancellable) so it is regenerated;
    /// with none, refuse with [`IpcErrorKind::StaleXrayConfig`]. A healthy file
    /// returns no links and keeps the reuse path.
    async fn links_for_stale_disk_config(&mut self) -> Result<Vec<String>, ProxyError> {
        let reasons = stale_disk_config_reasons(&self.state.xray_config_path).await;
        if reasons.is_empty() {
            return Ok(Vec::new());
        }
        let rules = reasons
            .iter()
            .map(|reason| reason.as_str())
            .collect::<Vec<_>>()
            .join(",");
        let fetched = crate::actor::cancellable(
            self.cancel_rx.clone(),
            cache::ensure_links(&mut self.state),
            || Err(cancelled_error()),
        )
        .await;
        match fetched {
            Ok(links) if !links.is_empty() => {
                tracing::warn!(rules = %rules, "stale xray config on disk: regenerating from fetched links");
                Ok(links)
            }
            Err(error) if error.code == cancelled_error().code => Err(error),
            other => {
                let fetch_error = other.err().map(|error| error.code);
                tracing::warn!(rules = %rules, ?fetch_error, "stale xray config on disk and no links to regenerate it: refusing to start");
                Err(ProxyError::new(
                    IpcErrorKind::StaleXrayConfig,
                    "engine.stale_xray_config",
                    "The saved proxy configuration is outdated and could not be refreshed. Re-add the subscription and try again",
                ))
            }
        }
    }

    /// Mode change: disconnect the old strategy completely, then make `target` active
    /// and persist it. Nothing is started here.
    pub(in crate::actor) async fn switch_mode(
        &mut self,
        target: ConnectionMode,
    ) -> Result<(), ProxyError> {
        let active = self.state.strategies().active_mode();
        if active != target {
            let was_attached = self.supervisor.desired_connected
                || self.state.proxy_enabled
                || self.state.xray_engine.is_running();
            if was_attached {
                if let Some(IpcResponse::Error { .. }) = self.disable().await.last() {
                    return Err(self.state.last_error.clone().unwrap_or_else(|| {
                        ProxyError::new(
                            IpcErrorKind::OsAdapter,
                            "mode.switch_failed",
                            "Could not disconnect the previous connection mode",
                        )
                    }));
                }
            }
        }
        if active != target || self.state.config.connection_mode != target {
            self.state.set_connection_mode(target);
            store::save(&self.state.config_path, &self.state.config).map_err(store_error)?;
        }
        self.publish();
        Ok(())
    }

    /// Entry for `Connect`/`EnableProxy`: parks the reply until xray (and the tun) is up.
    pub(in crate::actor) async fn start_enable(
        &mut self,
        requested: Option<ConnectionMode>,
        allow_relay_fallback: bool,
        preferred_binding_id: Option<String>,
        abort_gen: u64,
        reply: tokio::sync::oneshot::Sender<Vec<IpcResponse>>,
        peer: &proxy_ipc::PeerIdentity,
    ) {
        // A Disconnect sent after this Enable was queued: cancel before any mode switch.
        if self.current_abort_gen() != abort_gen {
            let _ = reply.send(vec![IpcResponse::err(cancelled_error())]);
            return;
        }
        let target = requested.unwrap_or(self.state.config.connection_mode);
        // Fail closed before anything is switched, persisted or started.
        if let Err(error) = self.state.strategies().ensure_supported(target) {
            let _ = reply.send(vec![IpcResponse::err(error)]);
            return;
        }
        let strategy = self.state.strategies().for_mode(target);
        if let Err(error) = strategy.check_peer(peer) {
            let _ = reply.send(vec![IpcResponse::err(error)]);
            return;
        }
        if target != self.state.strategies().active_mode()
            || target != self.state.config.connection_mode
        {
            if let Err(error) = self.switch_mode(target).await {
                let _ = reply.send(vec![IpcResponse::err(error)]);
                return;
            }
        }
        if let Err(error) = strategy.bind_peer(peer) {
            let _ = reply.send(vec![IpcResponse::err(error)]);
            return;
        }
        self.allow_relay_fallback = allow_relay_fallback;
        self.preferred_binding_id = preferred_binding_id;
        self.carousel.begin_session();
        if let Some(previous) = self.enable_reply.replace(reply) {
            let _ = previous.send(vec![IpcResponse::err(ProxyError::new(
                IpcErrorKind::Internal,
                "engine.cancelled",
                "Enable superseded by a newer enable",
            ))]);
        }
        if let Some(early) = self.begin_enable(abort_gen).await {
            self.release_unstarted_desktop();
            if let Some(parked) = self.enable_reply.take() {
                let _ = parked.send(early);
            }
        }
    }

    /// `SaveConfig` changed `connection_mode`: re-attach under the new mode if connected.
    pub(in crate::actor) async fn follow_saved_mode(
        &mut self,
        responses: &mut Vec<IpcResponse>,
        peer: &proxy_ipc::PeerIdentity,
    ) {
        let target = self.state.config.connection_mode;
        if target == self.state.strategies().active_mode() {
            return;
        }
        // Backstop: SaveConfig already rejects unsupported modes before persisting.
        if let Err(error) = self.state.strategies().ensure_supported(target) {
            responses.clear();
            responses.push(IpcResponse::err(error));
            return;
        }
        let reconnect = self.supervisor.desired_connected;
        self.state.engine_restart_requested = false;
        if let Err(error) = self.switch_mode(target).await {
            responses.clear();
            responses.push(IpcResponse::err(error));
            return;
        }
        if reconnect {
            if let Err(error) = self.state.strategy().bind_peer(peer) {
                *responses = vec![IpcResponse::err(error)];
                return;
            }
            let generation = self.current_abort_gen();
            if let Some(early) = self.begin_enable(generation).await {
                self.release_unstarted_desktop();
                *responses = early;
            }
        }
    }

    fn release_unstarted_desktop(&mut self) {
        if self.state.strategy().requires_desktop_session()
            && !self.state.xray_engine.is_running()
            && !self.state.proxy_enabled
        {
            self.supervisor.desired_connected = false;
            self.end_session();
            self.publish();
        }
    }
}

#[cfg(test)]
mod reuse_tests {
    use super::*;

    #[test]
    fn disk_is_reused_only_without_links_and_says_why() {
        let links = vec!["vless://x".to_string()];
        assert_eq!(disk_reuse_reason(true, &links), None);
        assert_eq!(disk_reuse_reason(true, &[]), Some(DiskReuse::NoCachedLinks));
        assert_eq!(
            disk_reuse_reason(false, &links),
            Some(DiskReuse::NoSubscription)
        );
    }
}
