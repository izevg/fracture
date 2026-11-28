use std::time::Duration;

use proxy_core::relay::RelayProvider;
use proxy_core::xray::connect::{Candidate, CandidateOrigin, ConnectOverlay, PROBE_TARGETS};
use proxy_probe::{ProbeEndpoint, ProbeLimits};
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
pub(crate) async fn verify(port: u16, provider: RelayProvider, deadline: Instant) -> bool {
    let candidate = Candidate {
        index: 0,
        overlay: ConnectOverlay::default(),
        origin: CandidateOrigin::Profile,
    };
    let endpoint = ProbeEndpoint::open(0, port);
    let result = match provider {
        RelayProvider::TelemostSfu => {
            vec![proxy_probe::run_serial_session_probe(&endpoint, deadline).await]
        }
        RelayProvider::VkTurn => {
            proxy_probe::run_probe(&[endpoint], PROBE_TARGETS, ProbeLimits::fast_path()).await
        }
    };
    crate::connect::report::log_run(
        "relay_egress",
        &[candidate],
        &result,
        crate::connect::report::SESSION_EGRESS_RULE,
    );
    crate::connect::egress_passes(&result)
}
