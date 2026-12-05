//! Wire types, strict schema parser, and revision transition checks for
//! `ManifestV1` (`docs/architecture/wl-bypass/contract/manifest.md`).

use std::collections::BTreeSet;
use std::fmt;

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use super::{
    RelayError, BINDING_WIRE_VERSION_V1, MANIFEST_SCHEMA_VERSION_V1, MAX_MANIFEST_REVISION,
    VK_TURN_CREDENTIALS_WIRE_VERSION,
};

/// Exact decoded byte length of an ML-KEM-768 encapsulation key (FIPS 203 / Go
/// `crypto/mlkem.EncapsulationKeySize768`).
pub const ML_KEM_768_ENCAPSULATION_KEY_LEN: usize = 1184;
const ML_KEM_768_MODULUS: u16 = 3329;
const ML_KEM_768_T_HAT_BYTES: usize = 1152;
const MAX_TURNABLE_PEERS: u16 = 64;

/// 64 lowercase hexadecimal characters representing a SHA-256 digest.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Digest256(String);

impl Digest256 {
    /// Parses and validates a 64-character lowercase SHA-256 hex string.
    pub fn parse(value: impl Into<String>) -> Result<Self, RelayError> {
        let s = value.into();
        if s.len() != 64
            || !s
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(RelayError::InvalidManifestField {
                field: "digest",
                reason: "must be 64 lowercase hex characters",
            });
        }
        Ok(Self(s))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Digest256 {
    type Error = RelayError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(value)
    }
}

impl From<Digest256> for String {
    fn from(value: Digest256) -> Self {
        value.0
    }
}

/// Non-empty ASCII identifier `[A-Za-z0-9_-]{1,64}` used for `node_id`,
/// `binding_id`, `route_id`, and `user_id`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct PublisherId(String);

impl PublisherId {
    /// Parses and validates an ASCII publisher identifier (1..=64 chars).
    pub fn parse(value: impl Into<String>) -> Result<Self, RelayError> {
        let s = value.into();
        if s.is_empty()
            || s.len() > 64
            || !s
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(RelayError::InvalidManifestField {
                field: "id",
                reason: "must be 1..=64 ASCII alphanumeric, '-' or '_' characters",
            });
        }
        Ok(Self(s))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for PublisherId {
    type Error = RelayError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(value)
    }
}

impl From<PublisherId> for String {
    fn from(value: PublisherId) -> Self {
        value.0
    }
}

/// Supported relay transport providers in contract v1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelayProvider {
    VkTurn,
    TelemostSfu,
}

impl RelayProvider {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::VkTurn => "vk_turn",
            Self::TelemostSfu => "telemost_sfu",
        }
    }
}

/// One tunnel route entry inside [`TurnableRelayClientV087::routes`], mirroring
/// `ClientRoute` from Turnable v0.8.7 (`docs/client/CONFIG.md`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnableClientRouteV087 {
    pub route_id: PublisherId,
    pub socket: String,
    pub transport: String,
}

/// Strict allowlist schema for `vk_turn.parameters.turnable_client`, mirroring
/// Turnable v0.8.7 `docs/client/CONFIG.md` (`pkg/relay/config.go`).
///
/// Intentionally omits `ports` and `name` (rejected via `deny_unknown_fields`)
/// so manifests cannot supply arbitrary local listen addresses or extraneous
/// display fields. Enforces `type == "relay"`, `platform_id == "vk.com"`,
/// valid `user_uuid`, non-empty `call_id`, exactly one TCP route, fixed
/// `gateway`, authenticated `proto` (`dtls` | `srtp`), `encryption`
/// (`handshake` | `full`), `peers >= 1`, and FIPS 203 ML-KEM-768 `pub_key`.
///
/// Redacts `user_uuid`, `call_id`, and `pub_key` in [`fmt::Debug`].
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnableRelayClientV087 {
    #[serde(rename = "type")]
    pub mode_type: String,
    pub platform_id: String,
    pub user_uuid: String,
    pub call_id: String,
    pub routes: Vec<TurnableClientRouteV087>,
    pub gateway: String,
    pub proto: String,
    pub encryption: String,
    pub peers: u16,
    pub pub_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cloak: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mask: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl fmt::Debug for TurnableRelayClientV087 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TurnableRelayClientV087")
            .field("mode_type", &self.mode_type)
            .field("platform_id", &self.platform_id)
            .field("user_uuid", &"[REDACTED]")
            .field("call_id", &"[REDACTED]")
            .field("routes", &self.routes)
            .field("gateway", &self.gateway)
            .field("proto", &self.proto)
            .field("encryption", &self.encryption)
            .field("peers", &self.peers)
            .field("pub_key", &"[REDACTED]")
            .field("cloak", &self.cloak)
            .field("mask", &self.mask)
            .field("name", &self.name)
            .finish()
    }
}

