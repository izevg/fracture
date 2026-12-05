#[cfg(target_os = "macos")]
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;

use proxy_core::{
    consts::service::RELAY_CONNECT_BUDGET_MS,
    relay::{PreparedRelay, ProviderRegistry, RelayProvider, SessionResource},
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

#[cfg(target_os = "macos")]
pub(crate) fn relay_executable() -> Option<PathBuf> {
    relay_executable_for_service(&std::env::current_exe().ok()?)
}

#[cfg(target_os = "macos")]
fn relay_executable_for_service(executable: &Path) -> Option<PathBuf> {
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

#[cfg(not(target_os = "macos"))]
pub(crate) fn relay_executable() -> Option<PathBuf> {
    None
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::{relay_executable_for_service, Path, PathBuf};

    #[test]
    fn macos_relay_resolution_uses_only_supported_install_layouts() {
        let cases = [
            (
                "/usr/local/bin/fracture-service",
                Some("/Library/PrivilegedHelperTools/io.fracture.relay"),
            ),
            (
                "/Applications/Fracture.app/Contents/Resources/fracture-service",
                Some("/Applications/Fracture.app/Contents/Resources/fracture-relay"),
            ),
            ("/tmp/fracture-service", None),
        ];

        for (service, expected) in cases {
            let resolved = relay_executable_for_service(Path::new(service));

            assert_eq!(resolved, expected.map(PathBuf::from));
        }
    }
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
        let deadline = Instant::now() + RELAY_CONNECT_BUDGET;
        let generation = i64::try_from(self.connect_gen.saturating_add(1)).unwrap_or(i64::MAX);
        let session = SessionKey {
            generation,
            network_epoch: 0,
        };
        let mut last_error = None;
        for candidate in candidates {
            if Instant::now() >= deadline {
                break;
            }
            let timing = registry.timing(candidate.binding.provider);
            let candidate_budget = Duration::from_secs(timing.connect_budget_secs);
            let deadline = deadline.min(Instant::now() + candidate_budget);
            let started_at = Instant::now();
            let vk_token = self.vk_auth.access_token();
            let prepared_binding = self
                .until_aborted(crate::relay_auth::prepare_binding(
                    &candidate.binding,
                    vk_token.as_deref().map(String::as_str),
                ))
                .await
                .ok_or_else(cancelled_error)?;
            let proxy_core::relay::PreparedBinding {
                binding: effective_binding,
                resource,
            } = match prepared_binding {
                Ok(pb) => pb,
                Err(error) => {
                    let prep = u32::try_from(started_at.elapsed().as_millis()).ok();
                    crate::telemetry::paths::record_probe_failure(
                        candidate.binding.binding_id.as_str(),
                        &error.code,
                        prep,
                        chrono::Utc::now().timestamp_millis(),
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
                    deadline,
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
                    let prep = u32::try_from(started_at.elapsed().as_millis()).ok();
                    crate::telemetry::paths::record_probe_failure(
                        candidate.binding.binding_id.as_str(),
                        "relay.prepare_failed",
                        prep,
                        chrono::Utc::now().timestamp_millis(),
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
                let _ = relay.stop().await;
                crate::relay_auth::release_session_resource(resource).await;
                continue;
            };
            if let Err(error) = self
                .supervisor
                .stop_child(&mut self.state.xray_engine)
                .await
            {
                let _ = relay.stop().await;
                crate::relay_auth::release_session_resource(resource).await;
                return Err(engine_error(error));
            }
            self.sync_exit_watch();
            if self.connect_aborted() {
                let _ = relay.stop().await;
                crate::relay_auth::release_session_resource(resource).await;
                return Err(cancelled_error());
            }
            let listen_deadline = deadline.min(Instant::now() + LISTEN_BUDGET);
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
                    let _ = relay.stop().await;
                    crate::relay_auth::release_session_resource(resource).await;
                    last_error = Some(engine_error(error));
                    continue;
                }
                Err(_) => {
                    let _ = relay.stop().await;
                    crate::relay_auth::release_session_resource(resource).await;
                    last_error = Some(relay_error(SidecarError::Deadline));
                    continue;
                }
            }
            let port = self.state.config.local_port;
            let engine = &self.state.xray_engine;
            let provider = candidate.binding.provider;
            let binding_id = candidate.binding.binding_id.as_str().to_string();
            let check_egress = async {
                let listening = timeout_at(listen_deadline, probe::wait_for_listener(engine, port))
                    .await
                    .unwrap_or(false);
                if !listening {
                    return Err(relay_error(SidecarError::Deadline));
                }
                let (passed, maybe_result) = probe::verify(port, provider, deadline).await;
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
                    result = timeout_at(deadline, check_egress) => {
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
                    let _ = relay.stop().await;
                    crate::relay_auth::release_session_resource(resource).await;
                    last_error = Some(error);
                }
                None => {
                    let _ = relay.stop().await;
                    crate::relay_auth::release_session_resource(resource).await;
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
