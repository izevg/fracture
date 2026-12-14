mod budget;
mod executable;
#[cfg(test)]
mod tests;

use std::future::Future;
use std::path::Path;
use std::time::Duration;

use proxy_core::{
    consts::service::RELAY_CONNECT_BUDGET_MS,
    relay::{PreparedBinding, PreparedRelay, ProviderRegistry, RelayProvider, SessionResource},
};
use proxy_core::{IpcErrorKind, ProxyError};
use tokio::time::{timeout_at, Instant};

use crate::actor::{ServiceActor, LISTEN_BUDGET};
use crate::error::engine_error;
use crate::runtime::relay::{
    planning::{self, RelayCandidate},
    probe, ActiveRelay, FailureKind, SessionKey, SidecarError,
};
use crate::subscription::fetch::cancelled_error;

use self::budget::{
    run_prepare_stage_with_timeout, try_candidates_with_budgets, verify_relay_egress,
    CandidateDeadlines, CandidateOutcome, PrepareStageError,
};
pub(crate) use self::executable::relay_executable;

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

async fn prepare_candidate_stage<TimeoutFn, TimeoutFut, BindFut, SidecarFn, SidecarFut, R>(
    binding_id: &str,
    deadlines: CandidateDeadlines,
    started_at: Instant,
    apply_timeout: TimeoutFn,
    prepare_binding: BindFut,
    prepare_sidecar: SidecarFn,
) -> Result<(R, Option<Box<dyn SessionResource>>), CandidateOutcome>
where
    BindFut: Future<Output = Option<Result<PreparedBinding, ProxyError>>>,
    TimeoutFn: FnOnce(Instant, BindFut) -> TimeoutFut,
    TimeoutFut: Future<Output = Result<Option<Result<PreparedBinding, ProxyError>>, ()>>,
    SidecarFn: FnOnce(PreparedBinding, Instant) -> SidecarFut,
    SidecarFut: Future<Output = (PreparedBinding, Option<Result<R, SidecarError>>)>,
{
    let stage =
        run_prepare_stage_with_timeout(deadlines, apply_timeout, prepare_binding, prepare_sidecar)
            .await;
    match stage {
        Ok((prepared_binding, relay)) => Ok((relay, prepared_binding.resource)),
        Err(PrepareStageError::Binding(error)) => {
            record_prepare_failure(binding_id, &error.code, started_at);
            Err(CandidateOutcome::Failed(error))
        }
        Err(PrepareStageError::Sidecar { binding, error }) => {
            crate::relay_auth::release_session_resource(binding.resource).await;
            record_prepare_failure(binding_id, "relay.prepare_failed", started_at);
            Err(CandidateOutcome::Failed(relay_error(error)))
        }
        Err(PrepareStageError::Cancelled(binding)) => {
            if let Some(binding) = binding {
                crate::relay_auth::release_session_resource(binding.resource).await;
            }
            Err(CandidateOutcome::Fatal(cancelled_error()))
        }
    }
}

