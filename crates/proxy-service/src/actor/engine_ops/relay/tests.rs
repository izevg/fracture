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
use proxy_core::ProxyError;
use tokio::time::Instant;

use crate::actor::{desktop_relay_executable, set_test_relay_resolver, TEST_RELAY_RESOLVER_LOCK};
use crate::runtime::relay::{SessionKey, SidecarError};

use super::budget::{
    finalize_verify_outcome, plan_candidate_deadlines, run_verify_with_cancel,
    try_candidates_with_budgets_at, verify_relay_egress_with_clock, CandidateOutcome,
    VerifyAttachTiming,
};
use super::executable::{
    filter_existing_relay_file, relay_executable_for_linux_service,
    relay_executable_for_macos_service, relay_executable_for_windows_service,
};
use super::{prepare_candidate_stage, PrepareStageContext};

#[test]
fn macos_unsigned_service_resolves_privileged_relay_helper() {
    let resolved = relay_executable_for_macos_service(Path::new("/usr/local/bin/fracture-service"));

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
    let resolved =
        relay_executable_for_windows_service(Path::new(r"C:\Program Files\Fracture\bin\other.exe"));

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
fn linux_relay_resolution_accepts_usr_bin() {
    let resolved = relay_executable_for_linux_service(Path::new("/usr/bin/fracture-service"));

    assert_eq!(resolved, Some(PathBuf::from("/usr/bin/fracture-relay")));
}

#[test]
fn linux_relay_resolution_accepts_usr_libexec_fracture() {
    let resolved =
        relay_executable_for_linux_service(Path::new("/usr/libexec/fracture/fracture-service"));

    assert_eq!(
        resolved,
        Some(PathBuf::from("/usr/libexec/fracture/fracture-relay"))
    );
}

#[test]
fn linux_relay_resolution_accepts_usr_local_bin() {
    let resolved = relay_executable_for_linux_service(Path::new("/usr/local/bin/fracture-service"));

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
    let resolved = relay_executable_for_linux_service(Path::new("/usr/lib/fracture/not-service"));

    assert_eq!(resolved, None);
}

#[test]
fn filter_existing_relay_file_refreshes_when_sidecar_is_installed_later() {
    let dir = tempfile::tempdir().expect("tempdir");
    let relay_path = dir.path().join("fracture-relay");

    let before_install = filter_existing_relay_file(Some(relay_path.clone()));
    std::fs::write(&relay_path, b"relay-binary").expect("write relay placeholder");
    let after_install = filter_existing_relay_file(Some(relay_path.clone()));

    assert_eq!(before_install, None);
    assert_eq!(after_install, Some(relay_path));
}

#[tokio::test(flavor = "current_thread")]
async fn slow_blocking_relay_lookup_does_not_stall_independent_executor_task() {
    let _guard = TEST_RELAY_RESOLVER_LOCK.lock().await;
    let (started_tx, started_rx) = tokio::sync::oneshot::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::sync_channel::<()>(1);
    let expected = PathBuf::from("/usr/lib/fracture/fracture-relay");
    let returned = expected.clone();
    set_test_relay_resolver(move || {
        let _ = started_tx.send(());
        release_rx
            .recv_timeout(Duration::from_millis(200))
            .ok()
            .map(|()| returned)
    });

    let lookup = tokio::spawn(desktop_relay_executable());
    let release = tokio::spawn(async move {
        let _ = started_rx.await;
        let _ = release_tx.send(());
        42u8
    });
    let (resolved, independent) = tokio::join!(lookup, release);

    assert_eq!(independent.expect("task joins"), 42);
    assert_eq!(resolved.expect("lookup task joins"), Some(expected));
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
fn plan_candidate_deadlines_returns_none_when_no_candidates_remain() {
    let now = Instant::now();
    let global_deadline = now + Duration::from_secs(75);
    let timing = ProviderTimingPolicy {
        connect_budget_secs: 35,
        prepare_budget_ms: 15_000,
        egress_probe_timeout_ms: 20_000,
        use_serial_bulk_probe: true,
    };

    let deadlines = plan_candidate_deadlines(now, global_deadline, timing, 0);

    assert_eq!(deadlines, None);
}

#[test]
fn plan_candidate_deadlines_clamps_short_global_window_and_reserves_egress_headroom() {
    let now = Instant::now();
    let global_deadline = now + Duration::from_secs(10);
    let timing = ProviderTimingPolicy {
        connect_budget_secs: 35,
        prepare_budget_ms: 15_000,
        egress_probe_timeout_ms: 20_000,
        use_serial_bulk_probe: true,
    };

    let deadlines = plan_candidate_deadlines(now, global_deadline, timing, 1)
        .expect("short positive window should plan deadlines");

    assert_eq!(deadlines.candidate_deadline, now + Duration::from_secs(10));
    assert_eq!(deadlines.prepare_deadline, now + Duration::from_secs(5));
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
    let start = Instant::now();
    let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel::<()>();
    let verify_task = run_verify_with_cancel(
        VerifyAttachTiming {
            listen_deadline: start + Duration::from_secs(5),
            candidate_deadline: start + Duration::from_secs(30),
            egress_probe_timeout: Duration::from_secs(20),
            now: Instant::now,
        },
        async move {
            let _ = cancel_rx.await;
        },
        std::future::pending::<SidecarError>(),
        wait_listener,
        verify,
    );
    let disconnect = async move {
        let _ = entered_rx.await;
        let _ = cancel_tx.send(());
    };
    let (raw_outcome, ()) = tokio::join!(verify_task, disconnect);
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

type ScriptedBindFuture =
    Pin<Box<dyn Future<Output = Option<Result<PreparedBinding, ProxyError>>> + Send>>;
type ScriptedTimeout = Box<
    dyn FnOnce(
            Instant,
            ScriptedBindFuture,
        ) -> Pin<
            Box<
                dyn Future<Output = Result<Option<Result<PreparedBinding, ProxyError>>, ()>> + Send,
            >,
        > + Send,
>;

fn scripted_prepare_candidates(
    clock: &Arc<Mutex<Instant>>,
    recorded_timeouts: &Arc<Mutex<HashMap<&'static str, Instant>>>,
) -> (
    HashMap<&'static str, ScriptedTimeout>,
    HashMap<&'static str, ScriptedBindFuture>,
) {
    let clock_cand1 = Arc::clone(clock);
    let clock_cand2 = Arc::clone(clock);
    let timeouts_cand1 = Arc::clone(recorded_timeouts);
    let timeouts_cand2 = Arc::clone(recorded_timeouts);
    let timeouts: HashMap<&'static str, ScriptedTimeout> = HashMap::from([
        (
            "cand-1",
            Box::new(move |deadline: Instant, _fut: ScriptedBindFuture| {
                Box::pin(async move {
                    timeouts_cand1
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .insert("cand-1", deadline);
                    *clock_cand1.lock().unwrap_or_else(|p| p.into_inner()) = deadline;
                    Err(())
                }) as Pin<Box<dyn Future<Output = _> + Send>>
            }) as ScriptedTimeout,
        ),
        (
            "cand-2",
            Box::new(move |deadline: Instant, fut: ScriptedBindFuture| {
                Box::pin(async move {
                    timeouts_cand2
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .insert("cand-2", deadline);
                    let out = fut.await;
                    let mut now = clock_cand2.lock().unwrap_or_else(|p| p.into_inner());
                    *now += Duration::from_secs(6);
                    Ok(out)
                }) as Pin<Box<dyn Future<Output = _> + Send>>
            }) as ScriptedTimeout,
        ),
    ]);
    let bindings: HashMap<&'static str, ScriptedBindFuture> = HashMap::from([
        (
            "cand-1",
            Box::pin(std::future::pending::<
                Option<Result<PreparedBinding, ProxyError>>,
            >()) as ScriptedBindFuture,
        ),
        (
            "cand-2",
            Box::pin(async { Some(Ok(sample_prepared_binding("cand-2"))) }) as ScriptedBindFuture,
        ),
    ]);
    (timeouts, bindings)
}

