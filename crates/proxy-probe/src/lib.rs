//! Probe runner for the connection carousel (canon.connect-carousel C1/C5).
//!
//! The only crate that performs probe I/O. It never spawns processes: the caller
//! starts the probe core (proxy-core builds its config) and hands over the
//! loopback SOCKS endpoints. Requests use `socks5h`, so DNS resolves through the
//! candidate under test.

mod runner;
mod summary;
mod target;

use std::time::Duration;

use proxy_core::consts::net::LOOPBACK_HOST;
use proxy_core::xray::connect::probe::{
    PROBE_CANDIDATE_TIMEOUT_MS, PROBE_CONCURRENCY, PROBE_FAST_PATH_BUDGET_MS, PROBE_RUN_BUDGET_MS,
};

pub use runner::{
    probe_latency_ms, run_direct_benchmark_probe, run_probe, run_serial_benchmark_probe,
    run_serial_session_probe,
};
pub use summary::summarize;

/// Failure to set up a probe request (never a target outcome).
#[derive(Debug, thiserror::Error)]
pub enum ProbeError {
    #[error("probe HTTP client could not be built: {0}")]
    Client(#[from] reqwest::Error),
}

/// One loopback SOCKS inbound of the probe core.
#[derive(Clone, PartialEq, Eq)]
pub struct ProbeEndpoint {
    /// Candidate index (planner order).
    pub index: u8,
    pub socks_port: u16,
    /// Empty `user` = the inbound takes no credentials (see [`ProbeEndpoint::open`]).
    pub user: String,
    pub pass: String,
}

impl ProbeEndpoint {
    /// An inbound without authentication, e.g. the session's own mixed inbound.
    #[must_use]
    pub fn open(index: u8, socks_port: u16) -> Self {
        Self {
            index,
            socks_port,
            user: String::new(),
            pass: String::new(),
        }
    }

    pub(crate) fn proxy_url(&self) -> String {
        if self.user.is_empty() {
            return format!("socks5h://{LOOPBACK_HOST}:{}", self.socks_port);
        }
        format!(
            "socks5h://{}:{}@{LOOPBACK_HOST}:{}",
            self.user, self.pass, self.socks_port
        )
    }
}

// Hand-written: the per-run credentials must never reach logs.
impl std::fmt::Debug for ProbeEndpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProbeEndpoint")
            .field("index", &self.index)
            .field("socks_port", &self.socks_port)
            .finish_non_exhaustive()
    }
}

/// Time and parallelism limits for one run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProbeLimits {
    /// Cap for one target request.
    pub target_timeout: Duration,
    /// Cap for all targets of one candidate.
    pub candidate_timeout: Duration,
    /// Cap for the whole run; unfinished candidates fail.
    pub run_budget: Duration,
    /// Candidates probed concurrently.
    pub concurrency: usize,
}

impl ProbeLimits {
    /// Full carousel. canon.connect-carousel C5.
    #[must_use]
    pub fn full() -> Self {
        Self::with_budget(PROBE_RUN_BUDGET_MS)
    }

    /// Last-good only. canon.connect-carousel C7.
    #[must_use]
    pub fn fast_path() -> Self {
        Self::with_budget(PROBE_FAST_PATH_BUDGET_MS)
    }

    fn with_budget(budget_ms: u32) -> Self {
        let candidate = Duration::from_millis(u64::from(PROBE_CANDIDATE_TIMEOUT_MS));
        Self {
            target_timeout: candidate,
            candidate_timeout: candidate,
            run_budget: Duration::from_millis(u64::from(budget_ms)),
            concurrency: PROBE_CONCURRENCY,
        }
    }
}
