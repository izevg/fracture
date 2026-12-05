//! Shared wl-bypass relay contract v1: discovery validation, manifest parsing,
//! RFC 8785 canonical outbound digest, profile matching, path planning, and pure
//! loopback outbound patching.
//!
//! Pure domain logic only — no I/O, no runtime secrets storage, no OS calls.
//! Contract reference: `docs/architecture/wl-bypass/contract/manifest.md`.

use thiserror::Error;
use url::Url;

pub mod canonical;
pub mod manifest;
pub mod plan;
pub mod ports;
pub mod providers;
pub mod registry;

pub use canonical::{
    canonical_outbound_from_link, canonicalize_json_rfc8785, inspect_raw_panel_json_eligibility,
    inspect_raw_vless_eligibility, outbound_digest, profile_fingerprint_from_link,
    subscription_digest, IneligibleReason, ProfileFingerprint, RelayEligibility,
};
pub use manifest::{
    parse_manifest_v1, validate_revision_transition, BindingSummary, BindingV1, Digest256,
    ManifestV1, ParsedManifest, ProfileV1, ProviderParameters, PublisherId, RelayProvider,
    SkippedBinding, SkippedBindingReason, TelemostSfuParameters, TurnableClientRouteV087,
    TurnableRelayClientV087, VkTurnCredentials, VkTurnParameters, ML_KEM_768_ENCAPSULATION_KEY_LEN,
};
pub use plan::{
    apply_path, match_profile_bindings, plan_relay_paths, MatchedProfile, PreparedRelay, RelayPath,
    TransportPolicy,
};
pub use ports::{
    BindingPreparer, BoxFuture, NoopPreparer, PreparedBinding, ProviderAuthRequirement,
    ProviderDescriptor, ProviderLifecycle, ProviderTimingPolicy, SessionResource,
};
pub use registry::{ProviderRegistry, DISABLED_PROVIDERS_ENV};

/// Request header sent by Fracture on the first subscription GET to advertise
/// capability discovery support.
pub const FRACTURE_DISCOVERY_HEADER: &str = "Fracture-Discovery";

/// Value of [`FRACTURE_DISCOVERY_HEADER`] for contract v1.
pub const FRACTURE_DISCOVERY_VERSION: &str = "1";

/// Response header returned on the first subscription GET carrying an
/// origin-relative absolute path (with optional query) for the manifest GET.
pub const FRACTURE_CAPABILITIES_HEADER: &str = "Fracture-Capabilities";

/// Supported manifest schema version.
pub const MANIFEST_SCHEMA_VERSION_V1: u32 = 1;

/// Supported transport binding wire version.
pub const BINDING_WIRE_VERSION_V1: u32 = 1;

/// VK bindings carrying TURN credentials issued by the provider to the operator.
pub const VK_TURN_CREDENTIALS_WIRE_VERSION: u32 = 2;

/// Maximum allowed monotonic revision (`2^53 - 1`, IEEE 754 safe integer).
pub const MAX_MANIFEST_REVISION: u64 = (1u64 << 53) - 1;

/// Maximum allowed manifest TTL relative to `now_unix` (24 hours = 86,400 s).
pub const MAX_MANIFEST_TTL_SECS: i64 = 24 * 60 * 60;

/// Canonical outbound tag used when computing `outbound_digest` before overlay,
/// adapter selection, and interface binding.
pub const CANONICAL_OUTBOUND_TAG: &str = "proxy";

