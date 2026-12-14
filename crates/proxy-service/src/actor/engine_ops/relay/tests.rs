use std::collections::HashMap;
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::time::Duration;

use proxy_core::relay::{
    BindingV1, Digest256, PreparedBinding, ProviderParameters, ProviderTimingPolicy, PublisherId,
    RelayProvider, TelemostSfuParameters, BINDING_WIRE_VERSION_V1,
};
use proxy_core::{AppConfig, ProxyError};
use tokio::sync::watch;
use tokio::time::Instant;

use crate::actor::ServiceActor;
use crate::runtime::engine::XrayEngine;
use crate::runtime::relay::{SessionKey, SidecarError};
use crate::state::InnerState;

use super::budget::{
    finalize_verify_outcome, try_candidates_with_budgets_at, verify_relay_egress_with_clock,
    CandidateOutcome, PrepareStageContext, VerifyAttachTiming,
};

fn make_test_actor() -> (
    tempfile::TempDir,
    ServiceActor,
    watch::Sender<u64>,
    watch::Sender<bool>,
) {
    let dir = tempfile::tempdir().expect("tempdir");
    let config_path = dir.path().join("config.json");
    let xray_config_path = dir.path().join("xray.json");
    let state = InnerState::with_paths(
        AppConfig::default(),
        config_path,
        XrayEngine::new(dir.path().join("xray"), xray_config_path),
        dir.path().to_path_buf(),
    );
    let (actor, abort_tx, shutdown_tx) = ServiceActor::new_test_actor(state);
    (dir, actor, abort_tx, shutdown_tx)
}

const VK_TIMING: ProviderTimingPolicy = ProviderTimingPolicy {
    connect_budget_secs: 35,
    prepare_budget_ms: 15_000,
    egress_probe_timeout_ms: 20_000,
    use_serial_bulk_probe: true,
};

async fn observe_egress_deadline_after_4s_listener(
    start: Instant,
    candidate_budget_secs: u64,
) -> Option<Instant> {
    let clock = Arc::new(Mutex::new(start));
    let clock_read = Arc::clone(&clock);
    let clock_advance = Arc::clone(&clock);
    let mut received_deadline = None;

    verify_relay_egress_with_clock(
        start + Duration::from_secs(5),
        start + Duration::from_secs(candidate_budget_secs),
        Duration::from_secs(20),
        move || *clock_read.lock().unwrap_or_else(|p| p.into_inner()),
        std::future::pending::<SidecarError>(),
        async move {
            *clock_advance.lock().unwrap_or_else(|p| p.into_inner()) =
                start + Duration::from_secs(4);
            true
        },
        |egress_deadline| {
            received_deadline = Some(egress_deadline);
            async { Ok::<_, ProxyError>(()) }
        },
    )
    .await
    .expect("egress verification should succeed");
    received_deadline
}

#[tokio::test]
async fn egress_probe_clock_starts_after_listener_readiness() {
    let start = Instant::now();

    let received_deadline = observe_egress_deadline_after_4s_listener(start, 30).await;

    assert_eq!(received_deadline, Some(start + Duration::from_secs(24)));
}

#[tokio::test]
async fn egress_probe_deadline_is_clamped_by_candidate_deadline() {
    let start = Instant::now();

    let received_deadline = observe_egress_deadline_after_4s_listener(start, 15).await;

    assert_eq!(received_deadline, Some(start + Duration::from_secs(15)));
}

#[tokio::test]
async fn relay_loss_during_listener_wait_aborts_before_probe() {
    let start = Instant::now();
    let verify_called = Arc::new(AtomicBool::new(false));
    let verify_flag = Arc::clone(&verify_called);

    let err = verify_relay_egress_with_clock(
        start + Duration::from_secs(5),
        start + Duration::from_secs(30),
        Duration::from_secs(20),
        Instant::now,
        async { SidecarError::Expired },
        std::future::pending::<bool>(),
        move |_deadline| {
            verify_flag.store(true, Ordering::SeqCst);
            async { Ok::<_, ProxyError>(()) }
        },
    )
    .await
    .expect_err("relay loss during listener wait must abort verification");

    assert_eq!(err.code, "relay.expired");
    assert!(!verify_called.load(Ordering::SeqCst));
}

