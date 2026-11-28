//! Profile-to-manifest matching, transport path planning, and pure loopback
//! outbound patching (`apply_path`).

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::canonical::{subscription_digest, IneligibleReason, RelayEligibility};
use super::manifest::{BindingV1, Digest256, ManifestV1, PublisherId};
use super::{RelayError, MAX_MANIFEST_TTL_SECS};
use crate::consts::net::LOOPBACK_HOST;
use crate::xray::connect::{profile_identity, ProfileIdentity};

/// Transport selection policy for a profile (`integration.md` C4).
///
/// Missing field defaults to `Auto` with an empty override list (equivalent to
/// direct when no bindings are announced).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum TransportPolicy {
    Direct,
    Auto {
        #[serde(default)]
        ordered_binding_ids: Vec<PublisherId>,
    },
    Require {
        binding_id: PublisherId,
    },
}

impl Default for TransportPolicy {
    fn default() -> Self {
        Self::Auto {
            ordered_binding_ids: Vec::new(),
        }
    }
}

/// Concrete candidate path evaluated during connection establishment.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RelayPath {
    Direct,
    Relay { binding_id: PublisherId },
}

/// Runtime lease handle handed to [`apply_path`] once a relay adapter is ready.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PreparedRelay {
    pub generation: u64,
    pub lease_id: String,
    pub loopback_port: u16,
    #[serde(default)]
    pub physical_endpoints: Vec<String>,
}

/// Uniquely matched manifest profile entry with unexpired bindings in
/// preference order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchedProfile {
    pub node_id: PublisherId,
    pub profile_identity: Digest256,
    pub outbound_digest: Digest256,
    pub transports: Vec<BindingV1>,
}

/// Matches a profile against a validated [`ManifestV1`] and raw subscription
/// body bytes.
///
/// Enforces contract v1 rules:
/// - `manifest.subscription_digest` must equal SHA-256 of `raw_subscription_body`.
/// - `manifest.expires_at` must be strictly greater than `now_unix`.
/// - Matching uses ONLY the `(profile_identity, outbound_digest)` pair (never
///   array index, display name, public IP, or panel position).
/// - Requires a unique match: `> 1` matching entries returns
///   [`RelayError::AmbiguousProfileMatch`].
/// - Filters `transports` to unexpired entries (`binding.expires_at > now_unix`),
///   preserving publisher preference order.
pub fn match_profile_bindings(
    manifest: &ManifestV1,
    raw_subscription_body: &[u8],
    identity: &ProfileIdentity,
    expected_outbound_digest: &Digest256,
    now_unix: i64,
) -> Result<Option<MatchedProfile>, RelayError> {
    let body_digest = subscription_digest(raw_subscription_body);
    match_profile_bindings_by_digest(
        manifest,
        &body_digest,
        identity,
        expected_outbound_digest,
        now_unix,
    )
}

/// Matches against a digest previously computed from the exact response bytes.
pub fn match_profile_bindings_by_digest(
    manifest: &ManifestV1,
    verified_subscription_digest: &Digest256,
    identity: &ProfileIdentity,
    expected_outbound_digest: &Digest256,
    now_unix: i64,
) -> Result<Option<MatchedProfile>, RelayError> {
    if verified_subscription_digest != &manifest.subscription_digest {
        return Err(RelayError::SubscriptionDigestMismatch);
    }
    if manifest.expires_at <= now_unix {
        return Err(RelayError::ManifestExpired {
            expires_at: manifest.expires_at,
            now_unix,
        });
    }
    if manifest.expires_at > now_unix.saturating_add(MAX_MANIFEST_TTL_SECS) {
        return Err(RelayError::ManifestExpiryExceedsMaxTtl {
            expires_at: manifest.expires_at,
            now_unix,
            max_ttl_secs: MAX_MANIFEST_TTL_SECS,
        });
    }

    let mut matches = manifest.profiles.iter().filter(|entry| {
        entry.profile_identity.as_str() == identity.as_str()
            && &entry.outbound_digest == expected_outbound_digest
    });

    let Some(first) = matches.next() else {
        return Ok(None);
    };
    let extra = matches.count();
    if extra > 0 {
        return Err(RelayError::AmbiguousProfileMatch { count: 1 + extra });
    }

    // Effective deadline for every binding is min(manifest.expires_at, binding.expires_at).
    let transports = first
        .transports
        .iter()
        .filter(|b| b.expires_at > now_unix)
        .map(|b| {
            let mut clamped = b.clone();
            clamped.expires_at = clamped.expires_at.min(manifest.expires_at);
            clamped
        })
        .collect();

    Ok(Some(MatchedProfile {
        node_id: first.node_id.clone(),
        profile_identity: first.profile_identity.clone(),
        outbound_digest: first.outbound_digest.clone(),
        transports,
    }))
}

