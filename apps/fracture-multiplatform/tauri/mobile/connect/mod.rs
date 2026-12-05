//! Android connect carousel glue (canon.connect-carousel C1, C5-C8).
//!
//! `mobile/mod.rs` only calls into this module. Ownership: `proxy-core` computes
//! (planner, probe config, verdict, store schema), `proxy-probe` does the probe
//! I/O, Kotlin only starts/stops the probe core, and this module orchestrates and
//! owns the per-session counters.

mod collapse;
mod orchestrator;
mod reconnect;
#[cfg(any(target_os = "android", test))]
pub(super) mod recovery;
mod store_io;

use std::net::TcpListener;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use proxy_core::xray::connect::{
    build_probe_config, session_egress_proven, Candidate, CandidateOrigin, CandidateResult,
    ConnectMethodStatus, ConnectOverlay, PROBE_TARGETS,
};
use proxy_core::xray::tuning::TransportTuningProfile;
use proxy_core::{IpcErrorKind, ProxyError};
use proxy_probe::{ProbeEndpoint, ProbeLimits};
use serde_json::Value;
use tauri::AppHandle;

use self::collapse::ReprobeBudget;
use self::orchestrator::{
    Orchestrator, ProbeCore, ProbeCoreError, ProbeEnv, ProbeRunner, Resolution, ResolveRequest,
};
use self::reconnect::{spawn_watchdog, wait_session_down};
use self::store_io::{FileOverlayStore, ReadOnlyFlag};
use crate::android::vpn_plugin::{self, AndroidVpnState, AndroidVpnStatus, RelayPrepareError};
use crate::mobile::discovery::plan::boottime_ms;
use crate::mobile::{
    build_android_session_spec_for, discovery, persistence, stop_vpn_and_clear_specs,
    vpn_session_active, AndroidRouting, MobileFoundationState, StoredMobileSubscription,
};
use proxy_core::config::mobile::{RelayEgressBudget, XraySessionSpec};
use proxy_core::consts::service::{TELEMOST_EGRESS_BUDGET_MS, TELEMOST_PROBE_TARGET_BUDGET_MS};
use proxy_core::profile::features::ProfileDescriptor;
use proxy_core::relay::{
    apply_path, Digest256, PreparedRelay, PublisherId, RelayPath, RelayProvider, TransportPolicy,
};
use proxy_core::xray::config::is_server_auto_profile_tag;
use proxy_core::xray::connect::ProfileIdentity;
use tauri::Manager;

/// Port-range search attempts for the probe inbounds.
const PORT_ATTEMPTS: u32 = 32;
const PORT_RANGE_START: u64 = 20_000;
const PORT_RANGE_SPAN: u64 = 30_000;

/// Per-process carousel state: the single owner of method status and re-probe counters.
pub struct ConnectState {
    /// Serializes resolve + start so probe and session cores never overlap.
    gate: tokio::sync::Mutex<()>,
    /// The overlay store file was written by a newer app: never overwrite it this run.
    store_read_only: ReadOnlyFlag,
    /// Bumped on every user connect/disconnect; stale watchdogs and reconnects stop.
    generation: AtomicU64,
    inner: Mutex<Inner>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveRelayMetadata {
    pub session_id: String,
    pub binding_id: PublisherId,
    pub provider: RelayProvider,
    pub profile_identity: ProfileIdentity,
    pub outbound_digest: Digest256,
    pub binding_digest: Digest256,
    pub effective_expires_at: i64,
    pub attempt_id: Option<i64>,
}

impl ActiveRelayMetadata {
    #[must_use]
    pub fn binding_snapshot(&self) -> discovery::plan::ActiveRelayBindingSnapshot {
        discovery::plan::ActiveRelayBindingSnapshot {
            binding_id: self.binding_id.clone(),
            profile_identity: self.profile_identity.clone(),
            outbound_digest: self.outbound_digest.clone(),
            binding_digest: self.binding_digest.clone(),
            effective_expires_at: self.effective_expires_at,
        }
    }
}

#[derive(Default)]
struct Inner {
    method: Option<ConnectMethodStatus>,
    /// User consent for this generation, including its controlled reconnects.
    allow_relay_fallback: bool,
    budget: ReprobeBudget,
    /// A controlled reconnect is stopping, probing or restarting the session.
    reconnecting: bool,
    /// Pending relay metadata recorded BEFORE Prepare/probe so authoritative withdrawal cancels both.
    pending_relay: Option<ActiveRelayMetadata>,
    /// Metadata of the currently verified running relay lease (never secrets, no second timer).
    active_relay: Option<ActiveRelayMetadata>,
    /// Active VK Calls room created for a dynamic wire-2 VK TURN session.
    active_vk_call: Option<relay_auth::ActiveVkCall>,
}

impl Default for ConnectState {
    fn default() -> Self {
        Self {
            gate: tokio::sync::Mutex::new(()),
            store_read_only: ReadOnlyFlag::default(),
            generation: AtomicU64::new(0),
            inner: Mutex::new(Inner::default()),
        }
    }
}

impl ConnectState {
    pub(crate) fn replace_active_vk_call(&self, next: Option<relay_auth::ActiveVkCall>) {
        let prev = {
            let mut inner = self.lock();
            std::mem::replace(&mut inner.active_vk_call, next)
        };
        if let Some(call) = prev {
            tauri::async_runtime::spawn(crate::relay_auth::finish_vk_call_best_effort(call));
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// New user-initiated session: fresh counters, older watchdogs retire.
    fn begin_session(&self, allow_relay_fallback: Option<bool>) -> u64 {
        let mut inner = self.lock();
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        inner.allow_relay_fallback = allow_relay_fallback.unwrap_or_default();
        inner.method = None;
        inner.budget = ReprobeBudget::default();
        inner.reconnecting = false;
        inner.pending_relay = None;
        inner.active_relay = None;
        generation
    }

    /// User disconnect / authoritative withdrawal: retires watchdogs, doubles as cancel token of
    /// in-flight connect/reconnect/prepare/probe, and clears both pending and active relay metadata.
    pub fn end_session(&self) {
        let mut inner = self.lock();
        self.generation.fetch_add(1, Ordering::SeqCst);
        inner.allow_relay_fallback = false;
        inner.method = None;
        inner.reconnecting = false;
        inner.pending_relay = None;
        inner.active_relay = None;
    }

    fn can_try_relay(
        &self,
        generation: u64,
        direct_resolution: &orchestrator::ResolutionKind,
    ) -> bool {
        let inner = self.lock();
        self.is_current(generation)
            && inner.allow_relay_fallback
            && matches!(
                direct_resolution,
                orchestrator::ResolutionKind::Exhausted(_)
            )
    }

    /// An explicit opt-out lets the UI offer a retry. Legacy callers still try Direct.
    fn direct_probe_rejection(
        &self,
        generation: u64,
        allow_relay_fallback: Option<bool>,
        direct_resolution: &orchestrator::ResolutionKind,
    ) -> Option<String> {
        if !self.is_current(generation) || allow_relay_fallback != Some(false) {
            return None;
        }
        let orchestrator::ResolutionKind::Exhausted(error) = direct_resolution else {
            return None;
        };
        let public_error = ProxyError::new(
            IpcErrorKind::ConnectProbeExhausted,
            error.code.as_str(),
            error.user_message.as_str(),
        );
        Some(encode_connect_error(public_error))
    }

    pub fn set_pending_relay(&self, generation: u64, meta: Option<ActiveRelayMetadata>) {
        let mut inner = self.lock();
        if self.is_current(generation) {
            inner.pending_relay = meta;
        }
    }

    pub fn set_active_relay(&self, generation: u64, meta: Option<ActiveRelayMetadata>) {
        let mut inner = self.lock();
        if self.is_current(generation) {
            inner.pending_relay = None;
            inner.active_relay = meta;
        }
    }

    pub fn active_relay(&self) -> Option<ActiveRelayMetadata> {
        self.lock().active_relay.clone()
    }

    pub fn active_or_pending_relay(&self) -> Option<ActiveRelayMetadata> {
        let inner = self.lock();
        inner
            .active_relay
            .clone()
            .or_else(|| inner.pending_relay.clone())
    }

    pub fn clear_active_relay(&self) {
        let mut inner = self.lock();
        inner.pending_relay = None;
        inner.active_relay = None;
    }

    fn is_current(&self, generation: u64) -> bool {
        self.generation.load(Ordering::SeqCst) == generation
    }

    /// Reports the probe running; a stale generation (user Disconnect) writes nothing. The
    /// check runs under the state lock so it cannot interleave with `end_session`'s clear.
    fn set_probing_if_current(&self, generation: u64, probing: bool) {
        let mut inner = self.lock();
        if !self.is_current(generation) {
            return;
        }
        let mut method = inner.method.unwrap_or_default();
        method.probing = probing;
        inner.method = Some(method);
    }

    /// Publishes the resolved method unless the generation went stale meanwhile.
    fn apply_if_current(&self, generation: u64, resolution: &Resolution) {
        let mut inner = self.lock();
        if self.is_current(generation) {
            inner.method = Some(resolution.status);
        }
    }

    /// The re-probe budget is used up: the session stays, the typed outcome says why the
    /// collapse was not repaired. Cleared by the next resolution (success replaces status).
    fn mark_reprobe_exhausted(&self, generation: u64) {
        let mut inner = self.lock();
        if !self.is_current(generation) {
            return;
        }
        let mut method = inner.method.unwrap_or_default();
        method.error_kind = Some(IpcErrorKind::ConnectProbeExhausted);
        inner.method = Some(method);
    }

    /// Marks a controlled reconnect; cleared on drop of the returned guard.
    /// The flag is set only while `generation` is current, checked under the state lock
    /// (`end_session` takes it too), so a Disconnect cannot leave it stuck; a stale
    /// generation yields a no-op guard.
    fn reconnecting(&self, generation: u64) -> ReconnectGuard<'_> {
        let mut inner = self.lock();
        let armed = self.is_current(generation);
        if armed {
            inner.reconnecting = true;
        }
        ReconnectGuard {
            state: self,
            generation,
            armed,
        }
    }

    /// Fills the Rust-owned fields of a Kotlin status. During a controlled reconnect the
    /// existing `Reconnecting` state is reported (amend1 R4) instead of the transient
    /// stop/probe states.
    pub fn decorate(&self, mut status: AndroidVpnStatus) -> AndroidVpnStatus {
        let inner = self.lock();
        status.connect_method = inner.method;
        if inner.reconnecting
            && matches!(
                status.state,
                AndroidVpnState::Disconnected
                    | AndroidVpnState::Disconnecting
                    | AndroidVpnState::Connecting
                    | AndroidVpnState::Preparing
            )
        {
            status.state = AndroidVpnState::Reconnecting;
        }
        status
    }
}

struct ReconnectGuard<'a> {
    state: &'a ConnectState,
    generation: u64,
    armed: bool,
}

impl Drop for ReconnectGuard<'_> {
    fn drop(&mut self) {
        // Only clear our own marker: a newer connect/disconnect already reset it.
        if !self.armed {
            return;
        }
        let mut inner = self.state.lock();
        if self.state.is_current(self.generation) {
            inner.reconnecting = false;
        }
    }
}

