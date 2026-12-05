//! Hexagonal port definitions for bypass transport providers.
//!
//! Concrete provider descriptors live in [`crate::relay::providers`], runtime
//! binding preparers live in adapter crates (e.g. `relay-auth`), and lookup /
//! lifecycle gating goes through [`crate::relay::registry::ProviderRegistry`].

use serde::{Deserialize, Serialize};

use super::RelayProvider;

pub mod preparer;

pub use preparer::{BindingPreparer, BoxFuture, NoopPreparer, PreparedBinding, SessionResource};

/// Operational lifecycle state of a registered bypass provider.
///
/// Retiring a broken or blocked bypass is a single lifecycle transition to
/// [`Self::Disabled`] (or via `FRACTURE_DISABLED_PROVIDERS`) without modifying
/// connection orchestration or the wire envelope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderLifecycle {
    /// Healthy and selectable for new sessions.
    Active,
    /// Still runnable while migrating away; surfaces deprecation metadata.
    Deprecated,
    /// Retired or kill-switched; never selected or started for new sessions.
    Disabled,
}

/// Authentication requirement before a provider binding can be prepared.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProviderAuthRequirement {
    /// No end-user account sign-in is required (credentials are operator-issued).
    None,
    /// Requires a signed-in user OAuth session (e.g. `"vk"`).
    UserOAuth { account_kind: &'static str },
}

/// Per-provider timing and probing policy owned in one place instead of
/// scattered `match provider` blocks across desktop and Android.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderTimingPolicy {
    /// Total connect attempt budget for this provider on Desktop (seconds).
    pub connect_budget_secs: u64,
    /// Sidecar / mobile adapter prepare budget (milliseconds).
    pub prepare_budget_ms: u64,
    /// Egress verification timeout once the loopback listener is up (milliseconds).
    pub egress_probe_timeout_ms: u64,
    /// Whether sustained bulk speed probing must run serially instead of
    /// competing with small-target probes (e.g. rate-limited TURN allocations).
    pub use_serial_bulk_probe: bool,
}

/// Immutable metadata describing one registered bypass provider adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderDescriptor {
    pub id: &'static str,
    pub provider: RelayProvider,
    pub display_label: &'static str,
    pub lifecycle: ProviderLifecycle,
    pub supported_wires: &'static [u32],
    pub auth: ProviderAuthRequirement,
    pub timing: ProviderTimingPolicy,
    /// Tie-breaking preference rank (lower value = higher priority).
    pub priority_rank: u8,
}