#[tokio::test]
async fn relay_loss_during_egress_probe_aborts_verification() {
    let start = Instant::now();
    let (loss_tx, loss_rx) = tokio::sync::oneshot::channel::<SidecarError>();

    let err = verify_relay_egress_with_clock(
        start + Duration::from_secs(5),
        start + Duration::from_secs(30),
        Duration::from_secs(20),
        Instant::now,
        async move { loss_rx.await.unwrap_or(SidecarError::Expired) },
        async { true },
        move |_deadline| {
            let _ = loss_tx.send(SidecarError::Expired);
            std::future::pending::<Result<(), ProxyError>>()
        },
    )
    .await
    .expect_err("relay loss during egress probe must abort verification");

    assert_eq!(err.code, "relay.expired");
}

async fn run_disconnect_verify<ListenFut, VerifyFn, VerifyFut>(
    entered_rx: tokio::sync::oneshot::Receiver<()>,
    wait_listener: ListenFut,
    verify: VerifyFn,
) -> (CandidateOutcome, bool, bool, bool)
where
    ListenFut: Future<Output = bool>,
    VerifyFn: FnOnce(Instant) -> VerifyFut,
    VerifyFut: Future<Output = Result<(), ProxyError>>,
{
    let (_dir, actor, abort_tx, _shutdown_tx) = make_test_actor();
    let start = Instant::now();
    let verify_task = actor.verify_relay_with_actor_cancel(
        VerifyAttachTiming {
            listen_deadline: start + Duration::from_secs(5),
            candidate_deadline: start + Duration::from_secs(30),
            egress_probe_timeout: Duration::from_secs(20),
            now: Instant::now,
        },
        std::future::pending::<SidecarError>(),
        wait_listener,
        verify,
    );
    let disconnect = async move {
        let _ = entered_rx.await;
        let _ = abort_tx.send(1);
    };
    let (raw_outcome, ()) = tokio::time::timeout(Duration::from_millis(500), async move {
        tokio::join!(verify_task, disconnect)
    })
    .await
    .expect("actor abort watch must cancel verification promptly");
    let (mut attached, mut torn_down, mut xray_stopped) = (false, false, false);
    let final_outcome = finalize_verify_outcome(
        raw_outcome,
        (),
        |()| attached = true,
        |()| async { torn_down = true },
        || async {
            xray_stopped = true;
            Ok(())
        },
    )
    .await;
    (final_outcome, attached, torn_down, xray_stopped)
}

#[tokio::test]
async fn disconnect_during_listener_wait_cancels_tears_down_and_does_not_attach() {
    let verify_called = Arc::new(AtomicBool::new(false));
    let verify_flag = Arc::clone(&verify_called);
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel::<()>();

    let (outcome, attached, torn_down, xray_stopped) = run_disconnect_verify(
        entered_rx,
        async move {
            let _ = entered_tx.send(());
            std::future::pending::<bool>().await
        },
        move |_deadline| {
            verify_flag.store(true, Ordering::SeqCst);
            async { Ok::<_, ProxyError>(()) }
        },
    )
    .await;

    assert!(matches!(outcome, CandidateOutcome::Fatal(_)));
    assert!(!attached);
    assert!(torn_down);
    assert!(xray_stopped);
    assert!(!verify_called.load(Ordering::SeqCst));
}

#[tokio::test]
async fn disconnect_during_egress_probe_cancels_tears_down_and_does_not_attach() {
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel::<()>();

    let (outcome, attached, torn_down, xray_stopped) =
        run_disconnect_verify(entered_rx, async { true }, move |_deadline| async move {
            let _ = entered_tx.send(());
            std::future::pending::<Result<(), ProxyError>>().await
        })
        .await;

    assert!(matches!(outcome, CandidateOutcome::Fatal(_)));
    assert!(!attached);
    assert!(torn_down);
    assert!(xray_stopped);
}