struct PluginProbeCore {
    app: AppHandle,
}

impl ProbeCore for PluginProbeCore {
    async fn start(&self, config_json: String) -> Result<(), ProbeCoreError> {
        let app = self.app.clone();
        tauri::async_runtime::spawn_blocking(move || {
            vpn_plugin::start_probe_core(&app, config_json)
        })
        .await
        .map_err(|error| ProbeCoreError::Failed(error.to_string()))?
    }

    async fn stop(&self) -> Result<(), ProbeCoreError> {
        let app = self.app.clone();
        tauri::async_runtime::spawn_blocking(move || vpn_plugin::stop_probe_core(&app))
            .await
            .map_err(|error| ProbeCoreError::Failed(error.to_string()))?
    }
}

struct LiveRunner;

impl ProbeRunner for LiveRunner {
    async fn run(
        &self,
        endpoints: Vec<ProbeEndpoint>,
        limits: ProbeLimits,
    ) -> Vec<CandidateResult> {
        proxy_probe::run_probe(&endpoints, PROBE_TARGETS, limits).await
    }
}

struct LiveEnv;

impl ProbeEnv for LiveEnv {
    fn now_unix(&self) -> u64 {
        now_unix()
    }

    async fn free_port_range(&self, count: u8) -> Option<u16> {
        // Socket binds block: keep them off the async worker.
        tauri::async_runtime::spawn_blocking(move || find_free_port_range(count))
            .await
            .ok()
            .flatten()
    }

    fn random_auth(&self) -> (String, String) {
        (
            uuid::Uuid::new_v4().simple().to_string(),
            uuid::Uuid::new_v4().simple().to_string(),
        )
    }
}

