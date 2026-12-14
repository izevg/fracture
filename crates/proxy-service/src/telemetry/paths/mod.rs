//! Per-path transport telemetry store and Telemost / VK / Direct comparison runner.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use chrono::Utc;
use proxy_core::relay::{BindingV1, PreparedRelay, RelayPath, RelayProvider};
use proxy_core::telemetry::paths::{
    apply_probe_summary, recommend_transport_path, summarize_path_probe, PathAvailability,
    PathProbeState, PathProbeSummary, TransportPathKind, TransportPathMetrics,
    TransportPathsSnapshot,
};
use proxy_core::xray::connect::{
    build_probe_config, Candidate, CandidateOrigin, CandidateResult, ConnectOverlay,
};
use proxy_core::ConnectionMode;
use proxy_probe::ProbeEndpoint;
use serde_json::Value;
use tokio::net::TcpListener;
use tokio::time::Instant as TokioInstant;

use crate::runtime::engine::XrayEngine;
use crate::runtime::relay::{planning, probe, ActiveRelay, SessionKey};
use crate::state::InnerState;

pub const DIRECT_PATH_ID: &str = "direct";
const LISTEN_BUDGET: Duration = Duration::from_secs(5);

static PATH_STORE: OnceLock<PathMetricsStore> = OnceLock::new();
static COMPARE_LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();

#[derive(Debug, Clone)]
struct StoredMeasurement {
    prepare_ms: Option<u32>,
    summary: PathProbeSummary,
    measured_at: i64,
}

#[derive(Default)]
struct StoreInner {
    active_path: Option<(String, TransportPathKind)>,
    measurements: HashMap<String, StoredMeasurement>,
    last_compared_at: Option<i64>,
    comparing: bool,
}

pub struct PathMetricsStore {
    inner: Mutex<StoreInner>,
}

impl PathMetricsStore {
    fn new() -> Self {
        Self {
            inner: Mutex::new(StoreInner::default()),
        }
    }

    fn with_inner<R>(&self, f: impl FnOnce(&mut StoreInner) -> R) -> R {
        let mut guard = self.inner.lock().unwrap_or_else(|err| err.into_inner());
        f(&mut guard)
    }
}

pub fn global() -> &'static PathMetricsStore {
    PATH_STORE.get_or_init(PathMetricsStore::new)
}

fn compare_lock() -> &'static tokio::sync::Mutex<()> {
    COMPARE_LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

pub fn set_active_path(active: Option<(String, TransportPathKind)>) {
    global().with_inner(|inner| {
        inner.active_path = active;
    });
}

pub fn clear_measurements() {
    global().with_inner(|inner| {
        inner.measurements.clear();
        inner.last_compared_at = None;
    });
}

pub fn record_probe_result(
    id: &str,
    result: &CandidateResult,
    prepare_ms: Option<u32>,
    measured_at: i64,
) {
    let summary = summarize_path_probe(result);
    global().with_inner(|inner| {
        inner.measurements.insert(
            id.to_string(),
            StoredMeasurement {
                prepare_ms,
                summary,
                measured_at,
            },
        );
    });
}

pub fn record_probe_failure(id: &str, error_code: &str, prepare_ms: Option<u32>, measured_at: i64) {
    let summary = PathProbeSummary {
        state: PathProbeState::Failed,
        ping_ms: None,
        download_bps: None,
        bulk_bytes: None,
        bulk_elapsed_ms: None,
        targets_ok: 0,
        targets_total: 0,
        error_code: Some(error_code.to_string()),
    };
    global().with_inner(|inner| {
        inner.measurements.insert(
            id.to_string(),
            StoredMeasurement {
                prepare_ms,
                summary,
                measured_at,
            },
        );
    });
}

fn set_comparing(comparing: bool) {
    global().with_inner(|inner| {
        inner.comparing = comparing;
        if !comparing {
            inner.last_compared_at = Some(Utc::now().timestamp_millis());
        }
    });
}

