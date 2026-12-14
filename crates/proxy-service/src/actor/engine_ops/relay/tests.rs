use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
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
use crate::runtime::relay::{ActiveRelay, SessionKey, SidecarError};
use crate::state::InnerState;

use super::budget::{
    finalize_verify_outcome, try_candidates_with_budgets_at, verify_relay_egress_with_clock,
    CandidateOutcome, VerifyAttachTiming,
};

type TimeoutOutcome = Result<Option<Result<PreparedBinding, ProxyError>>, ()>;
type ObservedSidecar = (String, Instant, Duration);
type BindingHookFuture = Pin<Box<dyn Future<Output = Result<PreparedBinding, ProxyError>> + Send>>;
type SidecarHookFuture = Pin<Box<dyn Future<Output = Result<ActiveRelay, SidecarError>> + Send>>;

struct PrepareHooks {
    binding: Box<dyn FnMut(&BindingV1) -> BindingHookFuture + Send>,
    sidecar: Box<dyn FnMut(PathBuf, BindingV1, SessionKey, Instant) -> SidecarHookFuture + Send>,
    timeout_enter: Box<dyn FnMut(Instant) -> Option<TimeoutOutcome> + Send>,
    timeout_exit: Box<dyn FnMut() + Send>,
}

static TEST_PREPARE_HOOKS: Mutex<Option<PrepareHooks>> = Mutex::new(None);
static TEST_PREPARE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

struct TestPrepareHooksGuard;

impl Drop for TestPrepareHooksGuard {
    fn drop(&mut self) {
        *lock(&TEST_PREPARE_HOOKS) = None;
    }
}

fn install_test_prepare_hooks(hooks: PrepareHooks) -> TestPrepareHooksGuard {
    *lock(&TEST_PREPARE_HOOKS) = Some(hooks);
    TestPrepareHooksGuard
}

pub(super) fn on_prepare_timeout_enter(deadline: Instant) -> Option<TimeoutOutcome> {
    lock(&TEST_PREPARE_HOOKS)
        .as_mut()
        .and_then(|hooks| (hooks.timeout_enter)(deadline))
}

pub(super) fn on_prepare_timeout_exit() {
    if let Some(hooks) = lock(&TEST_PREPARE_HOOKS).as_mut() {
        (hooks.timeout_exit)();
    }
}

pub(super) fn call_binding_hook(binding: &BindingV1) -> Option<BindingHookFuture> {
    lock(&TEST_PREPARE_HOOKS)
        .as_mut()
        .map(|hooks| (hooks.binding)(binding))
}

pub(super) fn call_sidecar_hook(
    executable: PathBuf,
    binding: BindingV1,
    session: SessionKey,
    prepare_deadline: Instant,
) -> Option<SidecarHookFuture> {
    lock(&TEST_PREPARE_HOOKS)
        .as_mut()
        .map(|hooks| (hooks.sidecar)(executable, binding, session, prepare_deadline))
}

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

fn sample_binding(id: &str) -> BindingV1 {
    BindingV1 {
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
    }
}

fn scripted_prepare_hooks(
    start: Instant,
    clock: &Arc<Mutex<Instant>>,
    recorded_timeouts: &Arc<Mutex<Vec<Instant>>>,
    observed_sidecar: &Arc<Mutex<Option<ObservedSidecar>>>,
) -> TestPrepareHooksGuard {
    let mut binding_scripts: HashMap<&'static str, BindingHookFuture> = HashMap::from([
        (
            "cand-1",
            Box::pin(std::future::pending::<Result<PreparedBinding, ProxyError>>())
                as BindingHookFuture,
        ),
        (
            "cand-2",
            Box::pin(async {
                Ok(PreparedBinding {
                    binding: sample_binding("cand-2"),
                    resource: None,
                })
            }) as BindingHookFuture,
        ),
    ]);
    let mut timeout_scripts: HashMap<Instant, (Instant, Option<TimeoutOutcome>)> = HashMap::from([
        (
            start + Duration::from_secs(15),
            (start + Duration::from_secs(15), Some(Err(()))),
        ),
        (
            start + Duration::from_secs(30),
            (start + Duration::from_secs(15), None),
        ),
    ]);
    let clock_enter = Arc::clone(clock);
    let clock_exit = Arc::clone(clock);
    let clock_sidecar = Arc::clone(clock);
    let timeouts_write = Arc::clone(recorded_timeouts);
    let sidecar_write = Arc::clone(observed_sidecar);
    install_test_prepare_hooks(PrepareHooks {
        binding: Box::new(move |binding| {
            binding_scripts
                .remove(binding.binding_id.as_str())
                .expect("scripted binding future")
        }),
        sidecar: Box::new(move |_exe, binding, _sess, prepare_deadline| {
            let remaining = prepare_deadline.saturating_duration_since(*lock(&clock_sidecar));
            *lock(&sidecar_write) = Some((
                binding.binding_id.as_str().to_owned(),
                prepare_deadline,
                remaining,
            ));
            Box::pin(async { Err(SidecarError::Deadline) })
        }),
        timeout_enter: Box::new(move |deadline| {
            lock(&timeouts_write).push(deadline);
            let (next_now, outcome) = timeout_scripts
                .remove(&deadline)
                .expect("unexpected or repeated prepare timeout deadline");
            *lock(&clock_enter) = next_now;
            outcome
        }),
        timeout_exit: Box::new(move || {
            *lock(&clock_exit) += Duration::from_secs(6);
        }),
    })
}

#[tokio::test]
async fn prepare_stage_forwards_remaining_prepare_deadline_to_sidecar_and_advances_to_second_candidate(
) {
    let _lock = TEST_PREPARE_LOCK.lock().await;
    let (_dir, mut actor, _abort_tx, _shutdown_tx) = make_test_actor();
    let start = Instant::now();
    let clock = Arc::new(Mutex::new(start));
    let clock_read = Arc::clone(&clock);
    let recorded_timeouts = Arc::new(Mutex::new(Vec::new()));
    let observed_sidecar = Arc::new(Mutex::new(None));
    let _hooks = scripted_prepare_hooks(start, &clock, &recorded_timeouts, &observed_sidecar);
    let mut attempted_ids = Vec::new();
    let session = SessionKey {
        generation: 1,
        network_epoch: 0,
    };

    let _ = try_candidates_with_budgets_at(
        &mut (&mut actor, &mut attempted_ids),
        vec![sample_binding("cand-1"), sample_binding("cand-2")],
        start + Duration::from_secs(75),
        move || *clock_read.lock().unwrap_or_else(|p| p.into_inner()),
        |_| VK_TIMING,
        |(actor, attempted), binding, deadlines| {
            Box::pin(async move {
                attempted.push(binding.binding_id.as_str().to_owned());
                actor
                    .prepare_relay_candidate(
                        Path::new("/usr/lib/fracture/fracture-relay"),
                        session,
                        &binding,
                        deadlines,
                    )
                    .await
                    .err()
                    .expect("scripted sidecar deadline returns candidate outcome")
            })
        },
    )
    .await;

    let timeouts = lock(&recorded_timeouts).clone();
    let sidecar = lock(&observed_sidecar).clone();
    assert_eq!(attempted_ids, vec!["cand-1", "cand-2"]);
    assert_eq!(
        timeouts,
        vec![
            start + Duration::from_secs(15),
            start + Duration::from_secs(30),
        ]
    );
    assert_eq!(
        sidecar,
        Some((
            "cand-2".to_owned(),
            start + Duration::from_secs(30),
            Duration::from_secs(9),
        ))
    );
}