/// Plans the ordered candidate paths for a profile given its [`TransportPolicy`],
/// optional [`MatchedProfile`], and static [`RelayEligibility`].
///
/// - `Direct`: always `[RelayPath::Direct]`.
/// - `Auto`: `[RelayPath::Direct]` followed by eligible matched bindings in
///   configured or manifest preference order.
/// - `Require(binding_id)`: fails BEFORE adapter start if profile is ineligible
///   or `binding_id` is absent from `matched`.
pub fn plan_relay_paths(
    policy: &TransportPolicy,
    matched: Option<&MatchedProfile>,
    eligibility: &RelayEligibility,
) -> Result<Vec<RelayPath>, RelayError> {
    match policy {
        TransportPolicy::Direct => Ok(vec![RelayPath::Direct]),
        TransportPolicy::Auto {
            ordered_binding_ids,
        } => {
            let mut paths = vec![RelayPath::Direct];
            if !eligibility.is_eligible() {
                return Ok(paths);
            }
            let Some(matched) = matched else {
                return Ok(paths);
            };
            if ordered_binding_ids.is_empty() {
                for binding in &matched.transports {
                    paths.push(RelayPath::Relay {
                        binding_id: binding.binding_id.clone(),
                    });
                }
            } else {
                for id in ordered_binding_ids {
                    if matched.transports.iter().any(|b| &b.binding_id == id)
                        && !paths.iter().any(
                            |p| matches!(p, RelayPath::Relay { binding_id } if binding_id == id),
                        )
                    {
                        paths.push(RelayPath::Relay {
                            binding_id: id.clone(),
                        });
                    }
                }
            }
            Ok(paths)
        }
        TransportPolicy::Require { binding_id } => {
            if let RelayEligibility::Ineligible(reason) = eligibility {
                return Err(RelayError::IncompatibleProfile(reason.clone()));
            }
            let has_binding = matched.is_some_and(|m| {
                m.transports
                    .iter()
                    .any(|binding| &binding.binding_id == binding_id)
            });
            if !has_binding {
                return Err(RelayError::MissingRequiredBinding {
                    binding_id: binding_id.as_str().to_string(),
                });
            }
            Ok(vec![RelayPath::Relay {
                binding_id: binding_id.clone(),
            }])
        }
    }
}

