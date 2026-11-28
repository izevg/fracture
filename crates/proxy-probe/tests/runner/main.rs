//! Runner behaviour against a local SOCKS5 relay and scripted origins.

mod fake;

use std::time::Duration;

use fake::{spawn_origin, spawn_socks, Reply, PASS, USER};
use proxy_core::xray::connect::{CandidateResult, ProbeErrorKind, ProbeTarget, ProbeTargetKind};
use proxy_probe::{run_probe, ProbeEndpoint, ProbeLimits};

const BULK_BYTES: u64 = 64 * 1024;

fn leak(url: String) -> &'static str {
    Box::leak(url.into_boxed_str())
}

fn small(port: u16, expect: Option<u16>) -> ProbeTarget {
    ProbeTarget {
        url: leak(format!("http://127.0.0.1:{port}/small")),
        kind: ProbeTargetKind::Small,
        expect_status: expect,
        min_bytes: None,
    }
}

fn bulk(port: u16) -> ProbeTarget {
    ProbeTarget {
        url: leak(format!("http://127.0.0.1:{port}/bulk")),
        kind: ProbeTargetKind::Bulk,
        expect_status: Some(200),
        min_bytes: Some(BULK_BYTES),
    }
}

fn endpoint(index: u8, socks_port: u16) -> ProbeEndpoint {
    ProbeEndpoint {
        index,
        socks_port,
        user: USER.into(),
        pass: PASS.into(),
    }
}

fn limits(target_ms: u64) -> ProbeLimits {
    ProbeLimits {
        target_timeout: Duration::from_millis(target_ms),
        candidate_timeout: Duration::from_millis(target_ms),
        run_budget: Duration::from_secs(10),
        concurrency: 3,
    }
}

fn kinds(result: &CandidateResult) -> Vec<Option<ProbeErrorKind>> {
    result.targets.iter().map(|t| t.error_kind).collect()
}

#[tokio::test]
async fn healthy_candidate_passes_every_target() {
    let ok = spawn_origin(Reply::Full {
        status: 200,
        body_len: 0,
    })
    .await;
    let big = spawn_origin(Reply::Full {
        status: 200,
        body_len: BULK_BYTES as usize,
    })
    .await;
    let socks = spawn_socks().await;
    let results = run_probe(
        &[endpoint(0, socks)],
        &[small(ok, Some(200)), bulk(big)],
        limits(3_000),
    )
    .await;
    assert_eq!(results.len(), 1);
    assert!(results[0].targets.iter().all(|t| t.ok), "{results:?}");
    assert_eq!(results[0].targets[1].bytes, BULK_BYTES);
}

#[tokio::test]
async fn any_status_counts_when_none_is_expected_and_wrong_status_fails() {
    let teapot = spawn_origin(Reply::Full {
        status: 418,
        body_len: 0,
    })
    .await;
    let socks = spawn_socks().await;
    let results = run_probe(
        &[endpoint(0, socks)],
        &[small(teapot, None), small(teapot, Some(200))],
        limits(3_000),
    )
    .await;
    assert!(results[0].targets[0].ok);
    assert_eq!(results[0].targets[0].status, Some(418));
    assert!(!results[0].targets[1].ok);
    assert_eq!(
        results[0].targets[1].error_kind,
        Some(ProbeErrorKind::HttpStatus)
    );
}

#[tokio::test]
async fn bulk_that_ends_early_is_a_short_read() {
    let big = spawn_origin(Reply::Short {
        declared: BULK_BYTES as usize,
        sent: 16 * 1024,
    })
    .await;
    let socks = spawn_socks().await;
    let results = run_probe(&[endpoint(0, socks)], &[bulk(big)], limits(3_000)).await;
    let target = &results[0].targets[0];
    assert!(!target.ok);
    assert_eq!(target.error_kind, Some(ProbeErrorKind::ShortRead));
    assert!(target.bytes < BULK_BYTES);
}

#[tokio::test]
async fn bulk_without_min_bytes_is_rejected_without_io() {
    let origin = spawn_origin(Reply::Full {
        status: 200,
        body_len: BULK_BYTES as usize,
    })
    .await;
    let socks = spawn_socks().await;
    let target = ProbeTarget {
        min_bytes: None,
        ..bulk(origin)
    };
    let results = run_probe(&[endpoint(0, socks)], &[target], limits(3_000)).await;
    let result = &results[0].targets[0];
    assert!(!result.ok);
    assert_eq!(result.error_kind, Some(ProbeErrorKind::Other));
    assert_eq!(result.bytes, 0);
}

#[tokio::test]
async fn silent_origin_times_out_as_read_timeout() {
    let silent = spawn_origin(Reply::Silent).await;
    let socks = spawn_socks().await;
    let started = std::time::Instant::now();
    let results = run_probe(&[endpoint(0, socks)], &[small(silent, None)], limits(400)).await;
    assert!(!results[0].targets[0].ok);
    assert_eq!(
        results[0].targets[0].error_kind,
        Some(ProbeErrorKind::ReadTimeout)
    );
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[tokio::test]
async fn nothing_listening_on_the_socks_port_is_refused() {
    let ok = spawn_origin(Reply::Full {
        status: 200,
        body_len: 0,
    })
    .await;
    let dead = {
        let probe = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        probe.local_addr().expect("addr").port()
    };
    let results = run_probe(&[endpoint(0, dead)], &[small(ok, None)], limits(3_000)).await;
    assert_eq!(kinds(&results[0]), vec![Some(ProbeErrorKind::ProxyRefused)]);
}

#[tokio::test]
async fn wrong_credentials_fail_and_results_keep_endpoint_order() {
    let ok = spawn_origin(Reply::Full {
        status: 200,
        body_len: 0,
    })
    .await;
    let socks = spawn_socks().await;
    let mut bad = endpoint(1, socks);
    bad.pass = "wrong".into();
    let results = run_probe(
        &[bad, endpoint(0, socks)],
        &[small(ok, None)],
        limits(3_000),
    )
    .await;
    assert_eq!(
        results.iter().map(|r| r.index).collect::<Vec<_>>(),
        vec![0, 1]
    );
    assert!(results[0].targets[0].ok);
    assert!(!results[1].targets[0].ok);
}

#[tokio::test]
async fn run_budget_fails_unfinished_candidates_without_hanging() {
    let silent = spawn_origin(Reply::Silent).await;
    let socks = spawn_socks().await;
    let mut tight = limits(5_000);
    tight.run_budget = Duration::from_millis(300);
    let started = std::time::Instant::now();
    let results = run_probe(&[endpoint(0, socks)], &[small(silent, None)], tight).await;
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(results.len(), 1);
    assert!(!results[0].targets[0].ok);
}