/// Parameters for `provider = "vk_turn"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VkTurnParameters {
    pub turnable_client: TurnableRelayClientV087,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_credentials: Option<VkTurnCredentials>,
}

/// Provider-issued authorization shared by one or more TURN-over-UDP servers.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VkTurnCredentials {
    pub address: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_addresses: Vec<String>,
    pub username: String,
    pub password: String,
    pub expires_at: i64,
}

impl fmt::Debug for VkTurnCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VkTurnCredentials")
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

/// Parameters for `provider = "telemost_sfu"`.
///
/// Redacts `room_uri`, `client_cert_pem`, and `client_key_pem` in [`fmt::Debug`].
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TelemostSfuParameters {
    pub room_uri: String,
    pub creator_spki_sha256: Digest256,
    pub client_cert_pem: String,
    pub client_key_pem: String,
}

impl fmt::Debug for TelemostSfuParameters {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TelemostSfuParameters")
            .field("room_uri", &"[REDACTED]")
            .field("creator_spki_sha256", &self.creator_spki_sha256)
            .field("client_cert_pem", &"[REDACTED]")
            .field("client_key_pem", &"[REDACTED]")
            .finish()
    }
}

/// Provider-specific parameters carried by [`BindingV1`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ProviderParameters {
    VkTurn(Box<VkTurnParameters>),
    TelemostSfu(TelemostSfuParameters),
}

/// Redacted summary safe for IPC status, settings, metrics, and logs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct BindingSummary {
    pub binding_id: PublisherId,
    pub provider: RelayProvider,
    pub wire_version: u32,
    pub expires_at: i64,
}

/// One transport binding entry inside [`ProfileV1`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BindingV1 {
    pub binding_id: PublisherId,
    pub wire_version: u32,
    pub expires_at: i64,
    pub provider: RelayProvider,
    pub parameters: ProviderParameters,
}

impl BindingV1 {
    /// Projects only the non-secret fields permitted in IPC status, metrics, and logs.
    #[must_use]
    pub fn redacted_summary(&self) -> BindingSummary {
        BindingSummary {
            binding_id: self.binding_id.clone(),
            provider: self.provider,
            wire_version: self.wire_version,
            expires_at: self.expires_at,
        }
    }
}

/// One profile entry inside [`ManifestV1`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileV1 {
    pub profile_identity: Digest256,
    pub outbound_digest: Digest256,
    pub node_id: PublisherId,
    pub transports: Vec<BindingV1>,
}

/// Validated publisher manifest v1.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestV1 {
    pub schema_version: u32,
    pub revision: u64,
    pub expires_at: i64,
    pub subscription_digest: Digest256,
    pub profiles: Vec<ProfileV1>,
}

/// Reason a single binding variant was skipped while keeping the manifest valid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkippedBindingReason {
    UnknownProvider(String),
    UnsupportedWireVersion(u32),
}

/// Diagnostic record for a skipped binding variant (no secrets).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedBinding {
    pub binding_id: Option<String>,
    pub reason: SkippedBindingReason,
}