/// Pure snapshot builder from actor state + stored probe measurements.
pub fn build_snapshot(
    state: &InnerState,
    allow_relay_fallback: bool,
    relay_executable_available: bool,
    now_unix: i64,
) -> TransportPathsSnapshot {
    let has_subscription = state.config.subscription_source.is_some()
        || state.subscription_cache.is_some()
        || state.xray_config_path.exists();
    let relay_candidates = planning::candidates(state, now_unix);
    let relay_mode_supported =
        relay_executable_available && state.config.connection_mode == ConnectionMode::Proxy;

    global().with_inner(|inner| {
        let mut paths = Vec::new();
        let active_id = inner.active_path.as_ref().map(|(id, _)| id.clone());
        let active_kind = inner.active_path.as_ref().map(|(_, kind)| *kind);

        let mut direct = TransportPathMetrics {
            id: DIRECT_PATH_ID.to_string(),
            kind: TransportPathKind::Direct,
            label: TransportPathKind::Direct.display_label().to_string(),
            availability: if has_subscription {
                PathAvailability::Ready
            } else {
                PathAvailability::NotConfigured
            },
            active: active_id.as_deref() == Some(DIRECT_PATH_ID),
            state: PathProbeState::Untested,
            prepare_ms: None,
            ping_ms: None,
            download_bps: None,
            bulk_bytes: None,
            bulk_elapsed_ms: None,
            targets_ok: 0,
            targets_total: 0,
            measured_at: None,
            expires_at: None,
            error_code: None,
        };
        if let Some(stored) = inner.measurements.get(DIRECT_PATH_ID) {
            apply_probe_summary(
                &mut direct,
                stored.summary.clone(),
                stored.prepare_ms,
                stored.measured_at,
            );
        }
        paths.push(direct);

        let registry = proxy_core::relay::ProviderRegistry::from_env();
        let mut seen = HashSet::new();
        for candidate in relay_candidates {
            let id = candidate.binding.binding_id.as_str().to_string();
            if !seen.insert(id.clone()) {
                continue;
            }
            let kind = TransportPathKind::from(candidate.binding.provider);
            let availability =
                if !relay_mode_supported || !registry.is_binding_usable(&candidate.binding) {
                    PathAvailability::UnsupportedOnPlatform
                } else if !allow_relay_fallback {
                    PathAvailability::ConsentRequired
                } else {
                    PathAvailability::Ready
                };
            let mut entry = TransportPathMetrics {
                id: id.clone(),
                kind,
                label: kind.display_label().to_string(),
                availability,
                active: active_id.as_deref() == Some(id.as_str()),
                state: PathProbeState::Untested,
                prepare_ms: None,
                ping_ms: None,
                download_bps: None,
                bulk_bytes: None,
                bulk_elapsed_ms: None,
                targets_ok: 0,
                targets_total: 0,
                measured_at: None,
                expires_at: Some(candidate.binding.expires_at),
                error_code: None,
            };
            if let Some(stored) = inner.measurements.get(&id) {
                apply_probe_summary(
                    &mut entry,
                    stored.summary.clone(),
                    stored.prepare_ms,
                    stored.measured_at,
                );
            }
            paths.push(entry);
        }

        let recommended_path_id = recommend_transport_path(&paths);
        TransportPathsSnapshot {
            relay_fallback_allowed: allow_relay_fallback,
            active_path_id: active_id,
            active_kind,
            comparing: inner.comparing,
            last_compared_at: inner.last_compared_at,
            recommended_path_id,
            paths,
        }
    })
}

/// Self-contained plan extracted quickly from the actor so comparison I/O runs
/// without blocking the service command actor.
pub struct ComparisonPlan {
    pub xray_bin: PathBuf,
    pub local_port: u16,
    pub listening: bool,
    pub active_path: Option<(String, TransportPathKind)>,
    pub direct_outbound: Option<Value>,
    pub relay_executable: Option<PathBuf>,
    pub relay_candidates: Vec<RelayCompareTarget>,
    pub vk_auth_token: Option<zeroize::Zeroizing<String>>,
}

pub struct RelayCompareTarget {
    pub id: String,
    pub binding: BindingV1,
    pub outbound: Value,
    pub identity: proxy_core::xray::connect::ProfileIdentity,
}