fn find_free_port_range(count: u8) -> Option<u16> {
    (0..PORT_ATTEMPTS).find_map(|_| {
        let offset = uuid::Uuid::new_v4().as_u128() % u128::from(PORT_RANGE_SPAN);
        let base = u16::try_from(PORT_RANGE_START + u64::try_from(offset).ok()?).ok()?;
        let held: Option<Vec<TcpListener>> = (0..u16::from(count))
            .map(|i| TcpListener::bind((proxy_core::consts::net::LOOPBACK_HOST, base + i)).ok())
            .collect();
        held.map(|_| base)
    })
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The `proxy-*` outbound the session will use: the first of `preferred` tags (user
/// selection, then the builder's resolved active outbound) that exists, else the first
/// `proxy-*` outbound of the built (overlay-free) session config.
fn profile_outbound(config_json: &str, preferred: &[Option<&str>]) -> Option<Value> {
    let config: Value = serde_json::from_str(config_json).ok()?;
    let outbounds = config.get("outbounds")?.as_array()?;
    let tag_of = |o: &Value| o.get("tag").and_then(Value::as_str).map(str::to_owned);
    preferred
        .iter()
        .flatten()
        .find_map(|wanted| {
            outbounds
                .iter()
                .find(|o| tag_of(o).as_deref() == Some(*wanted))
        })
        .or_else(|| {
            outbounds.iter().find(|o| {
                tag_of(o)
                    .is_some_and(|tag| tag.starts_with(proxy_core::protocol::vless::PROXY_SELECTOR))
            })
        })
        .cloned()
}

/// Runs the carousel for `stored` and returns the overlay to start the session with.
/// Never fails: problems degrade to the profile verbatim plus a typed error.
pub async fn resolve(
    app: &AppHandle,
    state: &ConnectState,
    generation: u64,
    stored: &StoredMobileSubscription,
    routing: &AndroidRouting,
    forced_full: bool,
) -> Resolution {
    let unavailable = |error: ProxyError| Resolution {
        overlay: ConnectOverlay::default(),
        identity: None,
        status: ConnectMethodStatus {
            error_kind: Some(IpcErrorKind::ConnectProbeUnavailable),
            ..ConnectMethodStatus::default()
        },
        kind: orchestrator::ResolutionKind::Unavailable(error),
        elapsed: Duration::ZERO,
    };
    let built = match build_android_session_spec_for(
        &stored.content,
        stored.port,
        stored.selected_profile_tag.as_deref(),
        routing,
        None,
    ) {
        Ok(spec) => spec,
        Err(message) => {
            return unavailable(ProxyError::new(
                IpcErrorKind::Internal,
                "connect.profile_build",
                message,
            ))
        }
    };
    let preferred = [
        stored.selected_profile_tag.as_deref(),
        built.active_outbound.as_deref(),
    ];
    let Some(outbound) = profile_outbound(&built.config_json, &preferred) else {
        return unavailable(ProxyError::new(
            IpcErrorKind::Internal,
            "connect.profile_unusable",
            "Connection profile cannot be probed",
        ));
    };
    let store = match FileOverlayStore::for_app(app, state.store_read_only.clone()) {
        Ok(store) => store,
        Err(message) => {
            return unavailable(ProxyError::new(
                IpcErrorKind::Io,
                "connect.store_path",
                message,
            ))
        }
    };

    state.set_probing_if_current(generation, true);
    let core = PluginProbeCore { app: app.clone() };
    let is_cancelled = || !state.is_current(generation);
    let orchestrator = Orchestrator {
        core: &core,
        runner: &LiveRunner,
        env: &LiveEnv,
        store: &store,
    };
    let resolution = orchestrator
        .resolve(&ResolveRequest {
            profile_outbound: &outbound,
            forced_full,
            carousel_enabled: routing.transport_tuning.profile == TransportTuningProfile::Off,
            cancelled: &is_cancelled,
        })
        .await;
    state.apply_if_current(generation, &resolution);
    // Never `{:?}` the kind: it carries ProxyError debug context. Code only.
    log::info!(
        "[fracture] connect carousel: {} in {} ms",
        resolution.describe(),
        resolution.elapsed.as_millis()
    );
    resolution
}

/// User Connect: resolve, start the session with the winner, then watch for collapse.
///
/// Generation is taken before the gate so a Disconnect that lands while this connect is
/// queued, probing or about to start cancels it (amend1 R6) instead of being overwritten.
pub async fn connect(
    app: &AppHandle,
    foundation: &MobileFoundationState,
    allow_relay_fallback: Option<bool>,
) -> Result<AndroidVpnStatus, String> {
    let state = &foundation.connect;
    let (stored, generation) = {
        let _subscription = foundation.subscription_gate.lock().await;
        let stored = super::hydrate_stored_subscription(app, foundation)?
            .ok_or_else(|| "No stored subscription to start VPN".to_string())?;
        (stored, state.begin_session(allow_relay_fallback))
    };
    let _gate = state.gate.lock().await;
    if !state.is_current(generation) {
        return current_status(app, state).await;
    }
    // amend1 R7: a connect while a session is active stops it first; probe and session
    // cores must never overlap, and a verbatim restart would hide the stale overlay.
    stop_active_session(app).await?;
    if !state.is_current(generation) {
        return current_status(app, state).await;
    }
    let routing = persistence::load_routing(app)?;
    let resolution = resolve(app, state, generation, &stored, &routing, false).await;
    if !state.is_current(generation) {
        log::info!("[fracture] connect cancelled during the connection check");
        return current_status(app, state).await;
    }
    if let Some(rejection) =
        state.direct_probe_rejection(generation, allow_relay_fallback, &resolution.kind)
    {
        return Err(rejection);
    }
    let status = start_session(
        app,
        state,
        generation,
        &stored,
        &routing,
        &resolution,
        SessionStartOrigin::User(allow_relay_fallback),
    )
    .await?;
    if !state.is_current(generation) {
        // Disconnect raced the start: take the session back down, no resurrection.
        log::info!("[fracture] connect cancelled while starting; stopping the session");
        return stop_session_and_clear(app).await.map(|s| state.decorate(s));
    }
    spawn_watchdog(app.clone(), generation);
    Ok(state.decorate(status))
}

/// Disconnect-side half of the cancel token: stops a running probe core and drops the
/// controlled-reconnect marker so the stop publishes as a real Disconnect. Best effort and
/// idempotent; never touches the VPN session.
pub fn on_user_disconnect(app: &AppHandle) {
    if let Some(foundation) = app.try_state::<MobileFoundationState>() {
        foundation.connect.replace_active_vk_call(None);
    }
    if let Err(error) = vpn_plugin::stop_probe_core(app) {
        log::warn!("[fracture] stopProbeCore on disconnect failed: {error}");
    }
    if let Err(error) = vpn_plugin::stop_relay(app, None, None) {
        log::warn!("[fracture] stopRelay on disconnect failed: {error}");
    }
    if let Err(error) = vpn_plugin::set_reconnecting(app, false) {
        log::warn!("[fracture] clearing the reconnect marker failed: {error}");
    }
}

async fn current_status(app: &AppHandle, state: &ConnectState) -> Result<AndroidVpnStatus, String> {
    let app = app.clone();
    let status = tauri::async_runtime::spawn_blocking(move || vpn_plugin::get_vpn_status(&app))
        .await
        .map_err(|error| error.to_string())??;
    Ok(state.decorate(status))
}

async fn stop_session(app: &AppHandle) -> Result<AndroidVpnStatus, String> {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || vpn_plugin::stop_vpn(&app))
        .await
        .map_err(|error| error.to_string())?
}

/// Stop for a cancelled start: the session spec must go with it, or Kotlin could restart
/// from the spec file of a connect the user already abandoned.
async fn stop_session_and_clear(app: &AppHandle) -> Result<AndroidVpnStatus, String> {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || stop_vpn_and_clear_specs(&app))
        .await
        .map_err(|error| error.to_string())?
}