/// Result of [`parse_manifest_v1`]: the validated manifest plus any skipped
/// unknown-provider / unknown-wire-version variants.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedManifest {
    pub manifest: ManifestV1,
    pub skipped_bindings: Vec<SkippedBinding>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawManifest {
    schema_version: u32,
    revision: u64,
    expires_at: i64,
    subscription_digest: String,
    profiles: Vec<RawProfile>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawProfile {
    profile_identity: String,
    outbound_digest: String,
    node_id: String,
    transports: Vec<RawBinding>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBinding {
    binding_id: String,
    wire_version: u32,
    expires_at: i64,
    provider: String,
    parameters: Value,
}

/// Parses and validates UTF-8 JSON bytes into [`ParsedManifest`].
///
/// Contract rules:
/// - Unknown `schema_version` rejects the entire document.
/// - Unknown `provider` or unsupported `wire_version` excludes only that
///   binding variant (recorded in `skipped_bindings`).
/// - `binding_id` must be unique across the entire manifest (including skipped
///   variants with valid IDs).
/// - `revision` must be in `1..=MAX_MANIFEST_REVISION` (`2^53 - 1`).
/// - Provider parameters are strictly validated against their v1 schema.
pub fn parse_manifest_v1(raw_bytes: &[u8]) -> Result<ParsedManifest, RelayError> {
    let raw: RawManifest =
        serde_json::from_slice(raw_bytes).map_err(|e| RelayError::ManifestJson(e.to_string()))?;

    if raw.schema_version != MANIFEST_SCHEMA_VERSION_V1 {
        return Err(RelayError::UnsupportedSchemaVersion(raw.schema_version));
    }
    if raw.revision == 0 || raw.revision > MAX_MANIFEST_REVISION {
        return Err(RelayError::InvalidManifestField {
            field: "revision",
            reason: "must be in 1..=2^53-1",
        });
    }
    if raw.expires_at <= 0 {
        return Err(RelayError::InvalidManifestField {
            field: "expires_at",
            reason: "must be positive Unix seconds",
        });
    }

    let subscription_digest = Digest256::parse(raw.subscription_digest)?;
    let mut seen_binding_ids = BTreeSet::new();
    let mut profiles = Vec::with_capacity(raw.profiles.len());
    let mut skipped_bindings = Vec::new();

    for raw_profile in raw.profiles {
        let profile_identity = Digest256::parse(raw_profile.profile_identity)?;
        let outbound_digest = Digest256::parse(raw_profile.outbound_digest)?;
        let node_id = PublisherId::parse(raw_profile.node_id)?;
        let mut transports = Vec::with_capacity(raw_profile.transports.len());

        for raw_binding in raw_profile.transports {
            let binding_id = PublisherId::parse(raw_binding.binding_id)?;
            if !seen_binding_ids.insert(binding_id.clone()) {
                return Err(RelayError::DuplicateBindingId(
                    binding_id.as_str().to_string(),
                ));
            }
            if raw_binding.expires_at <= 0 {
                return Err(RelayError::InvalidManifestField {
                    field: "binding.expires_at",
                    reason: "must be positive Unix seconds",
                });
            }

            let credentialed_vk = raw_binding.wire_version == VK_TURN_CREDENTIALS_WIRE_VERSION
                && raw_binding.provider == RelayProvider::VkTurn.as_str();
            if raw_binding.wire_version != BINDING_WIRE_VERSION_V1 && !credentialed_vk {
                skipped_bindings.push(SkippedBinding {
                    binding_id: Some(binding_id.as_str().to_string()),
                    reason: SkippedBindingReason::UnsupportedWireVersion(raw_binding.wire_version),
                });
                continue;
            }

            let provider = match raw_binding.provider.as_str() {
                "vk_turn" => RelayProvider::VkTurn,
                "telemost_sfu" => RelayProvider::TelemostSfu,
                other => {
                    skipped_bindings.push(SkippedBinding {
                        binding_id: Some(binding_id.as_str().to_string()),
                        reason: SkippedBindingReason::UnknownProvider(other.to_string()),
                    });
                    continue;
                }
            };

            let parameters = match provider {
                RelayProvider::VkTurn => {
                    let params: VkTurnParameters = serde_json::from_value(raw_binding.parameters)
                        .map_err(|_| {
                        RelayError::InvalidManifestField {
                            field: "vk_turn.parameters",
                            reason: "invalid schema",
                        }
                    })?;
                    validate_vk_turn_parameters(&params)?;
                    validate_vk_turn_credentials(
                        params.turn_credentials.as_ref(),
                        credentialed_vk,
                        raw_binding.expires_at,
                    )?;
                    ProviderParameters::VkTurn(Box::new(params))
                }
                RelayProvider::TelemostSfu => {
                    let params: TelemostSfuParameters =
                        serde_json::from_value(raw_binding.parameters)
                            .map_err(|e| RelayError::ManifestJson(e.to_string()))?;
                    validate_telemost_sfu_parameters(&params)?;
                    ProviderParameters::TelemostSfu(params)
                }
            };

            transports.push(BindingV1 {
                binding_id,
                wire_version: raw_binding.wire_version,
                expires_at: raw_binding.expires_at,
                provider,
                parameters,
            });
        }

        profiles.push(ProfileV1 {
            profile_identity,
            outbound_digest,
            node_id,
            transports,
        });
    }

    Ok(ParsedManifest {
        manifest: ManifestV1 {
            schema_version: raw.schema_version,
            revision: raw.revision,
            expires_at: raw.expires_at,
            subscription_digest,
            profiles,
        },
        skipped_bindings,
    })
}

/// Validates monotonic manifest revision progression for a single subscription
/// on a single origin:
/// - Higher revision replaces the stored set.
/// - Equal revision is accepted ONLY when raw manifest bytes are identical.
/// - Lower revision is rejected.
pub fn validate_revision_transition(
    previous: Option<(u64, &[u8])>,
    incoming_revision: u64,
    incoming_raw_bytes: &[u8],
) -> Result<(), RelayError> {
    let Some((prev_rev, prev_bytes)) = previous else {
        return Ok(());
    };
    if incoming_revision < prev_rev {
        return Err(RelayError::RevisionRollback {
            previous: prev_rev,
            incoming: incoming_revision,
        });
    }
    if incoming_revision == prev_rev && incoming_raw_bytes != prev_bytes {
        return Err(RelayError::RevisionBytesMismatch {
            revision: incoming_revision,
        });
    }
    Ok(())
}

fn validate_vk_turn_credentials(
    credentials: Option<&VkTurnCredentials>,
    required: bool,
    binding_expires_at: i64,
) -> Result<(), RelayError> {
    let invalid = |reason| RelayError::InvalidManifestField {
        field: "vk_turn.turn_credentials",
        reason,
    };
    match (credentials, required) {
        (None, false) => Ok(()),
        (Some(c), true) if c.expires_at >= binding_expires_at => {
            for host_port in std::iter::once(&c.address).chain(&c.extra_addresses) {
                if !is_valid_host_port(host_port)
                    || !host_port.bytes().all(|b| {
                        b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':' | b'[' | b']')
                    })
                    || host_port
                        .rsplit_once(':')
                        .is_none_or(|(host, _)| url::Host::parse(host).is_err())
                {
                    return Err(invalid("address must be a relay server host and UDP port"));
                }
            }
            if [&c.username, &c.password]
                .into_iter()
                .any(|s| s.trim().is_empty() || s.bytes().any(|b| b.is_ascii_control()))
            {
                return Err(invalid("username and password are required"));
            }
            Ok(())
        }
        (Some(_), true) => Err(invalid("credentials expire before the binding")),
        _ => Err(invalid(
            "relay credentials are required only for ICE signaling wire version 2",
        )),
    }
}

fn validate_vk_turn_parameters(params: &VkTurnParameters) -> Result<(), RelayError> {
    let client = &params.turnable_client;
    if client.mode_type != "relay" {
        return Err(RelayError::InvalidManifestField {
            field: "turnable_client.type",
            reason: "must be \"relay\"",
        });
    }
    if client.platform_id != "vk.com" {
        return Err(RelayError::InvalidManifestField {
            field: "turnable_client.platform_id",
            reason: "must match the platform used by the ICE signaling channel",
        });
    }
    if Uuid::parse_str(&client.user_uuid).is_err() {
        return Err(RelayError::InvalidManifestField {
            field: "turnable_client.user_uuid",
            reason: "must be a valid UUID",
        });
    }
    if client.call_id.is_empty()
        || client.call_id.len() > 256
        || client.call_id.contains("://")
        || client
            .call_id
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return Err(RelayError::InvalidManifestField {
            field: "turnable_client.call_id",
            reason: "must be non-empty without whitespace, control chars, or URL scheme",
        });
    }
    if client.routes.len() != 1 {
        return Err(RelayError::InvalidManifestField {
            field: "turnable_client.routes",
            reason: "must contain exactly one TCP route",
        });
    }
    let route = &client.routes[0];
    if route.socket != "tcp" {
        return Err(RelayError::InvalidManifestField {
            field: "turnable_client.routes[0].socket",
            reason: "must be \"tcp\"",
        });
    }
    if !matches!(route.transport.as_str(), "mpath" | "kcp" | "sctp") {
        return Err(RelayError::InvalidManifestField {
            field: "turnable_client.routes[0].transport",
            reason: "must be one of \"mpath\", \"kcp\", or \"sctp\"",
        });
    }
    if !is_valid_host_port(&client.gateway) {
        return Err(RelayError::InvalidManifestField {
            field: "turnable_client.gateway",
            reason: "must be a valid fixed host:port without scheme or whitespace",
        });
    }
    if !matches!(client.proto.as_str(), "dtls" | "srtp") {
        return Err(RelayError::InvalidManifestField {
            field: "turnable_client.proto",
            reason: "must be \"dtls\" or \"srtp\" (unauthenticated \"none\" is forbidden)",
        });
    }
    if !matches!(client.encryption.as_str(), "handshake" | "full") {
        return Err(RelayError::InvalidManifestField {
            field: "turnable_client.encryption",
            reason: "must be \"handshake\" or \"full\"",
        });
    }
    if client.peers == 0 || client.peers > MAX_TURNABLE_PEERS {
        return Err(RelayError::InvalidManifestField {
            field: "turnable_client.peers",
            reason: "must be in 1..=64",
        });
    }
    validate_mlkem768_pub_key(&client.pub_key)?;
    if let Some(cloak) = &client.cloak {
        if cloak != "none" {
            return Err(RelayError::InvalidManifestField {
                field: "turnable_client.cloak",
                reason: "must be \"none\"",
            });
        }
    }
    if let Some(mask) = &client.mask {
        if !matches!(mask.as_str(), "on" | "off") {
            return Err(RelayError::InvalidManifestField {
                field: "turnable_client.mask",
                reason: "must be \"on\" or \"off\"",
            });
        }
    }
    if let Some(name) = &client.name {
        if name.len() > 128 || name.bytes().any(|b| b.is_ascii_control()) {
            return Err(RelayError::InvalidManifestField {
                field: "turnable_client.name",
                reason: "must be <= 128 bytes with no ASCII control characters",
            });
        }
    }
    Ok(())
}

