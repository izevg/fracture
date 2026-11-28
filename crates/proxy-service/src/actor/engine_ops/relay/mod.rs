#[cfg(target_os = "macos")]
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;

use proxy_core::{
    consts::service::RELAY_CONNECT_BUDGET_MS,
    relay::{PreparedRelay, RelayProvider},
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
    pub(in crate::actor) tag: String,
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
fn relay_executable() -> Option<PathBuf> {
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
fn relay_executable() -> Option<PathBuf> {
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
        let candidates = planning::candidates(&self.state, chrono::Utc::now().timestamp());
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
            let candidate_budget = match candidate.binding.provider {
                RelayProvider::VkTurn => Duration::from_secs(35),
                RelayProvider::TelemostSfu => Duration::from_secs(65),
            };
            let deadline = deadline.min(Instant::now() + candidate_budget);
            let started_at = Instant::now();
            let prepared = self
                .until_aborted(ActiveRelay::prepare(
                    &executable,
                    &candidate.binding,
                    session,
                    deadline,
                ))
                .await
                .ok_or_else(cancelled_error)?;
            let mut relay = match prepared {
                Ok(relay) => relay,
                Err(error) => {
                    last_error = Some(relay_error(error));
                    continue;
                }
            };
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
                continue;
            };
            self.supervisor
                .stop_child(&mut self.state.xray_engine)
                .await
                .map_err(engine_error)?;
            self.sync_exit_watch();
            if self.connect_aborted() {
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
                    last_error = Some(engine_error(error));
                    continue;
                }
                Err(_) => {
                    last_error = Some(relay_error(SidecarError::Deadline));
                    continue;
                }
            }
            let port = self.state.config.local_port;
            let engine = &self.state.xray_engine;
            let provider = candidate.binding.provider;
            let check_egress = async {
                let listening = timeout_at(listen_deadline, probe::wait_for_listener(engine, port))
                    .await
                    .unwrap_or(false);
                if !listening {
                    return Err(relay_error(SidecarError::Deadline));
                }
                if probe::verify(port, provider, deadline).await && engine.is_running() {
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
            match self
                .until_aborted(proof)
                .await
                .ok_or_else(cancelled_error)?
            {
                Ok(()) => {
                    self.relay = Some(RelaySession {
                        relay,
                        tag: candidate.tag,
                        revision: candidate.revision,
                    });
                    return Ok(true);
                }
                Err(error) => last_error = Some(error),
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
