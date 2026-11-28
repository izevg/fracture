//! Profile feature catalog and subscription capability aggregation.
//!
//! Computes typed descriptors from parsed VLESS parameters without exposing secrets.

use serde::{Deserialize, Serialize};

use crate::error::{IpcErrorKind, ProxyError};

mod capabilities;
mod descriptor;
#[cfg(test)]
mod tests;

pub use capabilities::{
    aggregate_subscription_capabilities, apply_platform_vpn_permission_gates,
    apply_runtime_capability_gates, preferred_supported_profile_tag, resolve_selected_profile_tag,
    supported_profile_tags, validate_profile_selection,
};
pub use descriptor::{
    build_profile_descriptor_from_vless_params, display_name_from_vless_url,
    profile_features_for_descriptor,
};

/// Application-layer protocol for a subscription profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum ProfileProtocol {
    Vless,
}

/// Transport layer used by a VLESS profile (mirrors [`crate::vless::VlessKind`] coverage).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum ProfileTransport {
    Tcp,
    Xhttp,
    Ws,
}

/// TLS/Reality/none classification for a profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum ProfileSecurity {
    None,
    Tls,
    Reality,
}

/// Feature flags derived from profile transport/security or platform/runtime capabilities.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum ProfileFeature {
    FlowVision,
    TransportXhttp,
    TransportWs,
    SecurityReality,
    SecurityTls,
    MaskingFinalmaskRuntime,
    ClientFragmentDirect,
    CustomOverlay,
    RoutingRules,
    TunPerApp,
    KillSwitch,
}

impl ProfileFeature {
    /// All feature variants in stable order for aggregation.
    pub const ALL: [Self; 11] = [
        Self::FlowVision,
        Self::TransportXhttp,
        Self::TransportWs,
        Self::SecurityReality,
        Self::SecurityTls,
        Self::MaskingFinalmaskRuntime,
        Self::ClientFragmentDirect,
        Self::CustomOverlay,
        Self::RoutingRules,
        Self::TunPerApp,
        Self::KillSwitch,
    ];

    /// UI/product scope: where capability decisions come from.
    pub fn scope(self) -> FeatureScope {
        match self {
            Self::TunPerApp | Self::KillSwitch | Self::RoutingRules => FeatureScope::ClientOnly,
            Self::FlowVision
            | Self::TransportXhttp
            | Self::TransportWs
            | Self::SecurityReality
            | Self::SecurityTls => FeatureScope::ServerShouldSupport,
            Self::MaskingFinalmaskRuntime | Self::ClientFragmentDirect | Self::CustomOverlay => {
                FeatureScope::ClientRuntime
            }
        }
    }
}

/// Product grouping for feature catalogs (client vs subscription vs runtime).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum FeatureScope {
    /// Pure client settings (VPN permission / local routing); not derived from VLESS.
    ClientOnly,
    /// Present when the subscription/server profile advertises the capability.
    ServerShouldSupport,
    /// Client-side, but gated by runtime (Xray version) and/or local overlays.
    ClientRuntime,
}

/// Availability state for a feature in UI or config gates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum FeatureState {
    Available,
    Disabled,
    RequiresPermission,
    RequiresProfile,
    RequiresRuntime,
    Unsupported,
}

/// Origin of a feature availability decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum FeatureSource {
    Profile,
    Platform,
    Runtime,
    Subscription,
}

/// Redacted, UI-safe summary of one parsed subscription profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ProfileDescriptor {
    pub tag: String,
    pub display_name: String,
    pub protocol: ProfileProtocol,
    pub transport: ProfileTransport,
    pub security: ProfileSecurity,
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flow: Option<String>,
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub xhttp_mode: Option<String>,
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sni: Option<String>,
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default)]
    pub features: Vec<ProfileFeature>,
    #[serde(default)]
    pub warnings: Vec<String>,
    pub supported: bool,
}

/// Single feature gate with user-facing reason and next action hints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct FeatureAvailability {
    pub feature: ProfileFeature,
    pub state: FeatureState,
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_action: Option<String>,
    pub source: FeatureSource,
}

/// Result of resolving a requested profile tag against subscription capabilities.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectedProfileResolution {
    pub tag: String,
    pub fallback_applied: bool,
    pub notice: Option<String>,
}

/// Subscription-wide capability snapshot for profile selection and settings gating.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct SubscriptionCapabilities {
    #[serde(default)]
    pub profiles: Vec<ProfileDescriptor>,
    #[serde(default)]
    pub supported_profile_count: u32,
    #[serde(default)]
    pub unsupported_profile_count: u32,
    #[serde(default)]
    pub aggregate_features: Vec<FeatureAvailability>,
    #[serde(default)]
    pub available_tuning_profiles: Vec<String>,
    #[serde(default)]
    pub skipped_errors: Vec<String>,
}
