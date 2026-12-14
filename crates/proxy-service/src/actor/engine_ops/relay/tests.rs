use std::collections::VecDeque;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::time::Duration;

use proxy_core::relay::ProviderTimingPolicy;
use proxy_core::{IpcErrorKind, ProxyError};
use tokio::time::Instant;

use crate::runtime::relay::SidecarError;

use super::budget::{
    plan_candidate_deadlines, prepare_binding_with_deadline, try_candidates_with_budgets,
    verify_relay_egress, CandidateOutcome,
};
use super::executable::{
    filter_existing_relay_file, relay_executable_for_linux_service,
    relay_executable_for_macos_service, relay_executable_for_windows_service,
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
fn filter_existing_relay_file_returns_some_for_present_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let relay_path = dir.path().join("fracture-relay");
    std::fs::write(&relay_path, b"relay-binary").expect("write relay placeholder");

    let resolved = filter_existing_relay_file(Some(relay_path.clone()));

    assert_eq!(resolved, Some(relay_path));
}

#[test]
fn filter_existing_relay_file_returns_none_for_missing_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let missing_path = dir.path().join("fracture-relay");

    let resolved = filter_existing_relay_file(Some(missing_path));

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

async fn run_delayed_listener_probe(
    start: Instant,
    candidate_budget_ms: u64,
) -> Result<(), ProxyError> {
    verify_relay_egress(
        start + Duration::from_millis(120),
        start + Duration::from_millis(candidate_budget_ms),
        Duration::from_millis(200),
        std::future::pending::<SidecarError>(),
        async {
            tokio::time::sleep(Duration::from_millis(40)).await;
            true
        },
        |_egress_deadline| async {
            tokio::time::sleep(Duration::from_millis(180)).await;
            Ok::<_, ProxyError>(())
        },
    )
    .await
}

#[tokio::test]
async fn delayed_listener_does_not_consume_egress_probe_timeout() {
    let start = Instant::now();

    let outcome = run_delayed_listener_probe(start, 350).await;

    assert!(outcome.is_ok());
    assert!(start.elapsed() >= Duration::from_millis(210));
}

#[tokio::test]
async fn egress_probe_is_clamped_by_candidate_deadline() {
    let start = Instant::now();

    let err = run_delayed_listener_probe(start, 150)
        .await
        .expect_err("probe exceeding candidate deadline must fail");

    assert_eq!(err.kind, IpcErrorKind::EgressUnreachable);
    assert_eq!(err.code, "relay.deadline_exceeded");
    assert!(start.elapsed() < Duration::from_millis(210));
}

#[tokio::test]
async fn hanging_prepare_binding_times_out_at_prepare_deadline_and_advances_to_second_candidate() {
    type BindFuture = Pin<Box<dyn Future<Output = Result<(), ProxyError>> + Send>>;

    let start = Instant::now();
    let global_deadline = start + Duration::from_secs(4);
    let vk_timing = ProviderTimingPolicy {
        connect_budget_secs: 2,
        prepare_budget_ms: 80,
        egress_probe_timeout_ms: 200,
        use_serial_bulk_probe: true,
    };
    let mut scripted: VecDeque<BindFuture> = VecDeque::from([
        Box::pin(std::future::pending::<Result<(), ProxyError>>()) as BindFuture,
        Box::pin(async { Ok(()) }) as BindFuture,
    ]);
    let mut attempts = 0usize;

    let connected = tokio::time::timeout(
        Duration::from_secs(1),
        try_candidates_with_budgets(
            &mut attempts,
            vec![0u8, 1u8],
            global_deadline,
            |_| vk_timing,
            |attempt_count, _candidate, deadlines| {
                let bind_fut = scripted
                    .pop_front()
                    .expect("scripted prepare future for candidate");
                Box::pin(async move {
                    *attempt_count += 1;
                    prepare_binding_with_deadline(deadlines.prepare_deadline, bind_fut)
                        .await
                        .map_or_else(CandidateOutcome::Failed, |()| CandidateOutcome::Connected)
                })
            },
        ),
    )
    .await
    .expect("candidate loop must not hang past prepare budget")
    .expect("second candidate should connect after first prepare times out");

    assert!(connected);
    assert_eq!(attempts, 2);
    assert!(start.elapsed() < Duration::from_millis(800));
}
