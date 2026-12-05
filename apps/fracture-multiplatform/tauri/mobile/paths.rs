//! Mobile (Android) per-path telemetry store and Telemost / VK / Direct comparison.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use proxy_core::consts::service::TELEMOST_EGRESS_BUDGET_MS;
use proxy_core::relay::{apply_path, PreparedRelay, RelayPath, RelayProvider, TransportPolicy};
use proxy_core::telemetry::paths::{
    apply_probe_summary, recommend_transport_path, summarize_path_probe, PathAvailability,
    PathProbeState, PathProbeSummary, TransportPathKind, TransportPathMetrics,
    TransportPathsSnapshot,
};
use proxy_core::xray::connect::CandidateResult;
use tauri::AppHandle;

use super::connect::{probe_single_outbound, stop_relay_public, ActiveRelayMetadata};
use super::discovery::plan::{boottime_ms, plan_mobile_relay, routed_outbound_fingerprint};
use super::{
    build_android_session_spec_for, discovery, hydrate_stored_subscription, persistence,
    vpn_session_active, MobileFoundationState,
};
use crate::android::vpn_plugin::{self, RelayPrepareError};

pub const DIRECT_PATH_ID: &str = "direct";

static MOBILE_PATH_STORE: OnceLock<MobilePathStore> = OnceLock::new();
static MOBILE_COMPARE_LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();

#[derive(Debug, Clone)]
struct StoredMeasurement {
    prepare_ms: Option<u32>,
    summary: PathProbeSummary,
    measured_at: i64,
}

#[derive(Default)]
struct StoreInner {
    measurements: HashMap<String, StoredMeasurement>,
    last_compared_at: Option<i64>,
    comparing: bool,
}

struct MobilePathStore {
    inner: Mutex<StoreInner>,
}

impl MobilePathStore {
    fn new() -> Self {
        Self {
            inner: Mutex::new(StoreInner::default()),
        }
    }

    fn with_inner<R>(&self, f: impl FnOnce(&mut StoreInner) -> R) -> R {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut guard)
    }
}

fn store() -> &'static MobilePathStore {
    MOBILE_PATH_STORE.get_or_init(MobilePathStore::new)
}

fn compare_lock() -> &'static tokio::sync::Mutex<()> {
    MOBILE_COMPARE_LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

fn now_unix_secs() -> i64 {
    now_epoch_ms() / 1_000
}