fn sample_prepared_binding(id: &str) -> PreparedBinding {
    PreparedBinding {
        binding: BindingV1 {
            binding_id: PublisherId::parse(id).expect("valid publisher id"),
            wire_version: BINDING_WIRE_VERSION_V1,
            expires_at: 2_000_000_000,
            provider: RelayProvider::TelemostSfu,
            parameters: ProviderParameters::TelemostSfu(TelemostSfuParameters {
                room_uri: "https://telemost.yandex.ru/j/0123456789".to_owned(),
                creator_spki_sha256: Digest256::parse("a".repeat(64)).expect("valid digest"),
                client_cert_pem: "cert".to_owned(),
                client_key_pem: "key".to_owned(),
            }),
        },
        resource: None,
    }
}

type ScriptedBindFuture = Pin<Box<dyn Future<Output = Result<PreparedBinding, ProxyError>> + Send>>;
type BoxedBindOut<'a> =
    Pin<Box<dyn Future<Output = Option<Result<PreparedBinding, ProxyError>>> + Send + 'a>>;
type BoxedTimeoutOut<'a> = Pin<
    Box<dyn Future<Output = Result<Option<Result<PreparedBinding, ProxyError>>, ()>> + Send + 'a>,
>;

trait ScriptedTimeout: Send {
    fn apply<'a>(self: Box<Self>, deadline: Instant, fut: BoxedBindOut<'a>) -> BoxedTimeoutOut<'a>;
}

struct TimeoutDeadlineHit {
    id: &'static str,
    clock: Arc<Mutex<Instant>>,
    recorded: Arc<Mutex<HashMap<&'static str, Instant>>>,
}

impl ScriptedTimeout for TimeoutDeadlineHit {
    fn apply<'a>(
        self: Box<Self>,
        deadline: Instant,
        _fut: BoxedBindOut<'a>,
    ) -> BoxedTimeoutOut<'a> {
        Box::pin(async move {
            self.recorded
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(self.id, deadline);
            *self.clock.lock().unwrap_or_else(|p| p.into_inner()) = deadline;
            Err(())
        })
    }
}

struct TimeoutAdvance {
    id: &'static str,
    advance: Duration,
    clock: Arc<Mutex<Instant>>,
    recorded: Arc<Mutex<HashMap<&'static str, Instant>>>,
}

impl ScriptedTimeout for TimeoutAdvance {
    fn apply<'a>(self: Box<Self>, deadline: Instant, fut: BoxedBindOut<'a>) -> BoxedTimeoutOut<'a> {
        Box::pin(async move {
            self.recorded
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(self.id, deadline);
            let out = fut.await;
            *self.clock.lock().unwrap_or_else(|p| p.into_inner()) += self.advance;
            Ok(out)
        })
    }
}

type TimeoutMap = HashMap<&'static str, Box<dyn ScriptedTimeout>>;
type BindMap = HashMap<&'static str, ScriptedBindFuture>;

fn scripted_prepare_candidates(
    clock: &Arc<Mutex<Instant>>,
    recorded: &Arc<Mutex<HashMap<&'static str, Instant>>>,
) -> (TimeoutMap, BindMap) {
    let timeouts: TimeoutMap = HashMap::from([
        (
            "cand-1",
            Box::new(TimeoutDeadlineHit {
                id: "cand-1",
                clock: Arc::clone(clock),
                recorded: Arc::clone(recorded),
            }) as Box<dyn ScriptedTimeout>,
        ),
        (
            "cand-2",
            Box::new(TimeoutAdvance {
                id: "cand-2",
                advance: Duration::from_secs(6),
                clock: Arc::clone(clock),
                recorded: Arc::clone(recorded),
            }) as Box<dyn ScriptedTimeout>,
        ),
    ]);
    let bindings: HashMap<&'static str, ScriptedBindFuture> = HashMap::from([
        (
            "cand-1",
            Box::pin(std::future::pending::<Result<PreparedBinding, ProxyError>>())
                as ScriptedBindFuture,
        ),
        (
            "cand-2",
            Box::pin(async { Ok(sample_prepared_binding("cand-2")) }) as ScriptedBindFuture,
        ),
    ]);
    (timeouts, bindings)
}

