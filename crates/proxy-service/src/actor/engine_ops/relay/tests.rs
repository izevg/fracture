use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::time::Duration;

use proxy_core::relay::ProviderTimingPolicy;
use proxy_core::ProxyError;
use tokio::time::Instant;

use crate::runtime::relay::SidecarError;

use super::budget::{
    plan_candidate_deadlines, run_prepare_stage, try_candidates_with_budgets,
    verify_relay_egress_with_clock, CandidateOutcome, PrepareStageError,
};
use super::executable::{
    filter_existing_relay_file, relay_executable_for_linux_service,
    relay_executable_for_macos_service, relay_executable_for_windows_service,
    resolve_relay_executable_with,
};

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
    let (started_tx, started_rx) = tokio::sync::oneshot::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::sync_channel::<()>(1);
    let expected = PathBuf::from("/usr/lib/fracture/fracture-relay");
    let returned = expected.clone();

    let lookup = tokio::spawn(resolve_relay_executable_with(move || {
        let _ = started_tx.send(());
        let _ = release_rx.recv();
        Some(returned)
    }));
    started_rx
        .await
        .expect("blocking lookup worker should start");
    let independent = tokio::spawn(async { 42u8 }).await.expect("task joins");
    let _ = release_tx.send(());
    let resolved = lookup.await.expect("lookup task joins");

    assert_eq!(independent, 42);
    assert_eq!(resolved, Some(expected));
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

#[tokio::test]
async fn prepare_stage_uses_prepare_deadline_for_binding_and_sidecar_and_advances_to_second_candidate(
) {
    type BindFuture =
        Pin<Box<dyn Future<Output = Option<Result<&'static str, ProxyError>>> + Send>>;

    let start = Instant::now();
    let global_deadline = start + Duration::from_secs(75);
    let vk_timing = ProviderTimingPolicy {
        connect_budget_secs: 35,
        prepare_budget_ms: 40,
        egress_probe_timeout_ms: 20_000,
        use_serial_bulk_probe: true,
    };
    let mut binding_futures: HashMap<&'static str, BindFuture> = HashMap::from([
        (
            "cand-1",
            Box::pin(std::future::pending::<
                Option<Result<&'static str, ProxyError>>,
            >()) as BindFuture,
        ),
        (
            "cand-2",
            Box::pin(async { Some(Ok("cand-2-bound")) }) as BindFuture,
        ),
    ]);
    let mut attempted_ids: Vec<&'static str> = Vec::new();
    let mut observed_sidecar_deadline = None;
    let mut observed_candidate_deadlines = None;

    let connected = tokio::time::timeout(
        Duration::from_secs(1),
        try_candidates_with_budgets(
            &mut (
                &mut attempted_ids,
                &mut observed_sidecar_deadline,
                &mut observed_candidate_deadlines,
            ),
            vec!["cand-1", "cand-2"],
            global_deadline,
            |_| vk_timing,
            |(attempted, sidecar_dl, cand_dl), candidate_id, deadlines| {
                let bind_fut = binding_futures
                    .remove(candidate_id)
                    .expect("scripted binding future for candidate id");
                Box::pin(async move {
                    attempted.push(candidate_id);
                    let mut captured_sidecar_deadline = None;
                    let result =
                        run_prepare_stage(deadlines, bind_fut, |bound, prepare_deadline| {
                            captured_sidecar_deadline = Some(prepare_deadline);
                            async move { (bound, Some(Ok::<_, SidecarError>("sidecar-ready"))) }
                        })
                        .await;
                    match result {
                        Ok((_bound, _sidecar)) => {
                            **sidecar_dl = captured_sidecar_deadline;
                            **cand_dl = Some(deadlines);
                            CandidateOutcome::Connected
                        }
                        Err(PrepareStageError::Binding(error)) => CandidateOutcome::Failed(error),
                        Err(PrepareStageError::Sidecar { .. })
                        | Err(PrepareStageError::Cancelled(_)) => CandidateOutcome::Skip,
                    }
                })
            },
        ),
    )
    .await
    .expect("candidate loop must time out cand-1 at prepare_deadline, not candidate_deadline")
    .expect("second candidate should connect after cand-1 prepare times out");

    let cand2_deadlines = observed_candidate_deadlines.expect("cand-2 deadlines recorded");
    assert!(connected);
    assert_eq!(attempted_ids, vec!["cand-1", "cand-2"]);
    assert_eq!(
        observed_sidecar_deadline,
        Some(cand2_deadlines.prepare_deadline)
    );
    assert!(cand2_deadlines.prepare_deadline < cand2_deadlines.candidate_deadline);
}