/// Stops a live session (if any) and waits until Kotlin reports it down.
async fn stop_active_session(app: &AppHandle) -> Result<(), String> {
    let probe_app = app.clone();
    let status =
        tauri::async_runtime::spawn_blocking(move || vpn_plugin::get_vpn_status(&probe_app))
            .await
            .map_err(|error| error.to_string())??;
    if vpn_session_active(status.state) || status.state == AndroidVpnState::Disconnecting {
        stop_session(app).await?;
        wait_session_down(app).await?;
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub(super) enum SessionStartOrigin {
    User(Option<bool>),
    ControlledReconnect,
}

impl SessionStartOrigin {
    fn require_verified_relay(
        self,
        direct_resolution: &orchestrator::ResolutionKind,
        relay_deadline_ms: Option<u64>,
        now_ms: u64,
    ) -> Result<(), ProxyError> {
        if matches!(self, Self::User(Some(true)))
            && matches!(
                direct_resolution,
                orchestrator::ResolutionKind::Exhausted(_)
            )
            && !relay_deadline_ms.is_some_and(|deadline| now_ms < deadline)
        {
            return Err(ProxyError::new(
                IpcErrorKind::EgressUnreachable,
                "relay.egress_unverified",
                "The relay could not complete the reachability check",
            ));
        }
        Ok(())
    }
}

fn encode_connect_error(error: ProxyError) -> String {
    serde_json::to_string(&error).unwrap_or(error.user_message)
}

pub(super) async fn start_session(
    app: &AppHandle,
    state: &ConnectState,
    generation: u64,
    stored: &StoredMobileSubscription,
    routing: &AndroidRouting,
    resolution: &Resolution,
    origin: SessionStartOrigin,
) -> Result<AndroidVpnStatus, String> {
    let mut prepared_relay = if state.can_try_relay(generation, &resolution.kind) {
        try_prepare_relay_spec(app, state, generation, stored, routing, resolution).await
    } else {
        None
    };

    // A prepared relay has passed egress verification, but its deadline still applies.
    let checked_at_ms = boottime_ms();
    if let Some((_, ref meta, lease, _, _, deadline)) = prepared_relay {
        if checked_at_ms >= deadline {
            state.set_pending_relay(generation, None);
            stop_relay_async(app, Some(meta.session_id.clone()), Some(lease)).await;
            prepared_relay = None;
        }
    }

    if !state.is_current(generation) {
        if let Some((_, ref meta, lease, _, _, _)) = prepared_relay {
            stop_relay_async(app, Some(meta.session_id.clone()), Some(lease)).await;
        }
        return current_status(app, state).await;
    }

    let verified_deadline_ms = prepared_relay
        .as_ref()
        .map(|(_, _, _, _, _, deadline)| *deadline);
    origin
        .require_verified_relay(&resolution.kind, verified_deadline_ms, checked_at_ms)
        .map_err(encode_connect_error)?;

    let (spec, active_lease_meta, start_intent, persisted_intent) = match prepared_relay {
        Some((patched_spec, meta, lease, epoch, attempt_id, _)) => {
            let sid = patched_spec.session_id.clone();
            let start_intent = vpn_plugin::RelayStartIntent {
                relay_required: true,
                lease: Some(lease),
                network_epoch: Some(epoch),
                generation: Some(generation),
                attempt_id,
            };
            let persisted_intent = persistence::RelaySessionIntent {
                version: 1,
                session_id: sid,
                relay_required: true,
                binding_id: Some(meta.binding_id.as_str().to_string()),
                attempt_id,
                generation: Some(generation),
                deadline_unix_secs: Some(meta.effective_expires_at),
                recovery_grant: stored
                    .subscription_url
                    .as_deref()
                    .filter(|_| state.can_try_relay(generation, &resolution.kind))
                    .map(|source| persistence::RelayRecoveryGrant {
                        subscription_url_hash: discovery::canonical_url_digest(source),
                        subscription_digest: proxy_core::relay::subscription_digest(
                            stored.content.as_bytes(),
                        ),
                        profile_identity: meta.profile_identity.clone(),
                        outbound_digest: meta.outbound_digest.clone(),
                        binding_id: meta.binding_id.clone(),
                        binding_digest: meta.binding_digest.clone(),
                        expires_at_unix_secs: meta.effective_expires_at,
                    }),
            };
            (patched_spec, Some(meta), start_intent, persisted_intent)
        }
        None => {
            let direct_spec = build_android_session_spec_for(
                &stored.content,
                stored.port,
                stored.selected_profile_tag.as_deref(),
                routing,
                resolution.target(),
            )?;
            let sid = direct_spec.session_id.clone();
            (
                direct_spec,
                None,
                vpn_plugin::RelayStartIntent::default(),
                persistence::RelaySessionIntent::direct(sid),
            )
        }
    };

    if !state.is_current(generation) {
        if let (Some(meta), Some(lease)) = (active_lease_meta, start_intent.lease) {
            stop_relay_async(app, Some(meta.session_id), Some(lease)).await;
        }
        return current_status(app, state).await;
    }

    let spec_path = match persistence::save_session_spec_with_intent(app, &spec, &persisted_intent)
    {
        Ok(path) => path.to_string_lossy().into_owned(),
        Err(error) => {
            if let (Some(meta), Some(lease)) = (active_lease_meta, start_intent.lease) {
                stop_relay_async(app, Some(meta.session_id), Some(lease)).await;
            }
            return Err(error);
        }
    };

    let start_app = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        vpn_plugin::start_vpn_with_relay(&start_app, &spec_path, start_intent)
    })
    .await
    .map_err(|error| error.to_string())?;
    match result {
        Ok(status) => {
            state.set_active_relay(generation, active_lease_meta);
            Ok(status)
        }
        Err(error) => {
            state.clear_active_relay();
            if let (Some(meta), Some(lease)) = (active_lease_meta, start_intent.lease) {
                stop_relay_async(app, Some(meta.session_id), Some(lease)).await;
            }
            Err(error)
        }
    }
}

pub(super) async fn stop_relay_public(
    app: &AppHandle,
    session_id: Option<String>,
    lease: Option<i64>,
) {
    stop_relay_async(app, session_id, lease).await;
}

/// Runs a single-candidate probe core for on-demand path comparison and returns
/// the raw `CandidateResult` for latency + bulk speed summarization.
pub(super) async fn probe_single_outbound<P, F>(
    app: &AppHandle,
    outbound: &Value,
    probe: P,
) -> Option<CandidateResult>
where
    P: FnOnce(ProbeEndpoint) -> F,
    F: std::future::Future<Output = Option<CandidateResult>>,
{
    let env = LiveEnv;
    let first_port = env.free_port_range(1).await?;
    let (user, pass) = env.random_auth();
    let candidate = Candidate {
        index: 0,
        overlay: ConnectOverlay::default(),
        origin: CandidateOrigin::Profile,
    };
    let config =
        build_probe_config(outbound, &[candidate], first_port, (&user, &pass), None).ok()?;
    let config_json = serde_json::to_string(&config).ok()?;
    let core = PluginProbeCore { app: app.clone() };
    if core.start(config_json).await.is_err() {
        let _ = core.stop().await;
        return None;
    }
    let endpoint = ProbeEndpoint {
        index: candidate.index,
        socks_port: first_port,
        user,
        pass,
    };
    let result = probe(endpoint).await;
    let _ = core.stop().await;
    result
}

async fn stop_relay_async(app: &AppHandle, session_id: Option<String>, lease: Option<i64>) {
    let stop_app = app.clone();
    let _ = tauri::async_runtime::spawn_blocking(move || {
        vpn_plugin::stop_relay(&stop_app, session_id, lease)
    })
    .await;
}

/// Runs a real loopback egress probe through `relay_outbound` (`apply_path` result) BEFORE
/// calling `startVpn` so only an egress-verified relay lease can become active.
pub(super) async fn verify_relay_outbound_egress<C, E, P, F>(
    core: &C,
    env: &E,
    relay_outbound: &Value,
    cancelled: &(dyn Fn() -> bool + Send + Sync),
    probe: P,
) -> bool
where
    C: ProbeCore,
    E: ProbeEnv,
    P: FnOnce(ProbeEndpoint) -> F,
    F: std::future::Future<Output = Option<CandidateResult>>,
{
    if cancelled() {
        return false;
    }
    let Some(first_port) = env.free_port_range(1).await else {
        log::warn!("[fracture] relay egress probe aborted: no free loopback port");
        return false;
    };
    let (user, pass) = env.random_auth();
    let candidate = Candidate {
        index: 0,
        overlay: ConnectOverlay::default(),
        origin: CandidateOrigin::Profile,
    };
    let Ok(config) = build_probe_config(
        relay_outbound,
        &[candidate],
        first_port,
        (&user, &pass),
        None,
    ) else {
        return false;
    };
    let Ok(config_json) = serde_json::to_string(&config) else {
        return false;
    };
    if cancelled() {
        return false;
    }
    if let Err(error) = core.start(config_json).await {
        log::warn!("[fracture] relay egress probe core did not start");
        if matches!(error, ProbeCoreError::Failed(_)) {
            let _ = core.stop().await;
        }
        return false;
    }
    if cancelled() {
        let _ = core.stop().await;
        return false;
    }

    let endpoint = ProbeEndpoint {
        index: candidate.index,
        socks_port: first_port,
        user,
        pass,
    };
    let result = probe(endpoint).await;
    let stopped = core.stop().await.is_ok();
    let current = !cancelled();
    let proven = result
        .as_ref()
        .is_some_and(|result| result.index == candidate.index && session_egress_proven(result));
    if !proven || !stopped || !current {
        let observations: Vec<_> = result
            .iter()
            .flat_map(|result| &result.targets)
            .map(|target| {
                (
                    target.status,
                    target.bytes,
                    target.elapsed_ms,
                    target.error_kind,
                )
            })
            .collect();
        log::warn!(
            "[fracture] relay egress unconfirmed (current={current}, core_stopped={stopped}, HTTP status/bytes/ms/error={observations:?})"
        );
    }
    stopped && current && proven
}

fn configure_relay_egress_budget(spec: &mut XraySessionSpec, provider: RelayProvider) {
    if provider == RelayProvider::TelemostSfu {
        spec.relay_egress_budget = Some(RelayEgressBudget {
            total_ms: TELEMOST_EGRESS_BUDGET_MS,
            per_target_ms: TELEMOST_PROBE_TARGET_BUDGET_MS,
        });
    }
}