/// Extracts a comparison plan for all Ready configured & permitted paths.
pub fn extract_comparison_plan(
    state: &InnerState,
    listening: bool,
    allow_relay_fallback: bool,
    relay_executable: Option<PathBuf>,
    now_unix: i64,
) -> ComparisonPlan {
    let direct_outbound = read_selected_proxy_outbound(
        &state.xray_config_path,
        state.config.selected_profile_tag.as_deref(),
    );
    let active_path = global().with_inner(|inner| inner.active_path.clone());
    let relay_mode_supported =
        relay_executable.is_some() && state.config.connection_mode == ConnectionMode::Proxy;

    let registry = proxy_core::relay::ProviderRegistry::from_env();
    let mut relay_candidates = Vec::new();
    if allow_relay_fallback && relay_mode_supported {
        let mut seen = HashSet::new();
        for candidate in planning::candidates(state, now_unix) {
            if !registry.is_binding_usable(&candidate.binding) {
                continue;
            }
            let id = candidate.binding.binding_id.as_str().to_string();
            if !seen.insert(id.clone()) {
                continue;
            }
            if let Some((outbound, identity)) = candidate.direct_outbound_for_probe(state) {
                relay_candidates.push(RelayCompareTarget {
                    id,
                    binding: candidate.binding,
                    outbound,
                    identity,
                });
            }
        }
    }

    ComparisonPlan {
        xray_bin: state.xray_engine.xray_bin().to_path_buf(),
        local_port: state.config.local_port,
        listening,
        active_path,
        direct_outbound,
        relay_executable,
        relay_candidates,
        vk_auth_token: None,
    }
}

struct ComparingGuard;

impl Drop for ComparingGuard {
    fn drop(&mut self) {
        set_comparing(false);
    }
}

/// Runs sequential latency + bulk speed probes for Direct and each permitted
/// configured VK / Telemost path, recording results into [`PathMetricsStore`].
pub async fn run_comparison(plan: ComparisonPlan) {
    let _guard = compare_lock().lock().await;
    set_comparing(true);
    let _comparing_guard = ComparingGuard;

    // 1. Direct path
    let active_is_direct = plan.listening
        && plan
            .active_path
            .as_ref()
            .is_some_and(|(id, _)| id == DIRECT_PATH_ID);

    if active_is_direct {
        let endpoint = ProbeEndpoint::open(0, plan.local_port);
        let result = proxy_probe::run_direct_benchmark_probe(&endpoint).await;
        record_probe_result(DIRECT_PATH_ID, &result, None, Utc::now().timestamp_millis());
    } else if let Some(outbound) = plan.direct_outbound.as_ref() {
        match probe_outbound_ephemeral(&plan.xray_bin, outbound, None).await {
            Ok(result) => {
                record_probe_result(DIRECT_PATH_ID, &result, None, Utc::now().timestamp_millis())
            }
            Err(code) => {
                record_probe_failure(DIRECT_PATH_ID, code, None, Utc::now().timestamp_millis())
            }
        }
    }

    // 2. Permitted configured relay paths (dispatched via ProviderRegistry + BindingPreparer)
    let registry = proxy_core::relay::ProviderRegistry::from_env();
    if let Some(executable) = plan.relay_executable.as_ref() {
        let mut session_gen = Utc::now().timestamp().max(1);
        for target in plan.relay_candidates {
            let active_same_relay = plan.listening
                && plan
                    .active_path
                    .as_ref()
                    .is_some_and(|(id, _)| id == &target.id);

            if active_same_relay {
                let endpoint = ProbeEndpoint::open(0, plan.local_port);
                let result = probe_endpoint_for_provider(&endpoint, target.binding.provider).await;
                record_probe_result(&target.id, &result, None, Utc::now().timestamp_millis());
                continue;
            }

            session_gen = session_gen.saturating_add(1);
            let budget =
                Duration::from_secs(registry.timing(target.binding.provider).connect_budget_secs);
            let deadline = TokioInstant::now() + budget;
            let started = Instant::now();
            let key = SessionKey {
                generation: session_gen,
                network_epoch: 0,
            };
            let proxy_core::relay::PreparedBinding {
                binding: effective_binding,
                resource,
            } = match crate::relay_auth::prepare_binding(
                &target.binding,
                plan.vk_auth_token.as_deref().map(String::as_str),
            )
            .await
            {
                Ok(pb) => pb,
                Err(error) => {
                    let prep = u32::try_from(started.elapsed().as_millis()).ok();
                    record_probe_failure(
                        &target.id,
                        &error.code,
                        prep,
                        Utc::now().timestamp_millis(),
                    );
                    continue;
                }
            };
            let relay =
                match ActiveRelay::prepare(executable, &effective_binding, key, deadline).await {
                    Ok(relay) => relay,
                    Err(_) => {
                        crate::relay_auth::release_session_resource(resource).await;
                        let prep = u32::try_from(started.elapsed().as_millis()).ok();
                        record_probe_failure(
                            &target.id,
                            "relay.prepare_failed",
                            prep,
                            Utc::now().timestamp_millis(),
                        );
                        continue;
                    }
                };
            let prepare_ms = u32::try_from(started.elapsed().as_millis()).ok();
            let prepared = PreparedRelay {
                generation: session_gen as u64,
                lease_id: relay.lease_id().to_string(),
                loopback_port: relay.loopback_addr().port(),
                physical_endpoints: Vec::new(),
            };
            let patched = match proxy_core::relay::apply_path(
                &target.outbound,
                &target.identity,
                &RelayPath::Relay {
                    binding_id: target.binding.binding_id.clone(),
                },
                Some(&prepared),
            ) {
                Ok(outbound) => outbound,
                Err(_) => {
                    let _ = relay.stop().await;
                    crate::relay_auth::release_session_resource(resource).await;
                    record_probe_failure(
                        &target.id,
                        "relay.patch_failed",
                        prepare_ms,
                        Utc::now().timestamp_millis(),
                    );
                    continue;
                }
            };

            match probe_outbound_ephemeral(&plan.xray_bin, &patched, Some(target.binding.provider))
                .await
            {
                Ok(result) => record_probe_result(
                    &target.id,
                    &result,
                    prepare_ms,
                    Utc::now().timestamp_millis(),
                ),
                Err(code) => record_probe_failure(
                    &target.id,
                    code,
                    prepare_ms,
                    Utc::now().timestamp_millis(),
                ),
            }
            let _ = relay.stop().await;
            crate::relay_auth::release_session_resource(resource).await;
        }
    }

    // `_comparing_guard` clears comparing on normal return, cancellation, or panic.
}