/// Validates standard base64 encoding, exact 1184-byte ML-KEM-768 encapsulation
/// key length, and FIPS 203 §7.2 coefficient range (`< 3329`), matching Go's
/// `crypto/mlkem.NewEncapsulationKey768`.
fn validate_mlkem768_pub_key(encoded: &str) -> Result<(), RelayError> {
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|_| RelayError::InvalidManifestField {
            field: "turnable_client.pub_key",
            reason: "must be valid standard base64",
        })?;
    if decoded.len() != ML_KEM_768_ENCAPSULATION_KEY_LEN {
        return Err(RelayError::InvalidManifestField {
            field: "turnable_client.pub_key",
            reason: "must decode to exact 1184-byte ML-KEM-768 encapsulation key",
        });
    }
    let (chunks, _) = decoded[..ML_KEM_768_T_HAT_BYTES].as_chunks::<3>();
    for &[b0, b1, b2] in chunks {
        let c0 = u16::from(b0) | ((u16::from(b1) & 0x0f) << 8);
        let c1 = (u16::from(b1) >> 4) | (u16::from(b2) << 4);
        if c0 >= ML_KEM_768_MODULUS || c1 >= ML_KEM_768_MODULUS {
            return Err(RelayError::InvalidManifestField {
                field: "turnable_client.pub_key",
                reason: "invalid ML-KEM-768 encapsulation key coefficient (>= 3329)",
            });
        }
    }
    Ok(())
}