impl ServiceActor {
    pub(super) async fn try_relay(&mut self) -> Result<bool, ProxyError> {
        if !self.allow_relay_fallback || self.state.proxy_enabled || self.relay.is_some() {
            return Ok(false);
        }
        let Some(executable) = crate::actor::desktop_relay_executable().await else {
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
        try_candidates_with_budgets(
            self,
            candidates,
            global_deadline,
            |candidate| registry.timing(candidate.binding.provider),
            |actor, candidate, deadlines| {
                let executable = executable.clone();
                Box::pin(async move {
                    actor
                        .try_relay_candidate(&executable, session, generation, candidate, deadlines)
                        .await
                })
            },
        )
        .await
    }

    async fn prepare_relay_candidate(
        &mut self,
        executable: &Path,
        session: SessionKey,
        candidate: &RelayCandidate,
        deadlines: CandidateDeadlines,
    ) -> Result<(ActiveRelay, Option<Box<dyn SessionResource>>, Option<u32>), CandidateOutcome>
    {
        let started_at = Instant::now();
        let vk_token = self.vk_auth.access_token();
        let actor: &ServiceActor = self;
        let (relay, resource) = prepare_candidate_stage(
            candidate.binding.binding_id.as_str(),
            deadlines,
            started_at,
            |deadline, fut| async move { timeout_at(deadline, fut).await.map_err(|_| ()) },
            actor.until_aborted(crate::relay_auth::prepare_binding(
                &candidate.binding,
                vk_token.as_deref().map(String::as_str),
            )),
            |prepared_binding, prepare_deadline| async move {
                let result = actor
                    .until_aborted(ActiveRelay::prepare(
                        executable,
                        &prepared_binding.binding,
                        session,
                        prepare_deadline,
                    ))
                    .await;
                (prepared_binding, result)
            },
        )
        .await?;
        let prepare_ms = u32::try_from(started_at.elapsed().as_millis()).ok();
        tracing::info!(
            provider = candidate.binding.provider.as_str(),
            elapsed_ms = started_at.elapsed().as_millis() as u64,
            "relay prepared"
        );
        Ok((relay, resource, prepare_ms))
    }

    async fn try_relay_candidate(
        &mut self,
        executable: &Path,
        session: SessionKey,
        generation: i64,
        candidate: RelayCandidate,
        deadlines: CandidateDeadlines,
    ) -> CandidateOutcome {
        let (relay, resource, prepare_ms) = match self
            .prepare_relay_candidate(executable, session, &candidate, deadlines)
            .await
        {
            Ok(ready) => ready,
            Err(outcome) => return outcome,
        };
        let prepared = PreparedRelay {
            generation: generation as u64,
            lease_id: relay.lease_id().to_string(),
            loopback_port: relay.loopback_addr().port(),
            physical_endpoints: Vec::new(),
        };
        let Some(config) = candidate.build_config(&self.state, &prepared) else {
            teardown_relay(relay, resource).await;
            return CandidateOutcome::Skip;
        };
        let listen_deadline = match self
            .start_relay_xray(&config, deadlines.candidate_deadline)
            .await
        {
            Ok(deadline) => deadline,
            Err(outcome) => {
                teardown_relay(relay, resource).await;
                return outcome;
            }
        };
        self.verify_and_attach_relay(
            relay,
            resource,
            candidate,
            prepare_ms,
            listen_deadline,
            deadlines,
        )
        .await
    }

    async fn start_relay_xray(
        &mut self,
        config: &[u8],
        candidate_deadline: Instant,
    ) -> Result<Instant, CandidateOutcome> {
        if let Err(error) = self
            .supervisor
            .stop_child(&mut self.state.xray_engine)
            .await
        {
            return Err(CandidateOutcome::Fatal(engine_error(error)));
        }
        self.sync_exit_watch();
        if self.connect_aborted() {
            return Err(CandidateOutcome::Fatal(cancelled_error()));
        }
        let listen_deadline = candidate_deadline.min(Instant::now() + LISTEN_BUDGET);
        let started = timeout_at(
            listen_deadline,
            self.supervisor
                .start_inline(&mut self.state.xray_engine, config),
        )
        .await;
        self.sync_exit_watch();
        match started {
            Ok(Ok(())) => Ok(listen_deadline),
            Ok(Err(error)) => Err(CandidateOutcome::Failed(engine_error(error))),
            Err(_) => Err(CandidateOutcome::Failed(relay_error(
                SidecarError::Deadline,
            ))),
        }
    }

    async fn verify_and_attach_relay(
        &mut self,
        mut relay: ActiveRelay,
        resource: Option<Box<dyn SessionResource>>,
        candidate: RelayCandidate,
        prepare_ms: Option<u32>,
        listen_deadline: Instant,
        deadlines: CandidateDeadlines,
    ) -> CandidateOutcome {
        let port = self.state.config.local_port;
        let engine = &self.state.xray_engine;
        let provider = candidate.binding.provider;
        let binding_id = candidate.binding.binding_id.as_str().to_string();
        let proof = verify_relay_egress(
            listen_deadline,
            deadlines.candidate_deadline,
            deadlines.egress_probe_timeout,
            relay.wait_for_loss(),
            probe::wait_for_listener(engine, port),
            |egress_deadline| async move {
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
            },
        );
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
                CandidateOutcome::Connected
            }
            Some(Err(error)) => {
                teardown_relay(relay, resource).await;
                if let Err(stop_err) = self
                    .supervisor
                    .stop_child(&mut self.state.xray_engine)
                    .await
                {
                    return CandidateOutcome::Fatal(engine_error(stop_err));
                }
                self.sync_exit_watch();
                CandidateOutcome::Failed(error)
            }
            None => {
                teardown_relay(relay, resource).await;
                let _ = self
                    .supervisor
                    .stop_child(&mut self.state.xray_engine)
                    .await;
                self.sync_exit_watch();
                CandidateOutcome::Fatal(cancelled_error())
            }
        }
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