#[allow(dead_code)]
pub fn clear_measurements() {
    store().with_inner(|inner| {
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
    store().with_inner(|inner| {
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
    store().with_inner(|inner| {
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

struct ComparingGuard;

impl Drop for ComparingGuard {
    fn drop(&mut self) {
        set_comparing(false);
    }
}

fn set_comparing(comparing: bool) {
    store().with_inner(|inner| {
        inner.comparing = comparing;
        if !comparing {
            inner.last_compared_at = Some(now_epoch_ms());
        }
    });
}

fn resolve_active_path(
    connected: bool,
    active_relay: Option<&ActiveRelayMetadata>,
) -> Option<(String, TransportPathKind)> {
    if !connected {
        return None;
    }
    match active_relay {
        Some(meta) => Some((
            meta.binding_id.as_str().to_string(),
            TransportPathKind::from(meta.provider),
        )),
        None => Some((DIRECT_PATH_ID.to_string(), TransportPathKind::Direct)),
    }
}

/// Builds the current configured/permitted path table for Android without side effects.
pub async fn get_transport_paths(
    app: &AppHandle,
    foundation: &MobileFoundationState,
    allow_relay_fallback: Option<bool>,
) -> Result<TransportPathsSnapshot, String> {
    let allow = match allow_relay_fallback {
        Some(value) => value,
        None => crate::relay_preferences::get_allow_relay_fallback(app.clone())
            .await
            .unwrap_or(false),
    };
    let connected = is_vpn_connected(app).await;
    let active_relay = foundation.connect.active_relay();
    build_mobile_snapshot(app, foundation, allow, connected, active_relay.as_ref())
}

fn build_mobile_snapshot(
    app: &AppHandle,
    foundation: &MobileFoundationState,
    allow_relay_fallback: bool,
    connected: bool,
    active_relay: Option<&ActiveRelayMetadata>,
) -> Result<TransportPathsSnapshot, String> {
    let stored = hydrate_stored_subscription(app, foundation)?;
    let routing = persistence::load_routing(app).unwrap_or_default();
    let now_unix = now_unix_secs();
    let active_path = resolve_active_path(connected, active_relay);
    let active_id = active_path.as_ref().map(|(id, _)| id.clone());
    let active_kind = active_path.as_ref().map(|(_, kind)| *kind);

    let mut relay_bindings = Vec::new();
    if let Some(ref stored_sub) = stored {
        if let Ok(discovery_state) = discovery::load_discovery_state(app) {
            if let Some(ref manifest) = discovery_state.manifest {
                if let Ok(spec) = build_android_session_spec_for(
                    &stored_sub.content,
                    stored_sub.port,
                    stored_sub.selected_profile_tag.as_deref(),
                    &routing,
                    None,
                ) {
                    if let Some((_, expected_identity, expected_digest, _)) =
                        routed_outbound_fingerprint(
                            &spec.config_json,
                            stored_sub.selected_profile_tag.as_deref(),
                            spec.active_outbound.as_deref(),
                        )
                    {
                        if let Ok(planned) = plan_mobile_relay(
                            stored_sub,
                            Some(&expected_identity),
                            Some(&expected_digest),
                            Some(manifest),
                            &TransportPolicy::Auto {
                                ordered_binding_ids: Vec::new(),
                            },
                            now_unix,
                        ) {
                            let mut seen = HashSet::new();
                            for path in &planned.paths {
                                if let RelayPath::Relay { binding_id } = path {
                                    if seen.insert(binding_id.as_str().to_string()) {
                                        if let Some(binding) = planned.binding_for(binding_id) {
                                            relay_bindings.push((
                                                binding.clone(),
                                                binding
                                                    .expires_at
                                                    .min(manifest.manifest.expires_at),
                                            ));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    Ok(store().with_inner(|inner| {
        let mut paths = Vec::new();
        let mut direct = TransportPathMetrics {
            id: DIRECT_PATH_ID.to_string(),
            kind: TransportPathKind::Direct,
            label: TransportPathKind::Direct.display_label().to_string(),
            availability: if stored.is_some() {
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
        if let Some(stored_m) = inner.measurements.get(DIRECT_PATH_ID) {
            apply_probe_summary(
                &mut direct,
                stored_m.summary.clone(),
                stored_m.prepare_ms,
                stored_m.measured_at,
            );
        }
        paths.push(direct);

        let registry = proxy_core::relay::ProviderRegistry::from_env();
        for (binding, effective_exp) in relay_bindings {
            let id = binding.binding_id.as_str().to_string();
            let kind = TransportPathKind::from(binding.provider);
            let availability = if !registry.is_binding_usable(&binding) {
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
                expires_at: Some(effective_exp),
                error_code: None,
            };
            if let Some(stored_m) = inner.measurements.get(&id) {
                apply_probe_summary(
                    &mut entry,
                    stored_m.summary.clone(),
                    stored_m.prepare_ms,
                    stored_m.measured_at,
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
    }))
}

/// Runs sequential latency + bulk speed probes across Direct and all permitted
/// configured VK / Telemost paths on Android (requires VPN to be disconnected
/// because libXray is single-instance in-process).
pub async fn compare_transport_paths(
    app: &AppHandle,
    foundation: &MobileFoundationState,
    allow_relay_fallback: Option<bool>,
) -> Result<TransportPathsSnapshot, String> {
    let _guard = compare_lock().lock().await;
    let allow = match allow_relay_fallback {
        Some(value) => value,
        None => crate::relay_preferences::get_allow_relay_fallback(app.clone())
            .await
            .unwrap_or(false),
    };

    if is_vpn_connected(app).await {
        return Err(
            "Отключите VPN перед сравнением путей на Android (ядро Xray работает в одном экземпляре)"
                .to_string(),
        );
    }

    let stored = hydrate_stored_subscription(app, foundation)?
        .ok_or_else(|| "Подписка не установлена".to_string())?;
    let routing = persistence::load_routing(app)?;
    let spec = build_android_session_spec_for(
        &stored.content,
        stored.port,
        stored.selected_profile_tag.as_deref(),
        &routing,
        None,
    )?;
    let Some((_, expected_identity, expected_digest, direct_outbound)) =
        routed_outbound_fingerprint(
            &spec.config_json,
            stored.selected_profile_tag.as_deref(),
            spec.active_outbound.as_deref(),
        )
    else {
        return Err("Не удалось определить активный профиль для сравнения".to_string());
    };

    set_comparing(true);
    let _comparing_guard = ComparingGuard;

    let direct_result = probe_single_outbound(app, &direct_outbound, |endpoint| async move {
        Some(proxy_probe::run_direct_benchmark_probe(&endpoint).await)
    })
    .await;
    match direct_result {
        Some(result) => record_probe_result(DIRECT_PATH_ID, &result, None, now_epoch_ms()),
        None => record_probe_failure(DIRECT_PATH_ID, "probe.unavailable", None, now_epoch_ms()),
    }

    if allow {
        if let Ok(discovery_state) = discovery::load_discovery_state(app) {
            if let Some(ref manifest) = discovery_state.manifest {
                let now_unix = now_unix_secs();
                if let Ok(planned) = plan_mobile_relay(
                    &stored,
                    Some(&expected_identity),
                    Some(&expected_digest),
                    Some(manifest),
                    &TransportPolicy::Auto {
                        ordered_binding_ids: Vec::new(),
                    },
                    now_unix,
                ) {
                    let clock_floor = discovery_state.relay_clock_floor_unix();
                    let mut seen = HashSet::new();
                    for path in &planned.paths {
                        let RelayPath::Relay { binding_id } = path else {
                            continue;
                        };
                        if !seen.insert(binding_id.as_str().to_string()) {
                            continue;
                        }
                        let Some(binding) = planned.binding_for(binding_id) else {
                            continue;
                        };
                        let wall_ms = u64::try_from(now_epoch_ms().max(0)).unwrap_or(0);
                        let sampled_boot = boottime_ms();
                        let Some(lease_deadline_ms) = super::discovery::plan::binding_deadline_ms(
                            binding,
                            clock_floor,
                            wall_ms,
                            sampled_boot,
                        ) else {
                            continue;
                        };
                        let prepare_started_ms = boottime_ms();
                        let prepare_deadline_ms =
                            lease_deadline_ms.min(prepare_started_ms.saturating_add(
                                super::discovery::plan::prepare_budget_ms(binding.provider),
                            ));
                        let prepare_budget = prepare_deadline_ms.saturating_sub(prepare_started_ms);
                        if prepare_budget == 0 {
                            continue;
                        }
                        let generation = u64::try_from(now_epoch_ms().max(1)).unwrap_or(1);
                        let (effective_binding, vk_call) =
                            match crate::relay_auth::upgrade_mobile_vk_binding_if_needed(
                                app, binding,
                            )
                            .await
                            {
                                Ok(pair) => pair,
                                Err(_) => {
                                    let prep = u32::try_from(
                                        boottime_ms().saturating_sub(prepare_started_ms),
                                    )
                                    .ok();
                                    record_probe_failure(
                                        binding_id.as_str(),
                                        "vk_auth.calls_failed",
                                        prep,
                                        now_epoch_ms(),
                                    );
                                    continue;
                                }
                            };
                        let Ok(request_json) = super::discovery::plan::build_prepare_request_json(
                            generation,
                            &effective_binding,
                            prepare_budget,
                        ) else {
                            if let Some(call) = vk_call {
                                crate::relay_auth::finish_vk_call_best_effort(call).await;
                            }
                            continue;
                        };
                        let probe_session_id = uuid::Uuid::new_v4().to_string();
                        let prep_app = app.clone();
                        let prep_sid = probe_session_id.clone();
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
                                record_probe_failure(
                                    binding_id.as_str(),
                                    "relay.unavailable_on_build",
                                    None,
                                    now_epoch_ms(),
                                );
                                continue;
                            }
                            _ => {
                                if let Some(call) = vk_call {
                                    crate::relay_auth::finish_vk_call_best_effort(call).await;
                                }
                                let prep =
                                    u32::try_from(boottime_ms().saturating_sub(prepare_started_ms))
                                        .ok();
                                record_probe_failure(
                                    binding_id.as_str(),
                                    "relay.prepare_failed",
                                    prep,
                                    now_epoch_ms(),
                                );
                                stop_relay_public(app, Some(probe_session_id), None).await;
                                continue;
                            }
                        };
                        let prepare_ms =
                            u32::try_from(boottime_ms().saturating_sub(prepare_started_ms)).ok();
                        let relay_handle = PreparedRelay {
                            generation,
                            lease_id: ready.lease.to_string(),
                            loopback_port: ready.loopback_port,
                            physical_endpoints: ready.physical_endpoints.clone(),
                        };
                        let provider = binding.provider;
                        match apply_path(
                            &direct_outbound,
                            &planned.fingerprint.profile_identity,
                            path,
                            Some(&relay_handle),
                        ) {
                            Ok(relay_outbound) => {
                                let result = probe_single_outbound(
                                    app,
                                    &relay_outbound,
                                    |endpoint| async move {
                                        let budget_ms = match provider {
                                            RelayProvider::TelemostSfu => {
                                                u64::from(TELEMOST_EGRESS_BUDGET_MS)
                                            }
                                            RelayProvider::VkTurn => 30_000,
                                        };
                                        let deadline = tokio::time::Instant::now()
                                            + Duration::from_millis(budget_ms);
                                        Some(
                                            proxy_probe::run_serial_benchmark_probe(
                                                &endpoint, deadline,
                                            )
                                            .await,
                                        )
                                    },
                                )
                                .await;
                                match result {
                                    Some(res) => record_probe_result(
                                        binding_id.as_str(),
                                        &res,
                                        prepare_ms,
                                        now_epoch_ms(),
                                    ),
                                    None => record_probe_failure(
                                        binding_id.as_str(),
                                        "probe.unavailable",
                                        prepare_ms,
                                        now_epoch_ms(),
                                    ),
                                }
                            }
                            Err(_) => record_probe_failure(
                                binding_id.as_str(),
                                "relay.patch_failed",
                                prepare_ms,
                                now_epoch_ms(),
                            ),
                        }
                        stop_relay_public(app, Some(probe_session_id), Some(ready.lease)).await;
                        if let Some(call) = vk_call {
                            crate::relay_auth::finish_vk_call_best_effort(call).await;
                        }
                    }
                }
            }
        }
    }

    set_comparing(false);
    build_mobile_snapshot(app, foundation, allow, false, None)
}

async fn is_vpn_connected(app: &AppHandle) -> bool {
    let app = app.clone();
    let status = tauri::async_runtime::spawn_blocking(move || vpn_plugin::get_vpn_status(&app))
        .await
        .ok()
        .and_then(Result::ok);
    status.is_some_and(|s| vpn_session_active(s.state))
}