#[tokio::test]
async fn prepare_stage_forwards_remaining_prepare_deadline_to_sidecar_and_advances_to_second_candidate(
) {
    let (_dir, mut actor, _abort_tx, _shutdown_tx) = make_test_actor();
    let start = Instant::now();
    let clock = Arc::new(Mutex::new(start));
    let (clock_read, clock_sidecar) = (Arc::clone(&clock), Arc::clone(&clock));
    let recorded: Arc<Mutex<HashMap<&'static str, Instant>>> = Arc::new(Mutex::new(HashMap::new()));
    let (mut timeouts, mut bindings) = scripted_prepare_candidates(&clock, &recorded);
    let (mut attempted_ids, mut sidecar_dl, mut sidecar_rem) = (Vec::new(), None, None);
    let session = SessionKey {
        generation: 1,
        network_epoch: 0,
    };

    let connected = try_candidates_with_budgets_at(
        &mut (
            &mut actor,
            &mut attempted_ids,
            &mut sidecar_dl,
            &mut sidecar_rem,
        ),
        vec!["cand-1", "cand-2"],
        start + Duration::from_secs(75),
        move || *clock_read.lock().unwrap_or_else(|p| p.into_inner()),
        |_| VK_TIMING,
        |(actor, attempted, dl_slot, rem_slot), candidate_id, deadlines| {
            let timeout = timeouts.remove(candidate_id).expect("timeout");
            let bind_fut = bindings.remove(candidate_id).expect("binding");
            let clock_sidecar = Arc::clone(&clock_sidecar);
            Box::pin(async move {
                attempted.push(candidate_id);
                let (mut captured_dl, mut captured_rem) = (None, None);
                let ctx = PrepareStageContext {
                    executable: Path::new("/usr/lib/fracture/fracture-relay"),
                    session,
                    binding_id: candidate_id,
                    deadlines,
                    started_at: start,
                };
                let stage = actor
                    .prepare_relay_candidate_with_sidecar(
                        ctx,
                        move |deadline, fut| timeout.apply(deadline, fut),
                        bind_fut,
                        |_exe, _binding, _sess, prepare_deadline| {
                            let now = *clock_sidecar.lock().unwrap_or_else(|p| p.into_inner());
                            captured_dl = Some(prepare_deadline);
                            captured_rem = Some(prepare_deadline.saturating_duration_since(now));
                            async { Ok::<_, SidecarError>("sidecar-ready") }
                        },
                    )
                    .await;
                stage.map_or_else(
                    |outcome| outcome,
                    |_| {
                        **dl_slot = captured_dl;
                        **rem_slot = captured_rem;
                        CandidateOutcome::Connected
                    },
                )
            })
        },
    )
    .await
    .expect("second candidate should connect after cand-1 prepare times out");

    let recorded = recorded.lock().unwrap_or_else(|p| p.into_inner());
    assert!(connected);
    assert_eq!(attempted_ids, vec!["cand-1", "cand-2"]);
    assert_eq!(
        recorded.get("cand-1"),
        Some(&(start + Duration::from_secs(15)))
    );
    assert_eq!(
        recorded.get("cand-2"),
        Some(&(start + Duration::from_secs(30)))
    );
    assert_eq!(sidecar_dl, Some(start + Duration::from_secs(30)));
    assert_eq!(sidecar_rem, Some(Duration::from_secs(9)));
}