#[tokio::test]
async fn prepare_stage_forwards_remaining_prepare_deadline_to_sidecar_and_advances_to_second_candidate(
) {
    let start = Instant::now();
    let clock = Arc::new(Mutex::new(start));
    let clock_read = Arc::clone(&clock);
    let clock_sidecar = Arc::clone(&clock);
    let recorded_timeouts: Arc<Mutex<HashMap<&'static str, Instant>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let vk_timing = ProviderTimingPolicy {
        connect_budget_secs: 35,
        prepare_budget_ms: 15_000,
        egress_probe_timeout_ms: 20_000,
        use_serial_bulk_probe: true,
    };
    let (mut timeout_scripts, mut binding_scripts) =
        scripted_prepare_candidates(&clock, &recorded_timeouts);
    let (mut attempted_ids, mut sidecar_dl, mut sidecar_rem) = (Vec::new(), None, None);
    let session = SessionKey {
        generation: 1,
        network_epoch: 0,
    };

    let connected = try_candidates_with_budgets_at(
        &mut (&mut attempted_ids, &mut sidecar_dl, &mut sidecar_rem),
        vec!["cand-1", "cand-2"],
        start + Duration::from_secs(75),
        move || *clock_read.lock().unwrap_or_else(|p| p.into_inner()),
        |_| vk_timing,
        |(attempted, dl_slot, rem_slot), candidate_id, deadlines| {
            let timeout_fn = timeout_scripts.remove(candidate_id).expect("timeout");
            let bind_fut = binding_scripts.remove(candidate_id).expect("binding");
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
                let stage = prepare_candidate_stage(
                    ctx,
                    timeout_fn,
                    bind_fut,
                    |_exe, _binding, _sess, prepare_deadline| {
                        let now = *clock_sidecar.lock().unwrap_or_else(|p| p.into_inner());
                        captured_dl = Some(prepare_deadline);
                        captured_rem = Some(prepare_deadline.saturating_duration_since(now));
                        async { Some(Ok::<_, SidecarError>("sidecar-ready")) }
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

    let timeouts = recorded_timeouts.lock().unwrap_or_else(|p| p.into_inner());
    assert!(connected);
    assert_eq!(attempted_ids, vec!["cand-1", "cand-2"]);
    assert_eq!(
        timeouts.get("cand-1"),
        Some(&(start + Duration::from_secs(15)))
    );
    assert_eq!(
        timeouts.get("cand-2"),
        Some(&(start + Duration::from_secs(30)))
    );
    assert_eq!(sidecar_dl, Some(start + Duration::from_secs(30)));
    assert_eq!(sidecar_rem, Some(Duration::from_secs(9)));
}
