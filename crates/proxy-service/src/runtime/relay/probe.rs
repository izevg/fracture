use std::time::Duration;

use proxy_core::relay::RelayProvider;
use proxy_core::xray::connect::{Candidate, CandidateOrigin, ConnectOverlay};
use proxy_probe::ProbeEndpoint;
use tokio::time::Instant;

use crate::runtime::engine::XrayEngine;

pub(crate) async fn wait_for_listener(engine: &XrayEngine, port: u16) -> bool {
    while engine.is_running() {
        if engine.is_listening(port).await && engine.is_running() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    false
}

/// Proves egress from the mixed listener that will serve the desktop session.
pub(crate) async fn verify(
    port: u16,
    _provider: RelayProvider,
    deadline: Instant,
) -> (bool, Option<proxy_core::xray::connect::CandidateResult>) {
    let candidate = Candidate {
        index: 0,
        overlay: ConnectOverlay::default(),
        origin: CandidateOrigin::Profile,
    };
    let endpoint = ProbeEndpoint::open(0, port);
    // Both VK Calls (TURN) and Telemost (SFU) multiplex over a single DTLS/KCP
    // relay stream; serial probing avoids starving the 256 KiB bulk check.
    let result = vec![proxy_probe::run_serial_session_probe(&endpoint, deadline).await];
    crate::connect::report::log_run(
        "relay_egress",
        &[candidate],
        &result,
        crate::connect::report::SESSION_EGRESS_RULE,
    );
    let passed = crate::connect::egress_passes(&result);
    (passed, result.into_iter().next())
}