async fn probe_endpoint_for_provider(
    endpoint: &ProbeEndpoint,
    provider: RelayProvider,
) -> CandidateResult {
    let timing = proxy_core::relay::ProviderRegistry::from_env().timing(provider);
    let deadline = TokioInstant::now() + Duration::from_secs(timing.connect_budget_secs);
    proxy_probe::run_serial_benchmark_probe(endpoint, deadline).await
}

async fn probe_outbound_ephemeral(
    xray_bin: &std::path::Path,
    outbound: &Value,
    provider: Option<RelayProvider>,
) -> Result<CandidateResult, &'static str> {
    let listener = TcpListener::bind((proxy_core::consts::net::LOOPBACK_HOST, 0))
        .await
        .map_err(|_| "probe.port_unavailable")?;
    let port = listener
        .local_addr()
        .map_err(|_| "probe.port_unavailable")?
        .port();
    drop(listener);

    let user = uuid::Uuid::new_v4().simple().to_string();
    let pass = uuid::Uuid::new_v4().simple().to_string();
    let candidate = Candidate {
        index: 0,
        overlay: ConnectOverlay::default(),
        origin: CandidateOrigin::Profile,
    };
    let config = build_probe_config(outbound, &[candidate], port, (&user, &pass), None)
        .map_err(|_| "probe.config_build_failed")?;
    let bytes = serde_json::to_vec(&config).map_err(|_| "probe.config_serialize_failed")?;

    let bin = xray_bin.to_path_buf();
    let mut engine = tokio::task::spawn_blocking(move || XrayEngine::new(bin, PathBuf::new()))
        .await
        .map_err(|_| "probe.engine_worker_failed")?;
    engine
        .start_inline(&bytes)
        .await
        .map_err(|_| "probe.engine_start_failed")?;

    let listen_deadline = TokioInstant::now() + LISTEN_BUDGET;
    let listening =
        tokio::time::timeout_at(listen_deadline, probe::wait_for_listener(&engine, port))
            .await
            .unwrap_or(false);
    if !listening {
        let _ = engine.stop().await;
        return Err("probe.engine_not_listening");
    }

    let endpoint = ProbeEndpoint {
        index: 0,
        socks_port: port,
        user,
        pass,
    };
    let result = match provider {
        Some(provider) => probe_endpoint_for_provider(&endpoint, provider).await,
        None => proxy_probe::run_direct_benchmark_probe(&endpoint).await,
    };
    let _ = engine.stop().await;
    Ok(result)
}

fn read_selected_proxy_outbound(
    config_path: &std::path::Path,
    preferred_tag: Option<&str>,
) -> Option<Value> {
    let raw = std::fs::read_to_string(config_path).ok()?;
    let parsed: Value = serde_json::from_str(&raw).ok()?;
    let outbounds = parsed.get("outbounds")?.as_array()?;
    let is_proxy = |o: &Value| {
        o.get("tag")
            .and_then(Value::as_str)
            .is_some_and(|tag| tag.starts_with(proxy_core::protocol::vless::PROXY_SELECTOR))
    };
    if let Some(tag) = preferred_tag {
        if let Some(found) = outbounds
            .iter()
            .find(|o| is_proxy(o) && o.get("tag").and_then(Value::as_str) == Some(tag))
        {
            return Some(found.clone());
        }
    }
    outbounds.iter().find(|o| is_proxy(o)).cloned()
}