/// Typed errors for relay discovery, manifest parsing, matching, and patching.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RelayError {
    #[error("invalid subscription origin URL: {0}")]
    InvalidSubscriptionOrigin(&'static str),

    #[error("invalid Fracture-Capabilities header: {0}")]
    InvalidCapabilitiesUrl(&'static str),

    #[error("manifest JSON parse error: {0}")]
    ManifestJson(String),

    #[error("unsupported manifest schema_version: {0}")]
    UnsupportedSchemaVersion(u32),

    #[error("invalid manifest field `{field}`: {reason}")]
    InvalidManifestField {
        field: &'static str,
        reason: &'static str,
    },

    #[error("duplicate binding_id `{0}` in manifest")]
    DuplicateBindingId(String),

    #[error("manifest revision rollback: previous {previous}, incoming {incoming}")]
    RevisionRollback { previous: u64, incoming: u64 },

    #[error("manifest revision {revision} repeated with different bytes")]
    RevisionBytesMismatch { revision: u64 },

    #[error("manifest subscription_digest does not match raw subscription body")]
    SubscriptionDigestMismatch,

    #[error("manifest expired at {expires_at} (now {now_unix})")]
    ManifestExpired { expires_at: i64, now_unix: i64 },

    #[error(
        "manifest expires_at {expires_at} exceeds max TTL of {max_ttl_secs}s from now {now_unix}"
    )]
    ManifestExpiryExceedsMaxTtl {
        expires_at: i64,
        now_unix: i64,
        max_ttl_secs: i64,
    },

    #[error("ambiguous manifest match: {count} profiles match identity and outbound digest")]
    AmbiguousProfileMatch { count: usize },

    #[error("required relay binding `{binding_id}` is not available for this profile")]
    MissingRequiredBinding { binding_id: String },

    #[error("profile is not eligible for relay: {0}")]
    IncompatibleProfile(IneligibleReason),

    #[error("outbound profile_identity does not match expected identity")]
    IdentityMismatch,

    #[error("prepared relay is required with a non-zero loopback port")]
    InvalidPreparedRelay,

    #[error("JSON value cannot be canonicalized per RFC 8785: {0}")]
    NonCanonicalJson(&'static str),

    #[error("failed to build canonical VLESS outbound: {0}")]
    OutboundBuild(String),
}

/// Validates the `Fracture-Capabilities` header value against the configured
/// HTTPS subscription URL.
///
/// Enforces contract v1 rules:
/// - `subscription_url` must be HTTPS with a host and no userinfo.
/// - `capabilities_header` must be a single origin-relative absolute path with
///   optional query (starts with single `/`, not `//`), with no backslash,
///   no fragment (`#`), no control characters, and no whitespace.
/// - Resolved URL must remain HTTPS with the exact same origin and no userinfo
///   or fragment.
pub fn validate_capabilities_url(
    subscription_url: &str,
    capabilities_header: &str,
) -> Result<Url, RelayError> {
    let base = Url::parse(subscription_url)
        .map_err(|_| RelayError::InvalidSubscriptionOrigin("malformed URL"))?;
    if base.scheme() != "https" {
        return Err(RelayError::InvalidSubscriptionOrigin(
            "scheme must be https",
        ));
    }
    if base.host_str().is_none() {
        return Err(RelayError::InvalidSubscriptionOrigin("missing host"));
    }
    if !base.username().is_empty() || base.password().is_some() {
        return Err(RelayError::InvalidSubscriptionOrigin(
            "userinfo is forbidden",
        ));
    }

    if capabilities_header.is_empty() {
        return Err(RelayError::InvalidCapabilitiesUrl("header is empty"));
    }
    if capabilities_header
        .bytes()
        .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return Err(RelayError::InvalidCapabilitiesUrl(
            "control characters or whitespace are forbidden",
        ));
    }
    if !capabilities_header.starts_with('/') || capabilities_header.starts_with("//") {
        return Err(RelayError::InvalidCapabilitiesUrl(
            "must be an origin-relative absolute path with empty authority",
        ));
    }
    if capabilities_header.contains('\\') {
        return Err(RelayError::InvalidCapabilitiesUrl("backslash is forbidden"));
    }
    if capabilities_header.contains('#') {
        return Err(RelayError::InvalidCapabilitiesUrl("fragment is forbidden"));
    }
    let path_part = capabilities_header
        .split_once('?')
        .map_or(capabilities_header, |(p, _)| p);
    if path_part.contains("://") || path_part.contains('@') {
        return Err(RelayError::InvalidCapabilitiesUrl(
            "authority or userinfo in path is forbidden",
        ));
    }

    let resolved = base
        .join(capabilities_header)
        .map_err(|_| RelayError::InvalidCapabilitiesUrl("failed to resolve relative path"))?;

    if resolved.scheme() != "https" {
        return Err(RelayError::InvalidCapabilitiesUrl(
            "resolved scheme must be https",
        ));
    }
    if resolved.origin() != base.origin() {
        return Err(RelayError::InvalidCapabilitiesUrl(
            "resolved URL must keep exact subscription origin",
        ));
    }
    if !resolved.username().is_empty() || resolved.password().is_some() {
        return Err(RelayError::InvalidCapabilitiesUrl(
            "resolved URL must not contain userinfo",
        ));
    }
    if resolved.fragment().is_some() {
        return Err(RelayError::InvalidCapabilitiesUrl(
            "resolved URL must not contain fragment",
        ));
    }

    Ok(resolved)
}
