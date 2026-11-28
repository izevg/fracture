//! Shared helpers for the proxy-service integration tests.
//!
//! Tests in one binary run on parallel threads, so they must never touch process-global
//! env (`FRACTURE_XRAY`, `FRACTURE_STATE_DIR`): each test builds its own engine and state dir (`InnerState::with_paths`).
#![allow(dead_code)]

use std::path::PathBuf;

use proxy_core::AppConfig;
use proxy_service::runtime::engine::XrayEngine;

mod ports;
pub(crate) use ports::reserve_inbound;

/// Engine on a test-owned xray binary, writing to the config's xray config path.
pub fn engine(xray: PathBuf, config: &AppConfig) -> XrayEngine {
    let path = config
        .xray_config_path
        .as_ref()
        .expect("test config sets xray_config_path");
    XrayEngine::new(xray, PathBuf::from(path))
}

/// A free loopback port nothing listens on (ephemeral bind, then released).
pub async fn free_port() -> u16 {
    reserve_inbound().await.local_addr().expect("addr").port()
}

/// Egress gate that always passes: tests that are not about the gate need no network.
pub struct PassingEgress;

impl proxy_service::connect::EgressGate for PassingEgress {
    fn check(
        &self,
        _port: u16,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = proxy_service::connect::EgressOutcome> + Send>,
    > {
        Box::pin(async { proxy_service::connect::EgressOutcome::pass() })
    }
}