/// IPC handler for `IpcCommand::GetTransportPaths`.
pub async fn handle_get_transport_paths(
    handle: &crate::actor::ServiceHandle,
    allow_relay_fallback: Option<bool>,
) -> Vec<proxy_core::IpcResponse> {
    let allow = allow_relay_fallback.unwrap_or(false);
    let relay_available = crate::actor::relay_executable_available().await;
    let now_unix = Utc::now().timestamp();
    let snapshot = handle
        .with_state(move |state| build_snapshot(state, allow, relay_available, now_unix))
        .await;
    vec![proxy_core::IpcResponse::TransportPaths { snapshot }]
}

/// IPC handler for `IpcCommand::CompareTransportPaths`.
/// Extracts a comparison plan from the actor in <1ms, executes probes off-actor,
/// and returns the updated snapshot.
pub async fn handle_compare_transport_paths(
    handle: &crate::actor::ServiceHandle,
    allow_relay_fallback: Option<bool>,
) -> Vec<proxy_core::IpcResponse> {
    let allow = allow_relay_fallback.unwrap_or(false);
    let listening = handle.status().engine.listening;
    let relay_exe = crate::actor::desktop_relay_executable().await;
    let relay_available = relay_exe.is_some();
    let now_unix = Utc::now().timestamp();
    let mut plan = handle
        .with_state(move |state| {
            extract_comparison_plan(state, listening, allow, relay_exe, now_unix)
        })
        .await;
    plan.vk_auth_token = handle.vk_auth_token();
    run_comparison(plan).await;
    let after_unix = Utc::now().timestamp();
    let snapshot = handle
        .with_state(move |state| build_snapshot(state, allow, relay_available, after_unix))
        .await;
    vec![proxy_core::IpcResponse::TransportPaths { snapshot }]
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::Duration;

    use crate::actor::{
        desktop_relay_executable, set_test_relay_resolver, TEST_RELAY_RESOLVER_LOCK,
    };

    #[tokio::test(flavor = "current_thread")]
    async fn slow_telemetry_relay_lookup_does_not_stall_current_thread_executor() {
        let _guard = TEST_RELAY_RESOLVER_LOCK.lock().await;
        let (started_tx, started_rx) = tokio::sync::oneshot::channel::<()>();
        let (release_tx, release_rx) = std::sync::mpsc::sync_channel::<()>(1);
        let expected = PathBuf::from("/usr/lib/fracture/fracture-relay");
        let returned = expected.clone();
        let _resolver_guard = set_test_relay_resolver(move || {
            let _ = started_tx.send(());
            release_rx
                .recv_timeout(Duration::from_millis(200))
                .ok()
                .map(|()| returned)
        });

        let lookup = tokio::spawn(desktop_relay_executable());
        let release = tokio::spawn(async move {
            let started = tokio::time::timeout(Duration::from_millis(200), started_rx)
                .await
                .is_ok_and(|res| res.is_ok());
            let _ = release_tx.send(());
            started
        });
        let (resolved, started) = tokio::time::timeout(Duration::from_millis(500), async {
            tokio::join!(lookup, release)
        })
        .await
        .expect("lookup and independent task must complete within 500ms");

        assert!(started.expect("independent task joins"));
        assert_eq!(resolved.expect("lookup task joins"), Some(expected));
    }

    #[tokio::test]
    async fn cold_telemetry_relay_lookup_reflects_sidecar_installed_later() {
        let _guard = TEST_RELAY_RESOLVER_LOCK.lock().await;
        let dir = tempfile::tempdir().expect("tempdir");
        let relay_path = dir.path().join("fracture-relay");
        let check_before = relay_path.clone();
        let check_after = relay_path.clone();

        let _g1 = set_test_relay_resolver(move || check_before.is_file().then_some(check_before));
        let before = desktop_relay_executable().await;
        drop(_g1);
        std::fs::write(&relay_path, b"relay-binary").expect("write relay placeholder");
        let _g2 = set_test_relay_resolver(move || check_after.is_file().then_some(check_after));
        let after = desktop_relay_executable().await;

        assert_eq!(before, None);
        assert_eq!(after, Some(relay_path));
    }
}