fn relay_candidate_tags<'a>(
    selected: Option<&'a str>,
    profiles: &'a [ProfileDescriptor],
) -> Vec<Option<&'a str>> {
    if let Some(pinned) = selected.filter(|tag| !is_server_auto_profile_tag(tag)) {
        vec![Some(pinned)]
    } else if profiles.len() > 1 {
        profiles
            .iter()
            .filter(|profile| profile.supported && !is_server_auto_profile_tag(&profile.tag))
            .map(|profile| Some(profile.tag.as_str()))
            .collect()
    } else {
        vec![None]
    }
}

async fn try_prepare_relay_spec(
    app: &AppHandle,
    state: &ConnectState,
    generation: u64,
    stored: &StoredMobileSubscription,
    routing: &AndroidRouting,
    resolution: &Resolution,
) -> Option<(
    XraySessionSpec,
    ActiveRelayMetadata,
    i64,
    i64,
    Option<i64>,
    u64,
)> {
    let foundation = app.try_state::<MobileFoundationState>();
    let load_state = || {
        let snapshot = discovery::load_discovery_state(app)
            .inspect_err(|error| log::warn!("[fracture] loading relay state failed: {error}"))
            .ok()?;
        let committed = snapshot.subscription.as_ref()?;
        let source = stored.subscription_url.as_deref()?;
        if !discovery::subscription_uses_url(committed, source)
            || committed.content != stored.content
            || committed.selected_profile_tag != stored.selected_profile_tag
            || committed.port != stored.port
        {
            return None;
        }
        Some(snapshot)
    };
    let mut start_commit_token = foundation.as_ref().map(|state| state.commit_token());
    let mut discovery_state = load_state()?;
    if (now_unix() as i64) < discovery_state.relay_clock_floor_unix() {
        let foundation = foundation.as_ref()?;
        if !state.is_current(generation) {
            return None;
        }
        let reconnect::DiscoveryRefresh::Committed(token) =
            reconnect::refresh_discovery(app, foundation, start_commit_token?).await
        else {
            return None;
        };
        if !state.is_current(generation) || !foundation.commit_token_matches(&token) {
            return None;
        }
        start_commit_token = Some(token);
        discovery_state = load_state()?;
    }
    let now = now_unix() as i64;
    let manifest = discovery_state.usable_manifest_at(now)?;

    // A relay lease only applies to one concrete outbound, including when the user selects Auto.
    let candidate_tags = relay_candidate_tags(
        stored.selected_profile_tag.as_deref(),
        &stored.preview.capabilities.profiles,
    );

    let still_valid = || {
        state.is_current(generation)
            && start_commit_token.as_ref().is_none_or(|tok| {
                app.try_state::<MobileFoundationState>()
                    .is_some_and(|f| f.commit_token_matches(tok))
            })
    };

    for candidate_tag in candidate_tags {
        let Ok(template_spec) = build_android_session_spec_for(
            &stored.content,
            stored.port,
            candidate_tag,
            routing,
            resolution.target(),
        ) else {
            continue;
        };
        let Some((routed_tag, expected_identity, expected_digest, direct_outbound)) =
            discovery::plan::routed_outbound_fingerprint(
                &template_spec.config_json,
                candidate_tag,
                template_spec.active_outbound.as_deref(),
            )
        else {
            continue;
        };
        let planned = match discovery::plan::plan_mobile_relay(
            stored,
            Some(&expected_identity),
            Some(&expected_digest),
            Some(manifest),
            &TransportPolicy::Auto {
                ordered_binding_ids: Vec::new(),
            },
            now,
        ) {
            Ok(plan) => plan,
            Err(error) => {
                log::warn!("[fracture] relay path planning skipped: {error}");
                continue;
            }
        };

        for path in &planned.paths {
            let RelayPath::Relay { binding_id } = path else {
                continue;
            };
            if !still_valid() {
                state.set_pending_relay(generation, None);
                return None;
            }
            let Some(binding) = planned.binding_for(binding_id) else {
                continue;
            };
            let sampled_boot = boottime_ms();
            let wall_unix_ms = u64::try_from(
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .ok()?
                    .as_millis(),
            )
            .ok()?;
            let Some(lease_deadline_ms) = discovery::plan::binding_deadline_ms(
                binding,
                discovery_state.relay_clock_floor_unix(),
                wall_unix_ms,
                sampled_boot,
            ) else {
                continue;
            };

            // Allocate a dedicated session_id per relay prepare candidate so any failed/canceled
            // relay attempt never taints a subsequent attempt or Direct fallback.
            let Ok(candidate_spec) = build_android_session_spec_for(
                &stored.content,
                stored.port,
                Some(&routed_tag),
                routing,
                resolution.target(),
            ) else {
                continue;
            };
            let relay_session_id = candidate_spec.session_id.clone();
            let prepare_started_ms = boottime_ms();
            let prepare_deadline_ms = lease_deadline_ms.min(
                prepare_started_ms
                    .saturating_add(discovery::plan::prepare_budget_ms(binding.provider)),
            );
            let prepare_budget = prepare_deadline_ms.saturating_sub(prepare_started_ms);
            if prepare_budget == 0 {
                continue;
            }
            let (effective_binding, vk_call) =
                match crate::relay_auth::upgrade_mobile_vk_binding_if_needed(app, binding).await {
                    Ok(pair) => pair,
                    Err(error) => {
                        log::warn!(
                            "[fracture] mobile ICE signaling credential issuance failed: {error}"
                        );
                        continue;
                    }
                };
            let Ok(request_json) = discovery::plan::build_prepare_request_json(
                generation,
                &effective_binding,
                prepare_budget,
            ) else {
                if let Some(call) = vk_call {
                    crate::relay_auth::finish_vk_call_best_effort(call).await;
                }
                continue;
            };
            let mut meta = ActiveRelayMetadata {
                session_id: relay_session_id.clone(),
                binding_id: binding_id.clone(),
                provider: binding.provider,
                profile_identity: planned.fingerprint.profile_identity.clone(),
                outbound_digest: planned.fingerprint.outbound_digest.clone(),
                binding_digest: discovery::plan::binding_credentials_digest(binding),
                effective_expires_at: binding.expires_at.min(manifest.manifest.expires_at),
                attempt_id: None,
            };
            state.set_pending_relay(generation, Some(meta.clone()));

            let prep_app = app.clone();
            let prep_sid = relay_session_id.clone();
            let prepared = tauri::async_runtime::spawn_blocking(move || {
                vpn_plugin::prepare_relay(
                    &prep_app,
                    request_json,
                    prep_sid,
                    generation,
                    prepare_deadline_ms,
                    lease_deadline_ms,
                )
            })
            .await;

            let ready = match prepared {
                Ok(Ok(result)) => result,
                Ok(Err(RelayPrepareError::Unavailable(_))) => {
                    if let Some(call) = vk_call {
                        crate::relay_auth::finish_vk_call_best_effort(call).await;
                    }
                    state.set_pending_relay(generation, None);
                    return None;
                }
                Ok(Err(RelayPrepareError::Canceled(_))) => {
                    if let Some(call) = vk_call {
                        crate::relay_auth::finish_vk_call_best_effort(call).await;
                    }
                    state.set_pending_relay(generation, None);
                    stop_relay_async(app, Some(relay_session_id), None).await;
                    return None;
                }
                Ok(Err(error)) => {
                    if let Some(call) = vk_call {
                        crate::relay_auth::finish_vk_call_best_effort(call).await;
                    }
                    log::warn!("[fracture] relay prepare for binding skipped: {error}");
                    state.set_pending_relay(generation, None);
                    stop_relay_async(app, Some(relay_session_id), None).await;
                    continue;
                }
                Err(error) => {
                    if let Some(call) = vk_call {
                        crate::relay_auth::finish_vk_call_best_effort(call).await;
                    }
                    log::warn!("[fracture] relay prepare task failed: {error}");
                    state.set_pending_relay(generation, None);
                    stop_relay_async(app, Some(relay_session_id), None).await;
                    continue;
                }
            };
            state.replace_active_vk_call(vk_call);

            if !still_valid() || boottime_ms() >= lease_deadline_ms {
                state.set_pending_relay(generation, None);
                stop_relay_async(app, Some(relay_session_id), Some(ready.lease)).await;
                if !still_valid() {
                    return None;
                }
                continue;
            }

            let relay_handle = PreparedRelay {
                generation: u64::try_from(ready.generation).unwrap_or(generation),
                lease_id: ready.lease.to_string(),
                loopback_port: ready.loopback_port,
                physical_endpoints: ready.physical_endpoints.clone(),
            };
            let Ok(relay_outbound) = apply_path(
                &direct_outbound,
                &planned.fingerprint.profile_identity,
                path,
                Some(&relay_handle),
            ) else {
                state.set_pending_relay(generation, None);
                stop_relay_async(app, Some(relay_session_id), Some(ready.lease)).await;
                continue;
            };

            let prepare_ms = u32::try_from(boottime_ms().saturating_sub(prepare_started_ms)).ok();
            let probe_core = PluginProbeCore { app: app.clone() };
            let is_cancelled = || !still_valid() || boottime_ms() >= lease_deadline_ms;
            let provider = binding.provider;
            log::info!(
                "[fracture] relay prepared (provider={provider:?}, elapsed_ms={})",
                boottime_ms().saturating_sub(prepare_started_ms)
            );
            let measured_result = std::sync::Arc::new(Mutex::new(None));
            let measured_sink = std::sync::Arc::clone(&measured_result);
            let egress_ok = verify_relay_outbound_egress(
                &probe_core,
                &LiveEnv,
                &relay_outbound,
                &is_cancelled,
                |endpoint| async move {
                    let outcome = match provider {
                        RelayProvider::TelemostSfu => {
                            let remaining_ms = lease_deadline_ms.saturating_sub(boottime_ms());
                            let deadline = tokio::time::Instant::now()
                                + Duration::from_millis(
                                    remaining_ms.min(u64::from(TELEMOST_EGRESS_BUDGET_MS)),
                                );
                            Some(proxy_probe::run_serial_session_probe(&endpoint, deadline).await)
                        }
                        RelayProvider::VkTurn => proxy_probe::run_probe(
                            &[endpoint],
                            PROBE_TARGETS,
                            ProbeLimits::fast_path(),
                        )
                        .await
                        .pop(),
                    };
                    if let Ok(mut guard) = measured_sink.lock() {
                        *guard = outcome.clone();
                    }
                    outcome
                },
            )
            .await;
            if let Some(ref probe_res) = measured_result.lock().ok().and_then(|guard| guard.clone())
            {
                let measured_at = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .ok()
                    .and_then(|d| i64::try_from(d.as_millis()).ok())
                    .unwrap_or(0);
                super::paths::record_probe_result(
                    binding_id.as_str(),
                    probe_res,
                    prepare_ms,
                    measured_at,
                );
            }

            if !egress_ok || !still_valid() || boottime_ms() >= lease_deadline_ms {
                log::warn!(
                    "[fracture] relay Ready egress probe failed, expired, or canceled; releasing lease"
                );
                state.set_pending_relay(generation, None);
                stop_relay_async(app, Some(relay_session_id), Some(ready.lease)).await;
                if !still_valid() {
                    return None;
                }
                continue;
            }

            match discovery::plan::patch_session_spec_for_relay(
                candidate_spec,
                Some(&routed_tag),
                &planned.fingerprint.profile_identity,
                &planned.fingerprint.outbound_digest,
                path,
                Some(&relay_handle),
            ) {
                Ok(mut patched) => {
                    configure_relay_egress_budget(&mut patched, provider);
                    meta.attempt_id = ready.attempt_id;
                    return Some((
                        patched,
                        meta,
                        ready.lease,
                        ready.network_epoch,
                        ready.attempt_id,
                        lease_deadline_ms,
                    ));
                }
                Err(error) => {
                    log::warn!("[fracture] relay spec patch failed: {error}");
                    state.set_pending_relay(generation, None);
                    stop_relay_async(app, Some(relay_session_id), Some(ready.lease)).await;
                }
            }
        }
    }
    state.set_pending_relay(generation, None);
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relay_candidates_try_individual_members_when_panel_auto_is_selected() {
        let body = concat!(
            "vless://00000000-0000-4000-8000-000000000001@a.example.invalid:443?security=reality&pbk=abc&type=xhttp&mode=stream-up#A\n",
            "vless://00000000-0000-4000-8000-000000000002@b.example.invalid:443?security=reality&pbk=abc&type=xhttp&mode=stream-up#B",
        );
        let preview = crate::mobile::build_android_config_preview(
            body,
            10808,
            None,
            None,
            true,
            &AndroidRouting::default(),
        )
        .unwrap();
        let mut profiles = preview.capabilities.profiles;
        let mut auto = profiles[0].clone();
        auto.tag = "proxy-auto".to_string();
        profiles.push(auto);
        let (a, b) = (profiles[0].tag.as_str(), profiles[1].tag.as_str());

        let automatic = relay_candidate_tags(Some("proxy-auto"), &profiles);
        let pinned = relay_candidate_tags(Some(b), &profiles);

        assert_eq!(automatic, vec![Some(a), Some(b)]);
        assert_eq!(pinned, vec![Some(b)]);
    }

    #[test]
    fn profile_outbound_prefers_selected_then_active_then_first_proxy() {
        let config = serde_json::json!({
            "outbounds": [
                { "tag": "direct", "protocol": "freedom" },
                { "tag": "proxy-a", "protocol": "vless" },
                { "tag": "proxy-b", "protocol": "vless" },
            ]
        })
        .to_string();
        let pick = |preferred: &[Option<&str>]| {
            profile_outbound(&config, preferred).expect("proxy outbound")["tag"].clone()
        };
        assert_eq!(pick(&[]), "proxy-a");
        assert_eq!(pick(&[Some("proxy-b"), Some("proxy-a")]), "proxy-b");
        // A stale selection falls through to the next preference.
        assert_eq!(pick(&[Some("proxy-gone"), Some("proxy-b")]), "proxy-b");
        assert_eq!(pick(&[None, None]), "proxy-a");
        assert!(profile_outbound("{}", &[]).is_none());
    }

    fn exhausted_direct_probe() -> orchestrator::ResolutionKind {
        orchestrator::ResolutionKind::Exhausted(ProxyError::new(
            IpcErrorKind::ConnectProbeExhausted,
            "connect.probe_exhausted",
            "No connection method passed the reachability check",
        ))
    }

    #[test]
    fn relay_fallback_requires_explicit_consent_and_exhausted_direct_probe() {
        let state = ConnectState::default();
        let exhausted = exhausted_direct_probe();
        let unavailable = orchestrator::ResolutionKind::Unavailable(ProxyError::new(
            IpcErrorKind::ConnectProbeUnavailable,
            "connect.probe_unavailable",
            "The reachability check could not run",
        ));

        let omitted = state.begin_session(None);
        let omitted_allowed = state.can_try_relay(omitted, &exhausted);
        let denied = state.begin_session(Some(false));
        let denied_allowed = state.can_try_relay(denied, &exhausted);
        let opted_in = state.begin_session(Some(true));
        let exhausted_allowed = state.can_try_relay(opted_in, &exhausted);
        let unavailable_allowed = state.can_try_relay(opted_in, &unavailable);
        let healthy_allowed =
            state.can_try_relay(opted_in, &orchestrator::ResolutionKind::FastPath);
        let cancelled_allowed =
            state.can_try_relay(opted_in, &orchestrator::ResolutionKind::Cancelled);

        assert!(!omitted_allowed);
        assert!(!denied_allowed);
        assert!(exhausted_allowed);
        assert!(!unavailable_allowed);
        assert!(!healthy_allowed);
        assert!(!cancelled_allowed);
    }

    #[test]
    fn relay_consent_and_probe_failure_do_not_cross_generations() {
        let state = ConnectState::default();
        let exhausted = exhausted_direct_probe();
        let first = state.begin_session(Some(true));
        state.mark_reprobe_exhausted(first);

        let second = state.begin_session(None);
        let first_allowed = state.can_try_relay(first, &exhausted);
        let second_allowed = state.can_try_relay(second, &exhausted);
        let second_method = state.lock().method;
        let third = state.begin_session(Some(true));
        let stale_allowed_after_new_consent = state.can_try_relay(second, &exhausted);
        state.end_session();
        let disconnected_allowed = state.can_try_relay(third, &exhausted);

        assert!(!first_allowed);
        assert!(!second_allowed);
        assert!(second_method.is_none());
        assert!(!stale_allowed_after_new_consent);
        assert!(!disconnected_allowed);
    }

    #[test]
    fn explicit_relay_opt_out_returns_only_a_sanitized_exhausted_direct_error() {
        let state = ConnectState::default();
        let exhausted = orchestrator::ResolutionKind::Exhausted(ProxyError::with_debug(
            IpcErrorKind::ConnectProbeExhausted,
            "connect.probe_exhausted",
            "No connection method passed the reachability check",
            "private probe diagnostics",
        ));
        let opted_out = state.begin_session(Some(false));

        let rejection = state
            .direct_probe_rejection(opted_out, Some(false), &exhausted)
            .expect("an exhausted direct start with fallback disabled must reject");
        let payload: serde_json::Value = serde_json::from_str(&rejection).unwrap();

        assert_eq!(payload["kind"], "connect_probe_exhausted");
        assert_eq!(payload["code"], "connect.probe_exhausted");
        assert_eq!(
            payload["user_message"],
            "No connection method passed the reachability check"
        );
        assert!(payload.get("debug_context").is_none());
    }

    #[test]
    fn direct_probe_rejection_preserves_legacy_and_other_connection_outcomes() {
        use orchestrator::ResolutionKind;

        let state = ConnectState::default();
        let exhausted = exhausted_direct_probe();
        let unavailable = ResolutionKind::Unavailable(ProxyError::new(
            IpcErrorKind::ConnectProbeUnavailable,
            "connect.probe_unavailable",
            "The reachability check could not run",
        ));

        let legacy = state.begin_session(None);
        let legacy_rejection = state.direct_probe_rejection(legacy, None, &exhausted);
        let opted_in = state.begin_session(Some(true));
        let opted_in_rejection = state.direct_probe_rejection(opted_in, Some(true), &exhausted);
        let opted_out = state.begin_session(Some(false));
        let unavailable_rejection =
            state.direct_probe_rejection(opted_out, Some(false), &unavailable);
        let cancelled_rejection =
            state.direct_probe_rejection(opted_out, Some(false), &ResolutionKind::Cancelled);
        let healthy_rejection =
            state.direct_probe_rejection(opted_out, Some(false), &ResolutionKind::FastPath);
        state.end_session();
        let stale_rejection = state.direct_probe_rejection(opted_out, Some(false), &exhausted);

        assert!(legacy_rejection.is_none());
        assert!(opted_in_rejection.is_none());
        assert!(unavailable_rejection.is_none());
        assert!(cancelled_rejection.is_none());
        assert!(healthy_rejection.is_none());
        assert!(stale_rejection.is_none());
    }

    #[test]
    fn explicit_relay_retry_requires_live_egress_proof_after_direct_exhaustion() {
        let origin = SessionStartOrigin::User(Some(true));
        let exhausted = exhausted_direct_probe();
        let now_ms = 400;

        let missing = origin.require_verified_relay(&exhausted, None, now_ms);
        let expired = origin.require_verified_relay(&exhausted, Some(399), now_ms);
        let at_deadline = origin.require_verified_relay(&exhausted, Some(400), now_ms);
        let verified = origin.require_verified_relay(&exhausted, Some(401), now_ms);

        for result in [missing, expired, at_deadline] {
            let error = result.expect_err("an unproven or expired relay must prevent VPN start");
            let payload: serde_json::Value =
                serde_json::from_str(&encode_connect_error(error)).unwrap();
            assert_eq!(payload["kind"], "egress_unreachable");
            assert_eq!(payload["code"], "relay.egress_unverified");
            assert!(payload.get("debug_context").is_none());
        }
        assert!(verified.is_ok());
    }

    #[test]
    fn relay_egress_requirement_leaves_legacy_reconnect_and_direct_paths_unchanged() {
        let exhausted = exhausted_direct_probe();
        let unavailable = orchestrator::ResolutionKind::Unavailable(ProxyError::new(
            IpcErrorKind::ConnectProbeUnavailable,
            "connect.probe_unavailable",
            "The reachability check could not run",
        ));
        let opted_in = SessionStartOrigin::User(Some(true));

        let legacy = SessionStartOrigin::User(None).require_verified_relay(&exhausted, None, 400);
        let controlled =
            SessionStartOrigin::ControlledReconnect.require_verified_relay(&exhausted, None, 400);
        let healthy =
            opted_in.require_verified_relay(&orchestrator::ResolutionKind::FastPath, None, 400);
        let no_probe = opted_in.require_verified_relay(&unavailable, None, 400);
        let cancelled =
            opted_in.require_verified_relay(&orchestrator::ResolutionKind::Cancelled, None, 400);

        assert!(legacy.is_ok());
        assert!(controlled.is_ok());
        assert!(healthy.is_ok());
        assert!(no_probe.is_ok());
        assert!(cancelled.is_ok());
    }

    #[test]
    fn session_lifecycle_resets_counters_and_retires_watchdogs() {
        let state = ConnectState::default();
        let first = state.begin_session(None);
        state.lock().budget.record(1);
        assert!(state.is_current(first));

        let second = state.begin_session(None);
        assert!(!state.is_current(first));
        assert!(state.is_current(second));
        assert_eq!(state.lock().budget.used(), 0);

        state.end_session();
        assert!(!state.is_current(second));
        assert!(state.lock().method.is_none());
    }

    #[test]
    fn disconnect_cancels_an_inflight_connect_generation() {
        let state = ConnectState::default();
        let connect = state.begin_session(None);
        // Disconnect while the connect is probing or about to start the session.
        state.end_session();
        assert!(!state.is_current(connect));
        // A connect that was queued behind it takes a newer generation and is live again.
        let next = state.begin_session(None);
        assert!(state.is_current(next));
    }

    #[test]
    fn controlled_reconnect_reports_reconnecting_until_the_guard_drops() {
        let state = ConnectState::default();
        let generation = state.begin_session(None);
        let status = |s| AndroidVpnStatus {
            state: s,
            message: None,
            active_outbound: None,
            listening: false,
            seq: 1,
            session_id: None,
            connect_method: None,
        };
        {
            let _guard = state.reconnecting(generation);
            for transient in [
                AndroidVpnState::Disconnecting,
                AndroidVpnState::Disconnected,
            ] {
                assert_eq!(
                    state.decorate(status(transient)).state,
                    AndroidVpnState::Reconnecting
                );
            }
            // Terminal/error states are never masked.
            assert_eq!(
                state.decorate(status(AndroidVpnState::Revoked)).state,
                AndroidVpnState::Revoked
            );
        }
        assert_eq!(
            state.decorate(status(AndroidVpnState::Disconnected)).state,
            AndroidVpnState::Disconnected
        );
    }

    #[test]
    fn reconnecting_after_disconnect_does_not_stick_the_flag() {
        let state = ConnectState::default();
        let old = state.begin_session(None);
        state.end_session();
        let _guard = state.reconnecting(old);
        assert!(!state.lock().reconnecting);
        let status = AndroidVpnStatus {
            state: AndroidVpnState::Disconnected,
            message: None,
            active_outbound: None,
            listening: false,
            seq: 1,
            session_id: None,
            connect_method: None,
        };
        assert_eq!(state.decorate(status).state, AndroidVpnState::Disconnected);
    }

    #[test]
    fn stale_reconnect_guard_does_not_clear_a_newer_sessions_marker() {
        let state = ConnectState::default();
        let old = state.begin_session(None);
        let guard = state.reconnecting(old);
        let newer = state.begin_session(None);
        let _newer_guard = state.reconnecting(newer);
        drop(guard);
        assert!(state.lock().reconnecting);
    }

    #[test]
    fn decorate_fills_only_rust_owned_fields() {
        let state = ConnectState::default();
        let generation = state.begin_session(None);
        let status = AndroidVpnStatus {
            state: AndroidVpnState::Connected,
            message: None,
            active_outbound: None,
            listening: true,
            seq: 3,
            session_id: Some("1".into()),
            connect_method: None,
        };
        assert!(state.decorate(status.clone()).connect_method.is_none());
        state.set_probing_if_current(generation, true);
        let decorated = state.decorate(status);
        assert_eq!(decorated.seq, 3);
        assert!(decorated.connect_method.is_some_and(|m| m.probing));
    }

    #[test]
    fn reprobe_exhaustion_is_typed_and_cleared_by_the_next_resolution() {
        let state = ConnectState::default();
        let generation = state.begin_session(None);
        state.mark_reprobe_exhausted(generation);
        assert_eq!(
            state.lock().method.and_then(|m| m.error_kind),
            Some(IpcErrorKind::ConnectProbeExhausted)
        );

        let success = Resolution {
            overlay: ConnectOverlay::default(),
            identity: None,
            status: ConnectMethodStatus::default(),
            kind: orchestrator::ResolutionKind::FastPath,
            elapsed: Duration::ZERO,
        };
        state.apply_if_current(generation, &success);
        assert_eq!(state.lock().method.and_then(|m| m.error_kind), None);

        state.end_session();
        state.mark_reprobe_exhausted(generation);
        assert!(
            state.lock().method.is_none(),
            "stale generation writes nothing"
        );
    }

    #[test]
    fn stale_generation_neither_reports_probing_nor_publishes_a_method() {
        let state = ConnectState::default();
        let connect = state.begin_session(None);
        state.end_session();

        state.set_probing_if_current(connect, true);
        assert!(
            state.lock().method.is_none(),
            "no probing flag after Disconnect"
        );

        let resolution = Resolution {
            overlay: ConnectOverlay::default(),
            identity: None,
            status: ConnectMethodStatus {
                last_probe_unix: Some(7),
                ..Default::default()
            },
            kind: orchestrator::ResolutionKind::Cancelled,
            elapsed: Duration::ZERO,
        };
        state.apply_if_current(connect, &resolution);
        assert!(state.lock().method.is_none(), "no method after Disconnect");

        let live = state.begin_session(None);
        state.apply_if_current(live, &resolution);
        assert_eq!(state.lock().method.and_then(|m| m.last_probe_unix), Some(7));
    }

    #[tokio::test]
    async fn relay_egress_probe_accepts_bulk_proof_and_always_stops_core() {
        use std::sync::atomic::{AtomicBool, AtomicUsize};

        struct SpyCore {
            starts: AtomicUsize,
            stops: AtomicUsize,
        }
        impl ProbeCore for SpyCore {
            async fn start(&self, config_json: String) -> Result<(), ProbeCoreError> {
                assert!(config_json.contains("127.0.0.1"));
                self.starts.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
            async fn stop(&self) -> Result<(), ProbeCoreError> {
                self.stops.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
        }
        struct FixedEnv;
        impl ProbeEnv for FixedEnv {
            fn now_unix(&self) -> u64 {
                1_764_240_000
            }
            async fn free_port_range(&self, _: u8) -> Option<u16> {
                Some(31_000)
            }
            fn random_auth(&self) -> (String, String) {
                ("u".into(), "p".into())
            }
        }
        fn make_targets(ok: bool) -> Vec<proxy_core::xray::connect::TargetResult> {
            PROBE_TARGETS
                .iter()
                .filter(|target| !ok || target.min_bytes.is_some())
                .map(|t| proxy_core::xray::connect::TargetResult {
                    url: t.url.to_string(),
                    ok,
                    status: if ok { t.expect_status } else { None },
                    bytes: if ok { t.min_bytes.unwrap_or(0) } else { 0 },
                    elapsed_ms: 12,
                    transfer_ms: None,
                    error_kind: if ok {
                        None
                    } else {
                        Some(proxy_core::xray::connect::ProbeErrorKind::TlsFailed)
                    },
                })
                .collect()
        }
        async fn result(endpoint: ProbeEndpoint, ok: bool) -> Option<CandidateResult> {
            assert_eq!(endpoint.socks_port, 31_000);
            Some(CandidateResult {
                index: endpoint.index,
                targets: make_targets(ok),
            })
        }

        let outbound = serde_json::json!({
            "tag": "proxy",
            "protocol": "vless",
            "settings": { "vnext": [{ "address": "127.0.0.1", "port": 43210, "users": [{ "id": "11111111-2222-3333-4444-555555555555", "encryption": "none" }] }] },
            "streamSettings": { "network": "tcp", "security": "reality" }
        });

        let ok_core = SpyCore {
            starts: AtomicUsize::new(0),
            stops: AtomicUsize::new(0),
        };
        assert!(
            verify_relay_outbound_egress(&ok_core, &FixedEnv, &outbound, &|| false, |endpoint| {
                result(endpoint, true)
            },)
            .await
        );
        assert_eq!(ok_core.starts.load(Ordering::SeqCst), 1);
        assert_eq!(ok_core.stops.load(Ordering::SeqCst), 1);

        let fail_core = SpyCore {
            starts: AtomicUsize::new(0),
            stops: AtomicUsize::new(0),
        };
        assert!(
            !verify_relay_outbound_egress(
                &fail_core,
                &FixedEnv,
                &outbound,
                &|| false,
                |endpoint| result(endpoint, false),
            )
            .await
        );
        assert_eq!(fail_core.starts.load(Ordering::SeqCst), 1);
        assert_eq!(fail_core.stops.load(Ordering::SeqCst), 1);

        let cancel_flag = AtomicBool::new(false);
        let cancel_core = SpyCore {
            starts: AtomicUsize::new(0),
            stops: AtomicUsize::new(0),
        };
        assert!(
            !verify_relay_outbound_egress(
                &cancel_core,
                &FixedEnv,
                &outbound,
                &|| cancel_flag.load(Ordering::SeqCst),
                |endpoint| {
                    cancel_flag.store(true, Ordering::SeqCst);
                    result(endpoint, true)
                },
            )
            .await
        );
        assert_eq!(cancel_core.stops.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn pending_relay_metadata_is_visible_and_canceled_before_active_promotion() {
        let state = ConnectState::default();
        let gen1 = state.begin_session(None);
        let fp = proxy_core::relay::profile_fingerprint_from_link(
            "vless://11111111-1111-1111-1111-111111111111@a.example.invalid:443?type=tcp&security=reality&pbk=0000000000000000000000000000000000000000000&sni=a.example.invalid#Node",
        )
        .expect("fingerprint");
        let meta = ActiveRelayMetadata {
            session_id: "sid-pending".to_string(),
            binding_id: PublisherId::parse("vk-1").unwrap(),
            provider: RelayProvider::VkTurn,
            profile_identity: fp.profile_identity,
            outbound_digest: fp.outbound_digest,
            binding_digest: Digest256::parse("b".repeat(64)).unwrap(),
            effective_expires_at: 2_000,
            attempt_id: Some(1),
        };
        state.set_pending_relay(gen1, Some(meta.clone()));
        assert_eq!(state.active_or_pending_relay(), Some(meta));
        assert!(state.active_relay().is_none());

        state.end_session();
        assert!(!state.is_current(gen1));
        assert!(state.active_or_pending_relay().is_none());
    }
}
