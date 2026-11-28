//! Connection carousel on the actor: overlay selection during enable and the
//! controlled re-probe after a quality collapse. canon.connect-carousel C7/C8,
//! amend1 R4/R6/R7.
//!
//! All counters and timers live in [`crate::connect::CarouselState`]; the I/O
//! (probe core, runner, store) is in [`crate::connect`] and runs without any actor
//! state borrowed.

use std::future::Future;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use proxy_core::xray::connect::{
    profile_identity, ConnectMethodSource, ConnectMethodStatus, PlanScope,
};
use proxy_core::xray::tuning::TransportTuningProfile;
use proxy_core::{build_xray_config, ConnectionMode, IpcErrorKind, ProxyError};

use crate::actor::ServiceActor;
use crate::connect::{
    deadline_resolution, pick_profile_outbound, ActiveOverlay, DriverRequest, ReprobeDenied,
    Resolution, ResolvePath,
};
use crate::strategy::{self, XrayRuntime};
use crate::subscription::apply::xray_build_input;
use crate::subscription::cache;
use crate::subscription::fetch::{cancelled_error, wait_cancelled};
use crate::telemetry::sampler;

/// Minimum spacing of collapse samples (the observatory's own burst cadence).
const QUALITY_SAMPLE_EVERY: Duration = Duration::from_secs(10);
/// A hung metrics endpoint must not stall the actor loop.
const QUALITY_SAMPLE_TIMEOUT: Duration = Duration::from_millis(800);

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

impl ServiceActor {
    /// A user-chosen transport tuning profile wins over the carousel (C8).
    pub(in crate::actor) fn carousel_enabled(&self) -> bool {
        self.state.config.transport_tuning.profile == TransportTuningProfile::Off
    }

    /// Binds the connect or re-probe that is starting to Disconnect generation
    /// `generation`: only a Disconnect issued after that value was captured aborts
    /// it. A queued Enable passes the value captured when it was SENT, so a
    /// Disconnect that overtook it in time (but sits behind it in the mailbox)
    /// still wins (amend1 R6).
    pub(in crate::actor) fn begin_abortable(&mut self, generation: u64) {
        self.connect_gen = generation;
    }

    /// Generation to bind work that was not queued by a client (re-probe, mode follow).
    pub(in crate::actor) fn current_abort_gen(&self) -> u64 {
        *self.abort_rx.borrow()
    }

    /// True once a Disconnect arrived after the bound generation, or the service
    /// shuts down. Checked right before any session start (R6).
    pub(in crate::actor) fn connect_aborted(&self) -> bool {
        *self.abort_rx.borrow() != self.connect_gen || *self.cancel_rx.borrow()
    }

    /// Runs `operation` until it ends or a Disconnect / shutdown aborts it.
    pub(in crate::actor) async fn until_aborted<T>(
        &self,
        operation: impl Future<Output = T>,
    ) -> Option<T> {
        let mut abort = self.abort_rx.clone();
        let mut cancel = self.cancel_rx.clone();
        let bound = self.connect_gen;
        tokio::select! {
            biased;
            _ = abort.wait_for(|generation| *generation != bound) => None,
            _ = wait_cancelled(&mut cancel) => None,
            output = operation => Some(output),
        }
    }

    /// Request for the driver plus the identity the result is bound to; `None`
    /// when the links yield no probeable proxy outbound.
    fn carousel_request(
        &self,
        links: &[String],
        runtime: &XrayRuntime,
        force_full: bool,
    ) -> Option<(DriverRequest, proxy_core::xray::connect::ProfileIdentity)> {
        let verbatim = XrayRuntime {
            connect_overlay: None,
            ..runtime.clone()
        };
        let state = &self.state;
        let input = xray_build_input(
            &state.config.transport_tuning,
            state.config.local_port,
            links.to_vec(),
            &state.config.whitelist,
            &state.config.bypass,
            state.config.selected_profile_tag.as_deref(),
            &verbatim,
        );
        // A build error resurfaces from the real regeneration with its own message.
        let built = build_xray_config(&input).ok()?;
        let outbound =
            pick_profile_outbound(&built.config, state.config.selected_profile_tag.as_deref())?;
        let identity = profile_identity(&outbound)?;
        let request = DriverRequest {
            state_dir: state.state_dir.clone(),
            xray_bin: state.xray_engine.xray_bin().to_path_buf(),
            outbound,
            force_full,
            scope: if self.carousel_enabled() {
                PlanScope::Full
            } else {
                PlanScope::FingerprintOnly
            },
            bind_interface: runtime.bind_interface.clone(),
            now_unix: unix_now(),
        };
        Some((request, identity))
    }