/// Pure outbound patch (`integration.md` C4): applies `selected_path` to a built
/// profile outbound before physical interface binding.
///
/// For `RelayPath::Direct`: returns `profile_outbound` unchanged.
/// For `RelayPath::Relay`:
/// - Verifies `profile_identity(profile_outbound) == expected_identity`.
/// - Verifies relay invariants (single VLESS outbound, single `vnext`, REALITY,
///   `xhttp` without `downloadSettings` or `tcp`, no proxy chain).
/// - Replaces ONLY `settings.vnext[0].address` (`127.0.0.1`) and
///   `settings.vnext[0].port` (`prepared_relay.loopback_port`).
/// - Removes `streamSettings.sockopt.interface` if present (loopback dial must
///   never bind to a physical NIC).
/// - Leaves all other fields (`tag`, `uuid`, `flow`, REALITY, XHTTP, etc.)
///   byte-for-byte intact.
pub fn apply_path(
    profile_outbound: &Value,
    expected_identity: &ProfileIdentity,
    selected_path: &RelayPath,
    prepared_relay: Option<&PreparedRelay>,
) -> Result<Value, RelayError> {
    let actual_identity = profile_identity(profile_outbound).ok_or(RelayError::IdentityMismatch)?;
    if &actual_identity != expected_identity {
        return Err(RelayError::IdentityMismatch);
    }

    match selected_path {
        RelayPath::Direct => Ok(profile_outbound.clone()),
        RelayPath::Relay { .. } => {
            let relay = prepared_relay.ok_or(RelayError::InvalidPreparedRelay)?;
            if relay.loopback_port == 0 {
                return Err(RelayError::InvalidPreparedRelay);
            }
            validate_built_outbound_for_relay(profile_outbound)?;

            let mut patched = profile_outbound.clone();
            let vnext0 = patched
                .pointer_mut("/settings/vnext/0")
                .and_then(Value::as_object_mut)
                .ok_or(RelayError::IncompatibleProfile(
                    IneligibleReason::MultipleOrMissingEndpoints,
                ))?;
            vnext0.insert("address".to_string(), json!(LOOPBACK_HOST));
            vnext0.insert("port".to_string(), json!(relay.loopback_port));

            // Loopback dial must not carry an automatic physical sockopt.interface.
            if let Some(sockopt) = patched
                .pointer_mut("/streamSettings/sockopt")
                .and_then(Value::as_object_mut)
            {
                sockopt.remove("interface");
                if sockopt.is_empty() {
                    if let Some(stream) = patched
                        .get_mut("streamSettings")
                        .and_then(Value::as_object_mut)
                    {
                        stream.remove("sockopt");
                    }
                }
            }

            Ok(patched)
        }
    }
}

fn validate_built_outbound_for_relay(outbound: &Value) -> Result<(), RelayError> {
    if outbound.get("protocol").and_then(Value::as_str) != Some("vless") {
        return Err(RelayError::IncompatibleProfile(IneligibleReason::NotVless));
    }
    let Some(vnext) = outbound
        .pointer("/settings/vnext")
        .and_then(Value::as_array)
    else {
        return Err(RelayError::IncompatibleProfile(
            IneligibleReason::MultipleOrMissingEndpoints,
        ));
    };
    if vnext.len() != 1 {
        return Err(RelayError::IncompatibleProfile(
            IneligibleReason::MultipleOrMissingEndpoints,
        ));
    }
    if outbound
        .pointer("/proxySettings/tag")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty())
        || outbound
            .pointer("/streamSettings/sockopt/dialerProxy")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty())
    {
        return Err(RelayError::IncompatibleProfile(
            IneligibleReason::ProxyChain,
        ));
    }
    let security = outbound
        .pointer("/streamSettings/security")
        .and_then(Value::as_str)
        .unwrap_or("none");
    if security != "reality" {
        return Err(RelayError::IncompatibleProfile(
            IneligibleReason::UnsupportedSecurity(security.to_string()),
        ));
    }
    let network = outbound
        .pointer("/streamSettings/network")
        .and_then(Value::as_str)
        .unwrap_or("tcp");
    match network {
        "tcp" => Ok(()),
        "xhttp" => {
            if outbound
                .pointer("/streamSettings/xhttpSettings/downloadSettings")
                .is_some()
                || outbound
                    .pointer("/streamSettings/xhttpSettings/extra/downloadSettings")
                    .is_some()
            {
                return Err(RelayError::IncompatibleProfile(
                    IneligibleReason::XhttpDownloadSettings,
                ));
            }
            if let Some(mode) = outbound
                .pointer("/streamSettings/xhttpSettings/mode")
                .and_then(Value::as_str)
            {
                if !matches!(mode, "" | "auto" | "stream-up") {
                    return Err(RelayError::IncompatibleProfile(
                        IneligibleReason::UnsupportedXhttpMode(mode.to_string()),
                    ));
                }
            }
            Ok(())
        }
        other => Err(RelayError::IncompatibleProfile(
            IneligibleReason::UnsupportedTransport(other.to_string()),
        )),
    }
}
