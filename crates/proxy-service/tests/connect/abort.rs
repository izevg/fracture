//! Disconnect wins over a connect in flight (amend1 R6) and the overall resolve
//! deadline (R5 / D3). The actor is held busy by a driver that never answers.

use std::sync::atomic::Ordering;
use std::time::Duration;

use proxy_core::xray::connect::ConnectMethodSource;
use proxy_core::xray::tuning::TransportTuningProfile;
use proxy_core::{IpcCommand, IpcErrorKind, IpcResponse};
use proxy_ipc::PeerIdentity;

use super::actor::{call, harness_with, install, wait_for, Harness, Step};

fn is_cancelled(responses: &[IpcResponse]) -> bool {
    matches!(
        responses.last(),
        Some(IpcResponse::Error { error, .. }) if error.code == "engine.cancelled"
    )
}

async fn nothing_started(h: &Harness) {
    h.expect_starts(0).await;
    assert_eq!(
        h.enables.load(Ordering::SeqCst),
        0,
        "OS proxy never applied"
    );
    let status = h.handle.status();
    assert!(!status.engine.running && !status.proxy.enabled);
}

fn spawn_enable(h: &Harness) -> tokio::task::JoinHandle<Vec<IpcResponse>> {
    let handle = h.handle.clone();
    tokio::spawn(async move {
        handle
            .call(IpcCommand::EnableProxy, PeerIdentity::privileged_test())
            .await
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disconnect_during_a_hung_probe_drops_it_and_starts_no_session() {
    let h = harness_with(TransportTuningProfile::Off, vec![Step::Hang], None).await;
    install(&h).await;
    let enable = spawn_enable(&h);
    assert!(wait_for(|| h.driver.seen.lock().expect("seen").len() == 1).await);
    assert!(!h.driver.dropped.load(Ordering::SeqCst));

    let off = call(&h.handle, IpcCommand::Disconnect).await;
    assert!(matches!(off.last(), Some(IpcResponse::Ok)), "{off:?}");

    let enable = enable.await.expect("enable task");
    assert!(is_cancelled(&enable), "{enable:?}");
    assert!(
        h.driver.dropped.load(Ordering::SeqCst),
        "the probe future (and with it the probe core guard) was dropped"
    );
    nothing_started(&h).await;
    assert_eq!(h.handle.status().connect_method, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn connect_queued_behind_a_busy_actor_is_cancelled_by_a_later_disconnect() {
    let h = harness_with(TransportTuningProfile::Off, vec![Step::Hang], None).await;
    install(&h).await;
    let first = spawn_enable(&h);
    assert!(wait_for(|| h.driver.seen.lock().expect("seen").len() == 1).await);
    // Queued behind the first connect, which holds the actor.
    let queued = spawn_enable(&h);
    tokio::time::sleep(Duration::from_millis(150)).await;

    let off = call(&h.handle, IpcCommand::Disconnect).await;
    assert!(matches!(off.last(), Some(IpcResponse::Ok)), "{off:?}");

    assert!(is_cancelled(&first.await.expect("first")));
    let queued = queued.await.expect("queued");
    assert!(is_cancelled(&queued), "{queued:?}");
    assert_eq!(
        h.driver.seen.lock().expect("seen").len(),
        1,
        "the queued Connect never ran the carousel"
    );
    nothing_started(&h).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_connect_sent_after_the_disconnect_is_not_cancelled() {
    let h = harness_with(
        TransportTuningProfile::Off,
        vec![Step::Win(super::actor::frag())],
        None,
    )
    .await;
    install(&h).await;
    let off = call(&h.handle, IpcCommand::Disconnect).await;
    assert!(matches!(off.last(), Some(IpcResponse::Ok)), "{off:?}");
    let on = call(&h.handle, IpcCommand::EnableProxy).await;
    assert!(matches!(on.last(), Some(IpcResponse::Ok)), "{on:?}");
    h.expect_starts(1).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resolve_deadline_expiry_connects_with_the_profile_and_a_typed_warning() {
    let h = harness_with(
        TransportTuningProfile::Off,
        vec![Step::Hang],
        Some(Duration::from_millis(250)),
    )
    .await;
    install(&h).await;
    let on = call(&h.handle, IpcCommand::EnableProxy).await;
    assert!(
        matches!(on.last(), Some(IpcResponse::Ok)),
        "deadline expiry must not fail the connect: {on:?}"
    );
    assert!(h.driver.dropped.load(Ordering::SeqCst), "probe was dropped");
    h.expect_starts(1).await;
    assert!(
        !h.config_text().contains("\"tlshello\""),
        "profile verbatim"
    );
    let method = h.handle.status().connect_method.expect("method");
    assert_eq!(method.source, ConnectMethodSource::Profile);
    assert!(!method.probing);
    assert_eq!(
        method.error_kind,
        Some(IpcErrorKind::ConnectProbeUnavailable)
    );
    assert_eq!(
        h.last_error_code().await.as_deref(),
        Some("connect.resolve_deadline")
    );
}