    /// Runs one carousel resolution. `Ok(None)` = connect with the profile as-is;
    /// `Err` = aborted by Disconnect/shutdown (nothing must start afterwards).
    ///
    /// Never fails the connect otherwise: when the probe cannot run (or does not
    /// finish within the overall deadline), the stored last-good overlay (else the
    /// profile) is used and the reason is parked in `carousel.warning`, surfaced
    /// typed after Ready.
    ///
    /// `reprobe`: a session is running. `connect_status` keeps describing the
    /// overlay actually running; the caller updates it only after the engine swap.
    async fn resolve_overlay(
        &mut self,
        links: &[String],
        runtime: &XrayRuntime,
        force_full: bool,
        reprobe: bool,
    ) -> Result<(Option<ActiveOverlay>, ResolvePath), ProxyError> {
        self.carousel.warning = None;
        let Some((request, identity)) = self.carousel_request(links, runtime, force_full) else {
            tracing::info!(
                "connect carousel skipped: the cached links yield no probeable outbound"
            );
            if !reprobe {
                self.state.connect_status = None;
            }
            return Ok((None, ResolvePath::Unavailable));
        };
        let previous = self.state.connect_status;
        self.state.connect_status = Some(ConnectMethodStatus {
            probing: true,
            ..previous.unwrap_or_default()
        });
        self.publish();

        let now = request.now_unix;
        let state_dir = request.state_dir.clone();
        let deadline = self.state.connect_resolve_deadline();
        let driver = self.state.carousel_driver();
        let resolving = async {
            match tokio::time::timeout(deadline, driver.resolve(request)).await {
                Ok(resolution) => resolution,
                Err(_) => {
                    tracing::warn!("connect carousel exceeded its overall deadline");
                    deadline_resolution(&state_dir, &identity).await
                }
            }
        };
        let Some(resolution) = self.until_aborted(resolving).await else {
            self.state.connect_status = previous;
            self.publish();
            return Err(cancelled_error());
        };
        let Resolution {
            overlay,
            path,
            warning,
            ..
        } = resolution;
        let active = (!overlay.is_verbatim()).then_some(ActiveOverlay { identity, overlay });
        let error_kind = path_error_kind(path);
        self.state.connect_status = if reprobe {
            // The running overlay stays the source; only the probe outcome changes.
            previous.map(|status| ConnectMethodStatus {
                probing: false,
                error_kind,
                ..status
            })
        } else {
            Some(method_status(active.is_some(), now, error_kind))
        };
        self.carousel.warning = warning;
        Ok((active, path))
    }

    /// Overlay for the connect that is being prepared (fast path / full carousel).
    pub(in crate::actor) async fn run_connect_carousel(
        &mut self,
        links: &[String],
        runtime: &XrayRuntime,
    ) -> Result<Option<ActiveOverlay>, ProxyError> {
        let (overlay, path) = self.resolve_overlay(links, runtime, false, false).await?;
        // A PASS through the carousel's probe core is the egress proof of this Enable.
        self.carousel.egress_proven = matches!(path, ResolvePath::Full | ResolvePath::FastPath);
        Ok(overlay)
    }

    /// Fresh quality baseline for a session that just became Ready.
    pub(in crate::actor) fn begin_quality_watch(&mut self) {
        self.carousel.begin_watch();
    }

    /// Rate-limited sample of the running session; feeds the collapse detector.
    pub(in crate::actor) async fn poll_connect_quality(&mut self) {
        if !self.carousel_enabled()
            || self
                .carousel
                .last_sample
                .is_some_and(|at| at.elapsed() < QUALITY_SAMPLE_EVERY)
        {
            return;
        }
        self.carousel.last_sample = Some(Instant::now());
        let tag = strategy::metrics_inbound_tag(self.state.strategies().active_mode());
        let sampled = tokio::time::timeout(
            QUALITY_SAMPLE_TIMEOUT,
            sampler::sample_quality(
                self.state.config.local_port,
                tag,
                self.active_outbound.as_deref(),
            ),
        )
        .await;
        let Ok(Ok(sample)) = sampled else {
            return;
        };
        if self.carousel.collapse.observe(sample) {
            self.on_quality_collapsed().await;
        }
    }

