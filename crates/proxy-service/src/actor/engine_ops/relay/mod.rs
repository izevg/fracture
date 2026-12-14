use std::path::PathBuf;
use std::time::Duration;

use proxy_core::{
    consts::service::RELAY_CONNECT_BUDGET_MS,
    relay::{
        PreparedRelay, ProviderRegistry, ProviderTimingPolicy, RelayProvider, SessionResource,
    },
};
use proxy_core::{IpcErrorKind, ProxyError};
use tokio::time::{timeout_at, Instant};

use crate::actor::{ServiceActor, LISTEN_BUDGET};
use crate::error::engine_error;
use crate::runtime::relay::{planning, probe, ActiveRelay, FailureKind, SessionKey, SidecarError};
use crate::subscription::fetch::cancelled_error;

const RELAY_CONNECT_BUDGET: Duration = Duration::from_millis(RELAY_CONNECT_BUDGET_MS);

pub(in crate::actor) struct RelaySession {
    relay: ActiveRelay,
    resource: Option<Box<dyn SessionResource>>,
    pub(in crate::actor) tag: String,
    pub(in crate::actor) binding_id: String,
    pub(in crate::actor) provider: RelayProvider,
    revision: u64,
}

impl RelaySession {
    pub(in crate::actor) async fn wait_for_loss(session: Option<&mut Self>) -> SidecarError {
        match session {
            Some(session) => session.relay.wait_for_loss().await,
            None => std::future::pending().await,
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux", test))]
use std::path::Path;

#[cfg(any(target_os = "linux", test))]
const LINUX_TRUSTED_RELAY_DIRS: &[&str] = &[
    "/usr/lib/fracture",
    "/usr/libexec/fracture",
    "/usr/bin",
    "/usr/local/bin",
    "/usr/local/lib/fracture",
    "/usr/local/libexec/fracture",
    "/opt/fracture",
    "/opt/fracture/bin",
];

#[cfg(target_os = "macos")]
pub(crate) fn relay_executable() -> Option<PathBuf> {
    relay_executable_for_macos_service(&std::env::current_exe().ok()?)
}

#[cfg(target_os = "windows")]
pub(crate) fn relay_executable() -> Option<PathBuf> {
    relay_executable_for_windows_service(&std::env::current_exe().ok()?)
        .filter(|path| path.is_file())
}

#[cfg(target_os = "linux")]
pub(crate) fn relay_executable() -> Option<PathBuf> {
    relay_executable_for_linux_service(&std::env::current_exe().ok()?).filter(|path| path.is_file())
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub(crate) fn relay_executable() -> Option<PathBuf> {
    None
}

#[cfg(any(target_os = "macos", test))]
fn relay_executable_for_macos_service(executable: &Path) -> Option<PathBuf> {
    use proxy_core::consts::service::{MACOS_UNSIGNED_RELAY_PATH, MACOS_UNSIGNED_SERVICE_PATH};

    if executable == Path::new(MACOS_UNSIGNED_SERVICE_PATH) {
        return Some(PathBuf::from(MACOS_UNSIGNED_RELAY_PATH));
    }

    // SMAppService runs the daemon next to the relay in Contents/Resources.
    let resources = executable.parent()?;
    let contents = resources.parent()?;
    let app = contents.parent()?;
    if resources.file_name()? != "Resources"
        || contents.file_name()? != "Contents"
        || app.extension()? != "app"
    {
        return None;
    }
    Some(resources.join("fracture-relay"))
}

#[cfg(any(target_os = "windows", test))]
fn is_trusted_windows_dir(parent: &str) -> bool {
    let stripped = parent.strip_prefix(r"\\?\").unwrap_or(parent);
    let bytes = stripped.as_bytes();
    if bytes.len() < 4
        || !bytes[0].is_ascii_alphabetic()
        || bytes[1] != b':'
        || !matches!(bytes[2], b'\\' | b'/')
    {
        return false;
    }
    let rest = &stripped[3..];
    !rest.is_empty() && !rest.split(['\\', '/']).any(|segment| segment == "..")
}

#[cfg(any(target_os = "windows", test))]
fn relay_executable_for_windows_service(executable: &Path) -> Option<PathBuf> {
    let raw = executable.to_str()?;
    let (parent, file_name) = raw.rsplit_once(['\\', '/'])?;
    if !file_name.eq_ignore_ascii_case("fracture-service.exe") || !is_trusted_windows_dir(parent) {
        return None;
    }
    let sep = if raw.contains('\\') { '\\' } else { '/' };
    Some(PathBuf::from(format!("{parent}{sep}fracture-relay.exe")))
}

#[cfg(any(target_os = "linux", test))]
fn relay_executable_for_linux_service(executable: &Path) -> Option<PathBuf> {
    if executable.file_name()?.to_str()? != "fracture-service" {
        return None;
    }
    let parent = executable.parent()?;
    if !parent
        .to_str()
        .is_some_and(|dir| LINUX_TRUSTED_RELAY_DIRS.contains(&dir))
    {
        return None;
    }
    Some(parent.join("fracture-relay"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CandidateDeadlines {
    candidate_deadline: Instant,
    prepare_deadline: Instant,
    egress_probe_timeout: Duration,
}

fn plan_candidate_deadlines(
    now: Instant,
    global_deadline: Instant,
    timing: ProviderTimingPolicy,
    remaining_candidates: usize,
) -> Option<CandidateDeadlines> {
    if remaining_candidates == 0 || now >= global_deadline {
        return None;
    }
    let remaining_global = global_deadline.saturating_duration_since(now);
    if remaining_global.is_zero() {
        return None;
    }
    let divisor = u32::try_from(remaining_candidates).unwrap_or(u32::MAX);
    let fair_share = remaining_global / divisor;
    let provider_budget = Duration::from_secs(timing.connect_budget_secs);
    let candidate_budget = remaining_global.min(provider_budget).min(fair_share);
    if candidate_budget.is_zero() {
        return None;
    }

    let egress_probe_timeout = Duration::from_millis(timing.egress_probe_timeout_ms);
    let reserved_egress = egress_probe_timeout.min(candidate_budget / 2);
    let max_prepare = candidate_budget.saturating_sub(reserved_egress);
    let prepare_budget = Duration::from_millis(timing.prepare_budget_ms).min(max_prepare);

    Some(CandidateDeadlines {
        candidate_deadline: now + candidate_budget,
        prepare_deadline: now + prepare_budget,
        egress_probe_timeout,
    })
}

fn relay_error(error: SidecarError) -> ProxyError {
    let code = match error {
        SidecarError::Provider(FailureKind::BootstrapUnavailable) => "relay.bootstrap_unavailable",
        SidecarError::Expired => "relay.expired",
        SidecarError::Deadline => "relay.deadline_exceeded",
        SidecarError::UnsupportedBinding => "relay.unsupported_binding",
        _ => "relay.transport_failed",
    };
    ProxyError::with_debug(
        IpcErrorKind::EgressUnreachable,
        code,
        "The relay could not carry the proxy connection",
        error.to_string(),
    )
}

async fn teardown_relay(relay: ActiveRelay, resource: Option<Box<dyn SessionResource>>) {
    let _ = relay.stop().await;
    crate::relay_auth::release_session_resource(resource).await;
}

fn record_prepare_failure(binding_id: &str, code: &str, started_at: Instant) {
    let prep = u32::try_from(started_at.elapsed().as_millis()).ok();
    crate::telemetry::paths::record_probe_failure(
        binding_id,
        code,
        prep,
        chrono::Utc::now().timestamp_millis(),
    );
}

impl ServiceActor {
    pub(super) async fn try_relay(&mut self) -> Result<bool, ProxyError> {
        if !self.allow_relay_fallback || self.state.proxy_enabled || self.relay.is_some() {
            return Ok(false);
        }
        let Some(executable) = relay_executable() else {
            return Ok(false);
        };
        let registry = ProviderRegistry::from_env();
        let mut candidates = planning::candidates(&self.state, chrono::Utc::now().timestamp());
        candidates.retain(|candidate| registry.is_binding_usable(&candidate.binding));
        if let Some(ref wanted) = self.preferred_binding_id {
            candidates.retain(|candidate| candidate.binding.binding_id.as_str() == wanted);
            if candidates.is_empty() {
                return Ok(false);
            }
        }
        let global_deadline = Instant::now() + RELAY_CONNECT_BUDGET;
        let generation = i64::try_from(self.connect_gen.saturating_add(1)).unwrap_or(i64::MAX);
        let session = SessionKey {
            generation,
            network_epoch: 0,
        };
        let total_candidates = candidates.len();
        let mut last_error = None;
        for (index, candidate) in candidates.into_iter().enumerate() {
            let timing = registry.timing(candidate.binding.provider);
            let Some(deadlines) = plan_candidate_deadlines(
                Instant::now(),
                global_deadline,
                timing,
                total_candidates.saturating_sub(index),
            ) else {
                break;
            };
            let started_at = Instant::now();
            let vk_token = self.vk_auth.access_token();
            let prepared_binding = self
                .until_aborted(timeout_at(
                    deadlines.prepare_deadline,
                    crate::relay_auth::prepare_binding(
                        &candidate.binding,
                        vk_token.as_deref().map(String::as_str),
                    ),
                ))
                .await
                .ok_or_else(cancelled_error)?
                .unwrap_or_else(|_| Err(relay_error(SidecarError::Deadline)));
            let proxy_core::relay::PreparedBinding {
                binding: effective_binding,
                resource,
            } = match prepared_binding {
                Ok(pb) => pb,
                Err(error) => {
                    record_prepare_failure(
                        candidate.binding.binding_id.as_str(),
                        &error.code,
                        started_at,
                    );
                    last_error = Some(error);
                    continue;
                }
            };
            let prepared = match self
                .until_aborted(ActiveRelay::prepare(
                    &executable,
                    &effective_binding,
                    session,
                    deadlines.prepare_deadline,
                ))
                .await
            {
                Some(result) => result,
                None => {
                    crate::relay_auth::release_session_resource(resource).await;
                    return Err(cancelled_error());
                }
            };
            let mut relay = match prepared {
                Ok(relay) => relay,
                Err(error) => {
                    crate::relay_auth::release_session_resource(resource).await;
                    record_prepare_failure(
                        candidate.binding.binding_id.as_str(),
                        "relay.prepare_failed",
                        started_at,
                    );
                    last_error = Some(relay_error(error));
                    continue;
                }
            };
            let prepare_ms = u32::try_from(started_at.elapsed().as_millis()).ok();
            tracing::info!(
                provider = candidate.binding.provider.as_str(),
                elapsed_ms = started_at.elapsed().as_millis() as u64,
                "relay prepared"
            );
            let prepared = PreparedRelay {
                generation: generation as u64,
                lease_id: relay.lease_id().to_string(),
                loopback_port: relay.loopback_addr().port(),
                physical_endpoints: Vec::new(),
            };
            let Some(config) = candidate.build_config(&self.state, &prepared) else {
                teardown_relay(relay, resource).await;
                continue;
            };
            if let Err(error) = self
                .supervisor
                .stop_child(&mut self.state.xray_engine)
                .await
            {
                teardown_relay(relay, resource).await;
                return Err(engine_error(error));
            }
            self.sync_exit_watch();
            if self.connect_aborted() {
                teardown_relay(relay, resource).await;
                return Err(cancelled_error());
            }
            let listen_deadline = deadlines
                .candidate_deadline
                .min(Instant::now() + LISTEN_BUDGET);
            let started = timeout_at(
                listen_deadline,
                self.supervisor
                    .start_inline(&mut self.state.xray_engine, &config),
            )
            .await;
            self.sync_exit_watch();
            match started {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    teardown_relay(relay, resource).await;
                    last_error = Some(engine_error(error));
                    continue;
                }
                Err(_) => {
                    teardown_relay(relay, resource).await;
                    last_error = Some(relay_error(SidecarError::Deadline));
                    continue;
                }
            }
            let port = self.state.config.local_port;
            let engine = &self.state.xray_engine;
            let provider = candidate.binding.provider;
            let binding_id = candidate.binding.binding_id.as_str().to_string();
            let egress_deadline = deadlines
                .candidate_deadline
                .min(Instant::now() + deadlines.egress_probe_timeout);
            let check_egress = async {
                let listening = timeout_at(listen_deadline, probe::wait_for_listener(engine, port))
                    .await
                    .unwrap_or(false);
                if !listening {
                    return Err(relay_error(SidecarError::Deadline));
                }
                let (passed, maybe_result) = probe::verify(port, provider, egress_deadline).await;
                let now_ms = chrono::Utc::now().timestamp_millis();
                if let Some(ref probe_result) = maybe_result {
                    crate::telemetry::paths::record_probe_result(
                        &binding_id,
                        probe_result,
                        prepare_ms,
                        now_ms,
                    );
                }
                if passed && engine.is_running() {
                    return Ok(());
                }
                Err(ProxyError::new(
                    IpcErrorKind::EgressUnreachable,
                    "relay.egress_unverified",
                    "The relay could not complete the Xray traffic check",
                ))
            };
            let proof = async {
                tokio::select! {
                    biased;
                    error = relay.wait_for_loss() => Err(relay_error(error)),
                    result = timeout_at(egress_deadline, check_egress) => {
                        result.unwrap_or_else(|_| Err(relay_error(SidecarError::Deadline)))
                    }
                }
            };
            match self.until_aborted(proof).await {
                Some(Ok(())) => {
                    self.relay = Some(RelaySession {
                        relay,
                        resource,
                        tag: candidate.tag,
                        binding_id: candidate.binding.binding_id.as_str().to_string(),
                        provider: candidate.binding.provider,
                        revision: candidate.revision,
                    });
                    return Ok(true);
                }
                Some(Err(error)) => {
                    teardown_relay(relay, resource).await;
                    last_error = Some(error);
                }
                None => {
                    teardown_relay(relay, resource).await;
                    let _ = self
                        .supervisor
                        .stop_child(&mut self.state.xray_engine)
                        .await;
                    self.sync_exit_watch();
                    return Err(cancelled_error());
                }
            }
            self.supervisor
                .stop_child(&mut self.state.xray_engine)
                .await
                .map_err(engine_error)?;
            self.sync_exit_watch();
        }
        last_error.map_or(Ok(false), Err)
    }

    pub(in crate::actor) async fn release_relay(&mut self) {
        if let Some(session) = self.relay.take() {
            if let Err(error) = session.relay.stop().await {
                tracing::debug!(%error, "relay stopping");
            }
            crate::relay_auth::release_session_resource(session.resource).await;
        }
    }

    pub(in crate::actor) async fn on_relay_loss(&mut self, error: SidecarError) {
        self.abort_connect(relay_error(error)).await;
    }

    pub(in crate::actor) async fn reconcile_relay_announcement(&mut self) {
        if let Some(relay) = self.relay.as_ref() {
            if !crate::subscription::discovery::revision_is_current(
                &self.state,
                relay.revision,
                chrono::Utc::now().timestamp(),
            ) {
                self.abort_connect(ProxyError::new(
                    IpcErrorKind::EgressUnreachable,
                    "relay.announcement_changed",
                    "The relay announcement is no longer active",
                ))
                .await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use proxy_core::relay::ProviderTimingPolicy;
    use tokio::time::Instant;

    use super::{
        plan_candidate_deadlines, relay_executable_for_linux_service,
        relay_executable_for_macos_service, relay_executable_for_windows_service,
    };

    #[test]
    fn macos_unsigned_service_resolves_privileged_relay_helper() {
        let resolved =
            relay_executable_for_macos_service(Path::new("/usr/local/bin/fracture-service"));

        assert_eq!(
            resolved,
            Some(PathBuf::from(
                "/Library/PrivilegedHelperTools/io.fracture.relay"
            ))
        );
    }

    #[test]
    fn macos_app_bundle_service_resolves_sibling_relay() {
        let resolved = relay_executable_for_macos_service(Path::new(
            "/Applications/Fracture.app/Contents/Resources/fracture-service",
        ));

        assert_eq!(
            resolved,
            Some(PathBuf::from(
                "/Applications/Fracture.app/Contents/Resources/fracture-relay"
            ))
        );
    }

    #[test]
    fn macos_relay_resolution_rejects_untrusted_tmp_path() {
        let resolved = relay_executable_for_macos_service(Path::new("/tmp/fracture-service"));

        assert_eq!(resolved, None);
    }

    #[test]
    fn windows_relay_resolution_accepts_service_exe_case_insensitively() {
        let resolved = relay_executable_for_windows_service(Path::new(
            r"C:\Program Files\Fracture\bin\Fracture-Service.EXE",
        ));

        assert_eq!(
            resolved,
            Some(PathBuf::from(
                r"C:\Program Files\Fracture\bin\fracture-relay.exe"
            ))
        );
    }

    #[test]
    fn windows_relay_resolution_rejects_non_service_executable_name() {
        let resolved = relay_executable_for_windows_service(Path::new(
            r"C:\Program Files\Fracture\bin\other.exe",
        ));

        assert_eq!(resolved, None);
    }

    #[test]
    fn windows_relay_resolution_rejects_relative_path() {
        let resolved = relay_executable_for_windows_service(Path::new(r"bin\fracture-service.exe"));

        assert_eq!(resolved, None);
    }

    #[test]
    fn linux_relay_resolution_accepts_systemd_install_directory() {
        let resolved =
            relay_executable_for_linux_service(Path::new("/usr/lib/fracture/fracture-service"));

        assert_eq!(
            resolved,
            Some(PathBuf::from("/usr/lib/fracture/fracture-relay"))
        );
    }

    #[test]
    fn linux_relay_resolution_accepts_usr_local_bin() {
        let resolved =
            relay_executable_for_linux_service(Path::new("/usr/local/bin/fracture-service"));

        assert_eq!(
            resolved,
            Some(PathBuf::from("/usr/local/bin/fracture-relay"))
        );
    }

    #[test]
    fn linux_relay_resolution_rejects_tmp_directory() {
        let resolved = relay_executable_for_linux_service(Path::new("/tmp/fracture-service"));

        assert_eq!(resolved, None);
    }

    #[test]
    fn linux_relay_resolution_rejects_non_service_binary_name() {
        let resolved =
            relay_executable_for_linux_service(Path::new("/usr/lib/fracture/not-service"));

        assert_eq!(resolved, None);
    }

    #[test]
    fn plan_candidate_deadlines_caps_prepare_budget_below_candidate_deadline() {
        let now = Instant::now();
        let global_deadline = now + Duration::from_secs(75);
        let timing = ProviderTimingPolicy {
            connect_budget_secs: 35,
            prepare_budget_ms: 15_000,
            egress_probe_timeout_ms: 20_000,
            use_serial_bulk_probe: true,
        };

        let deadlines = plan_candidate_deadlines(now, global_deadline, timing, 1)
            .expect("valid budget should plan deadlines");

        assert_eq!(deadlines.candidate_deadline, now + Duration::from_secs(35));
        assert_eq!(deadlines.prepare_deadline, now + Duration::from_secs(15));
        assert_eq!(deadlines.egress_probe_timeout, Duration::from_secs(20));
    }

    #[test]
    fn plan_candidate_deadlines_returns_none_when_global_deadline_expired() {
        let now = Instant::now();
        let timing = ProviderTimingPolicy {
            connect_budget_secs: 35,
            prepare_budget_ms: 15_000,
            egress_probe_timeout_ms: 20_000,
            use_serial_bulk_probe: true,
        };

        let deadlines = plan_candidate_deadlines(now, now, timing, 1);

        assert_eq!(deadlines, None);
    }

    #[test]
    fn plan_candidate_deadlines_preserves_egress_headroom_and_later_candidate_budget() {
        let now = Instant::now();
        let global_deadline = now + Duration::from_secs(75);
        let timing = ProviderTimingPolicy {
            connect_budget_secs: 65,
            prepare_budget_ms: 30_000,
            egress_probe_timeout_ms: 25_000,
            use_serial_bulk_probe: false,
        };

        let deadlines = plan_candidate_deadlines(now, global_deadline, timing, 2)
            .expect("multi-candidate budget should plan deadlines");

        assert_eq!(
            deadlines.candidate_deadline,
            now + Duration::from_millis(37_500)
        );
        assert_eq!(
            deadlines.prepare_deadline,
            now + Duration::from_millis(18_750)
        );
        assert!(deadlines.candidate_deadline < global_deadline);
        assert!(deadlines.prepare_deadline < deadlines.candidate_deadline);
    }
}