fn validate_telemost_sfu_parameters(params: &TelemostSfuParameters) -> Result<(), RelayError> {
    let parsed =
        url::Url::parse(&params.room_uri).map_err(|_| RelayError::InvalidManifestField {
            field: "telemost_sfu.room_uri",
            reason: "must be a valid HTTPS URL",
        })?;
    if parsed.scheme() != "https"
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.fragment().is_some()
    {
        return Err(RelayError::InvalidManifestField {
            field: "telemost_sfu.room_uri",
            reason: "must be HTTPS with host and no userinfo or fragment",
        });
    }
    if !params
        .client_cert_pem
        .contains("-----BEGIN CERTIFICATE-----")
        || !params.client_cert_pem.contains("-----END CERTIFICATE-----")
    {
        return Err(RelayError::InvalidManifestField {
            field: "telemost_sfu.client_cert_pem",
            reason: "must contain a PEM certificate block",
        });
    }
    if !params.client_key_pem.contains("-----BEGIN ")
        || !params.client_key_pem.contains("PRIVATE KEY-----")
    {
        return Err(RelayError::InvalidManifestField {
            field: "telemost_sfu.client_key_pem",
            reason: "must contain a PEM private key block",
        });
    }
    Ok(())
}

fn is_valid_host_port(value: &str) -> bool {
    if value.is_empty()
        || value.contains("://")
        || value
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return false;
    }
    let Some((host, port_str)) = value.rsplit_once(':') else {
        return false;
    };
    if host.is_empty() {
        return false;
    }
    let Ok(port) = port_str.parse::<u16>() else {
        return false;
    };
    port != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_turn_credentials_round_trip_without_extra_addresses() {
        let legacy = serde_json::json!({
            "address": "turn.example.com:3478",
            "username": "fixture-user",
            "password": "fixture-password",
            "expires_at": 1_700_000_000
        });

        let credentials: VkTurnCredentials = serde_json::from_value(legacy.clone()).unwrap();

        assert_eq!(credentials.address, "turn.example.com:3478");
        assert!(credentials.extra_addresses.is_empty());
        assert_eq!(serde_json::to_value(credentials).unwrap(), legacy);
    }
}