    /// C7 + amend1 R4: on collapse the session (engine and OS proxy) stays up while
    /// the probe core runs in parallel; only if the winner differs is the engine
    /// restarted with the new overlay. Subject to the cooldown and the per-session
    /// cap; beyond the cap the session is kept and the typed condition surfaces.
    pub(in crate::actor) async fn on_quality_collapsed(&mut self) {
        if !(self.supervisor.desired_connected
            && self.state.proxy_enabled
            && self.carousel_enabled())
        {
            return;
        }
        match self.carousel.reprobe.try_start(Instant::now()) {
            Ok(()) => {}
            Err(ReprobeDenied::Cooldown) => {
                tracing::info!("connect quality collapsed; re-probe is cooling down");
                return;
            }
            Err(ReprobeDenied::SessionLimit) => {
                if !std::mem::replace(&mut self.carousel.exhausted_reported, true) {
                    tracing::warn!(
                        "connect quality collapsed; re-probe limit reached, keeping session"
                    );
                    self.state.last_error = Some(ProxyError::new(
                        IpcErrorKind::ConnectProbeExhausted,
                        "connect.reprobe_exhausted",
                        "Connection quality dropped and automatic re-probing is exhausted for this session",
                    ));
                    if let Some(status) = self.state.connect_status.as_mut() {
                        status.error_kind = Some(IpcErrorKind::ConnectProbeExhausted);
                    }
                    self.publish();
                }
                return;
            }
        }
        // Cached links only: a re-probe never waits on the network.
        let Some(links) = cache::cached_links(&mut self.state).await else {
            return;
        };
        tracing::warn!(
            attempt = self.carousel.reprobe.used(),
            "connect quality collapsed; re-probing alongside the live session"
        );
        let generation = self.current_abort_gen();
        self.begin_abortable(generation);
        let runtime = self.state.xray_runtime.clone();
        let Ok((next, path)) = self.resolve_overlay(&links, &runtime, true, true).await else {
            return;
        };
        if self.connect_aborted() || !self.supervisor.desired_connected {
            return;
        }
        match path {
            ResolvePath::Full | ResolvePath::FastPath => {}
            // Nothing vouched for a different method: the live session stays as is.
            ResolvePath::Exhausted | ResolvePath::Unavailable => {
                self.state.last_error = self.carousel.warning.take();
                self.publish();
                return;
            }
        }
        if next == runtime.connect_overlay {
            tracing::info!("connect re-probe kept the current method");
            self.state.connect_status = Some(method_status(next.is_some(), unix_now(), None));
            self.publish();
            return;
        }
        let running = next.is_some();
        if self.swap_engine_overlay(next).await {
            self.state.connect_status = Some(method_status(running, unix_now(), None));
            self.publish();
        }
    }

    /// Restarts only the engine with `next` baked in (same local port). In proxy
    /// mode the OS proxy is not touched; the next Ready skips the OS apply.
    /// Returns true when the engine now runs `next`; on failure the previous
    /// overlay is back in the runtime (and the config) so status stays truthful.
    ///
    /// Tunnel mode (P3): routes are restored before and re-applied after the engine
    /// restart, so traffic is briefly unrouted around the swap (accepted for v1).
    async fn swap_engine_overlay(&mut self, next: Option<ActiveOverlay>) -> bool {
        let tunnel = self.state.strategies().active_mode() == ConnectionMode::Tunnel;
        let previous = std::mem::replace(&mut self.state.xray_runtime.connect_overlay, next);
        if let Err(error) = self.regenerate_config_cancellable().await {
            tracing::warn!(error = %error, "config regeneration for the re-probe winner failed");
            self.state.xray_runtime.connect_overlay = previous;
            return false;
        }
        if tunnel {
            // Routes follow the physical-rebind order: restore, restart, re-apply on Ready.
            if let Err(error) = self.restore_os().await {
                tracing::warn!(error = %error, "route restore before engine swap failed");
                self.state.xray_runtime.connect_overlay = previous;
                self.state.last_error = Some(error);
                self.publish();
                return false;
            }
        } else {
            self.engine_swap = true;
        }
        if let Err(error) = self.restart_via_supervisor().await {
            tracing::warn!(error = %error, "engine restart for the re-probe winner failed");
            self.state.xray_runtime.connect_overlay = previous;
            if let Err(error) = self.regenerate_config_cancellable().await {
                tracing::warn!(error = %error, "config rollback after a failed engine swap failed");
            }
            return false;
        }
        true
    }
}

/// Typed probe outcome for a resolution path; `None` when the method has proof
/// (or the profile was kept by choice).
fn path_error_kind(path: ResolvePath) -> Option<IpcErrorKind> {
    match path {
        ResolvePath::Full | ResolvePath::FastPath => None,
        ResolvePath::Exhausted => Some(IpcErrorKind::ConnectProbeExhausted),
        ResolvePath::Unavailable => Some(IpcErrorKind::ConnectProbeUnavailable),
    }
}

fn method_status(
    overlay_running: bool,
    now: u64,
    error_kind: Option<IpcErrorKind>,
) -> ConnectMethodStatus {
    ConnectMethodStatus {
        source: if overlay_running {
            ConnectMethodSource::Overlay
        } else {
            ConnectMethodSource::Profile
        },
        probing: false,
        last_probe_unix: Some(now),
        error_kind,
    }
}
