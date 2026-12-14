//! Hexagonal [`BindingPreparer`] and [`SessionResource`] adapter for VK Calls TURN.
//!
//! Shared by both Desktop (`proxy-service`) and Android (`tauri/mobile`) so VK
//! credential issuance and call teardown live in one place rather than being
//! duplicated across platforms.

use std::future::Future;
use std::path::Path;
use std::time::Duration;

use proxy_core::relay::{
    BindingPreparer, BindingV1, BoxFuture, PreparedBinding, ProviderParameters, RelayProvider,
    SessionResource, VkTurnCredentials, VkTurnParameters, VK_TURN_CREDENTIALS_WIRE_VERSION,
};
use proxy_core::{IpcErrorKind, ProxyError};
use serde::Deserialize;
use zeroize::Zeroizing;

use crate::{ActiveVkCall, VkAuthError, VkCallsClient};

/// Margin before TURN credential expiry at which we mint fresh credentials.
pub const REFRESH_MARGIN_SECS: i64 = 120;
const CALL_FINISH_TIMEOUT: Duration = Duration::from_secs(6);
const SEALED_FORMAT_V1: &str = "android_keystore_aes256gcm_v1";

#[derive(Deserialize)]
struct SealedEnvelopeWire {
    format: String,
    iv_b64: String,
    ciphertext_b64: String,
}

#[derive(Deserialize)]
struct SealedAccountWire {
    access_token: String,
}

/// Shared sealed-account upgrade entry point used by both Android initial
/// mobile connect and host tests.
///
/// Bypasses reading and unsealing `sealed_path` when `binding` is not `VkTurn`
/// or already carries fresh wire-2 credentials at `now`. Fails fast with
/// [`VkAuthError::MissingToken`] when `sealed_path` is missing or holds a blank
/// token.
pub async fn upgrade_sealed_vk_binding<UnsealFn, UnsealFut, IssueFn, IssueFut, R>(
    binding: &BindingV1,
    now: i64,
    sealed_path: &Path,
    unseal: UnsealFn,
    issue: IssueFn,
) -> Result<(BindingV1, Option<R>), ProxyError>
where
    UnsealFn: FnOnce(String, String, String) -> UnsealFut,
    UnsealFut: Future<Output = Result<String, ProxyError>>,
    IssueFn: FnOnce(Zeroizing<String>) -> IssueFut,
    IssueFut: Future<Output = Result<(VkTurnCredentials, R), ProxyError>>,
{
    prepare_vk_binding_with(
        binding,
        now,
        || async move {
            let bytes = match std::fs::read(sealed_path) {
                Ok(bytes) => bytes,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(error) => {
                    return Err(ProxyError::with_debug(
                        IpcErrorKind::Io,
                        "vk_auth.load_failed",
                        "Could not read saved relay authorization",
                        error.to_string(),
                    ));
                }
            };
            let envelope: SealedEnvelopeWire = serde_json::from_slice(&bytes).map_err(|_| {
                ProxyError::with_kind(
                    IpcErrorKind::Io,
                    "vk_auth.corrupted_envelope",
                    "Saved relay authorization container is corrupted",
                )
            })?;
            if envelope.format != SEALED_FORMAT_V1
                || envelope.iv_b64.is_empty()
                || envelope.ciphertext_b64.is_empty()
            {
                return Err(ProxyError::with_kind(
                    IpcErrorKind::Io,
                    "vk_auth.unsupported_envelope",
                    "Saved relay authorization container format is unsupported",
                ));
            }
            let plaintext = Zeroizing::new(
                unseal(envelope.format, envelope.iv_b64, envelope.ciphertext_b64).await?,
            );
            let record: SealedAccountWire = serde_json::from_str(&plaintext).map_err(|_| {
                ProxyError::with_kind(
                    IpcErrorKind::Io,
                    "vk_auth.corrupted_record",
                    "Could not decode saved relay authorization",
                )
            })?;
            Ok((!record.access_token.trim().is_empty())
                .then(|| Zeroizing::new(record.access_token)))
        },
        issue,
    )
    .await
}

/// Returns `true` when `binding` is a `VkTurn` binding whose wire-2 TURN
/// credentials are absent or within [`REFRESH_MARGIN_SECS`] of expiry at `now`.
#[must_use]
pub fn vk_turn_needs_upgrade(binding: &BindingV1, now: i64) -> bool {
    if binding.provider != RelayProvider::VkTurn {
        return false;
    }
    let ProviderParameters::VkTurn(ref params) = binding.parameters else {
        return false;
    };
    let has_fresh_creds = binding.wire_version == VK_TURN_CREDENTIALS_WIRE_VERSION
        && params
            .turn_credentials
            .as_ref()
            .is_some_and(|creds| creds.expires_at > now.saturating_add(REFRESH_MARGIN_SECS));
    !has_fresh_creds
}

/// Shared VK TURN binding upgrade decision used by Desktop, Android initial
/// connect, and Android recovery.
///
/// Bypasses `load_token` and `issue` when `binding` is not `VkTurn` or already
/// carries fresh wire-2 TURN credentials at `now`. Fails fast with
/// [`VkAuthError::MissingToken`] when an upgrade is needed and no non-blank
/// token is available.
pub async fn prepare_vk_binding_with<LoadToken, LoadFut, IssueFn, IssueFut, R>(
    binding: &BindingV1,
    now: i64,
    load_token: LoadToken,
    issue: IssueFn,
) -> Result<(BindingV1, Option<R>), ProxyError>
where
    LoadToken: FnOnce() -> LoadFut,
    LoadFut: Future<Output = Result<Option<Zeroizing<String>>, ProxyError>>,
    IssueFn: FnOnce(Zeroizing<String>) -> IssueFut,
    IssueFut: Future<Output = Result<(VkTurnCredentials, R), ProxyError>>,
{
    if !vk_turn_needs_upgrade(binding, now) {
        return Ok((binding.clone(), None));
    }
    let ProviderParameters::VkTurn(ref params) = binding.parameters else {
        return Ok((binding.clone(), None));
    };
    let Some(token) = load_token().await?.filter(|t| !t.trim().is_empty()) else {
        return Err(map_vk_error(VkAuthError::MissingToken));
    };
    let (credentials, resource) = issue(token).await?;
    let mut upgraded = binding.clone();
    upgraded.wire_version = VK_TURN_CREDENTIALS_WIRE_VERSION;
    upgraded.parameters = ProviderParameters::VkTurn(Box::new(VkTurnParameters {
        turnable_client: params.turnable_client.clone(),
        turn_credentials: Some(credentials),
    }));
    Ok((upgraded, Some(resource)))
}

/// Opaque [`SessionResource`] owning an active VK Calls conference room.
pub struct VkCallResource {
    call: ActiveVkCall,
}

impl VkCallResource {
    #[must_use]
    pub fn new(call: ActiveVkCall) -> Self {
        Self { call }
    }
}

impl SessionResource for VkCallResource {
    fn kind(&self) -> &'static str {
        "vk_turn_call"
    }

    fn release(self: Box<Self>) -> BoxFuture<'static, ()> {
        let call = self.call;
        Box::pin(async move {
            if let Ok(client) = VkCallsClient::new() {
                let _ = tokio::time::timeout(CALL_FINISH_TIMEOUT, call.finish(&client)).await;
            }
        })
    }
}

/// Outbound [`BindingPreparer`] adapter that upgrades `vk_turn` bindings to wire v2
/// using a stored VK user OAuth token when fresh TURN credentials are absent.
pub struct VkTurnPreparer {
    access_token: Option<Zeroizing<String>>,
}

impl VkTurnPreparer {
    #[must_use]
    pub fn new(access_token: Option<Zeroizing<String>>) -> Self {
        Self { access_token }
    }

    #[must_use]
    pub fn from_token_str(access_token: Option<&str>) -> Self {
        Self {
            access_token: access_token
                .filter(|t| !t.trim().is_empty())
                .map(|t| Zeroizing::new(t.to_owned())),
        }
    }

    pub fn prepare_at<'a>(
        &'a self,
        binding: &'a BindingV1,
        now: i64,
    ) -> BoxFuture<'a, Result<PreparedBinding, ProxyError>> {
        Box::pin(async move {
            let (effective_binding, resource) = prepare_vk_binding_with(
                binding,
                now,
                || async { Ok(self.access_token.clone()) },
                |token| async move {
                    let client = VkCallsClient::new().map_err(map_vk_error)?;
                    let (issued, active_call) = client
                        .start_and_acquire_turn(token.as_str())
                        .await
                        .map_err(map_vk_error)?;
                    let resource: Box<dyn SessionResource> =
                        Box::new(VkCallResource::new(active_call));
                    Ok((issued.to_relay_credentials(now), resource))
                },
            )
            .await?;
            Ok(PreparedBinding {
                binding: effective_binding,
                resource,
            })
        })
    }
}

impl BindingPreparer for VkTurnPreparer {
    fn provider(&self) -> RelayProvider {
        RelayProvider::VkTurn
    }

    fn prepare<'a>(
        &'a self,
        binding: &'a BindingV1,
    ) -> BoxFuture<'a, Result<PreparedBinding, ProxyError>> {
        self.prepare_at(binding, chrono::Utc::now().timestamp())
    }
}

/// Maps a [`VkAuthError`] to a redacted [`ProxyError`] with a typed [`IpcErrorKind`].
#[must_use]
pub fn map_vk_error(error: VkAuthError) -> ProxyError {
    let kind = if error.is_token_invalid() || matches!(error, VkAuthError::MissingToken) {
        IpcErrorKind::Unauthorized
    } else {
        IpcErrorKind::EgressUnreachable
    };
    let code = if error.is_token_invalid() {
        "vk_auth.token_invalid"
    } else if matches!(error, VkAuthError::MissingToken) {
        "vk_auth.not_connected"
    } else {
        "vk_auth.calls_failed"
    };
    ProxyError::with_debug(
        kind,
        code,
        "ICE signaling could not issue relay credentials",
        error.to_string(),
    )
}

#[cfg(test)]
mod tests {
    use proxy_core::relay::{
        BindingPreparer, BindingV1, Digest256, ProviderParameters, PublisherId, RelayProvider,
        TelemostSfuParameters, TurnableClientRouteV087, TurnableRelayClientV087, VkTurnCredentials,
        VkTurnParameters, BINDING_WIRE_VERSION_V1, VK_TURN_CREDENTIALS_WIRE_VERSION,
    };
    use proxy_core::IpcErrorKind;
    use zeroize::Zeroizing;

    use super::{VkTurnPreparer, REFRESH_MARGIN_SECS};

    const FIXED_NOW: i64 = 1_750_000_000;

    fn vk_turn_binding(
        wire_version: u32,
        turn_credentials: Option<VkTurnCredentials>,
    ) -> BindingV1 {
        BindingV1 {
            binding_id: PublisherId::parse("vk-turn-test").expect("valid publisher id"),
            wire_version,
            expires_at: FIXED_NOW + 3_600,
            provider: RelayProvider::VkTurn,
            parameters: ProviderParameters::VkTurn(Box::new(VkTurnParameters {
                turnable_client: TurnableRelayClientV087 {
                    mode_type: "relay".to_owned(),
                    platform_id: "vk.com".to_owned(),
                    user_uuid: "00000000-0000-4000-8000-000000000001".to_owned(),
                    call_id: "test-call-id".to_owned(),
                    routes: vec![TurnableClientRouteV087 {
                        route_id: PublisherId::parse("route-1").expect("valid route id"),
                        socket: "127.0.0.1:443".to_owned(),
                        transport: "tcp".to_owned(),
                    }],
                    gateway: "198.51.100.10:3478".to_owned(),
                    proto: "dtls".to_owned(),
                    encryption: "full".to_owned(),
                    peers: 1,
                    pub_key: "test-pub-key".to_owned(),
                    cloak: None,
                    mask: None,
                    name: None,
                },
                turn_credentials,
            })),
        }
    }

    fn telemost_binding() -> BindingV1 {
        let now = chrono::Utc::now().timestamp();
        BindingV1 {
            binding_id: PublisherId::parse("telemost-test").expect("valid publisher id"),
            wire_version: BINDING_WIRE_VERSION_V1,
            expires_at: now + 3_600,
            provider: RelayProvider::TelemostSfu,
            parameters: ProviderParameters::TelemostSfu(TelemostSfuParameters {
                room_uri: "https://telemost.yandex.ru/j/0123456789".to_owned(),
                creator_spki_sha256: Digest256::parse("a".repeat(64)).expect("valid digest"),
                client_cert_pem: "cert".to_owned(),
                client_key_pem: "key".to_owned(),
            }),
        }
    }

    fn sample_turn_credentials(expires_at: i64) -> VkTurnCredentials {
        VkTurnCredentials {
            address: "198.51.100.20:3478".to_owned(),
            extra_addresses: Vec::new(),
            username: "user".to_owned(),
            password: "pass".to_owned(),
            expires_at,
        }
    }

    #[tokio::test]
    async fn wire_v1_vk_turn_without_token_fails_fast_as_unauthorized() {
        let binding = vk_turn_binding(BINDING_WIRE_VERSION_V1, None);
        let preparer = VkTurnPreparer::new(None);

        let err = preparer
            .prepare(&binding)
            .await
            .err()
            .expect("wire-1 VK TURN without token must fail fast");

        assert_eq!(err.kind, IpcErrorKind::Unauthorized);
        assert_eq!(err.code, "vk_auth.not_connected");
    }

    #[tokio::test]
    async fn wire_v1_vk_turn_with_blank_token_fails_fast_as_unauthorized() {
        let binding = vk_turn_binding(BINDING_WIRE_VERSION_V1, None);
        let preparer = VkTurnPreparer::from_token_str(Some("   \t\n "));

        let err = preparer
            .prepare(&binding)
            .await
            .err()
            .expect("wire-1 VK TURN with blank token must fail fast");

        assert_eq!(err.kind, IpcErrorKind::Unauthorized);
        assert_eq!(err.code, "vk_auth.not_connected");
    }

    #[tokio::test]
    async fn wire_v1_vk_turn_with_raw_whitespace_token_via_new_fails_fast_as_unauthorized() {
        let binding = vk_turn_binding(BINDING_WIRE_VERSION_V1, None);
        let preparer = VkTurnPreparer::new(Some(Zeroizing::new("   \t\n ".to_owned())));

        let err = preparer
            .prepare(&binding)
            .await
            .err()
            .expect("wire-1 VK TURN with raw whitespace token must fail fast");

        assert_eq!(err.kind, IpcErrorKind::Unauthorized);
        assert_eq!(err.code, "vk_auth.not_connected");
    }

    #[tokio::test]
    async fn credentials_one_second_above_refresh_cutoff_pass_through_without_token() {
        let binding = vk_turn_binding(
            VK_TURN_CREDENTIALS_WIRE_VERSION,
            Some(sample_turn_credentials(FIXED_NOW + REFRESH_MARGIN_SECS + 1)),
        );
        let preparer = VkTurnPreparer::new(None);

        let prepared = preparer
            .prepare_at(&binding, FIXED_NOW)
            .await
            .expect("wire-2 credentials one second above refresh margin should pass through");

        assert_eq!(prepared.binding, binding);
        assert!(prepared.resource.is_none());
    }

    #[tokio::test]
    async fn credentials_at_exact_refresh_cutoff_without_token_fail_fast() {
        let binding = vk_turn_binding(
            VK_TURN_CREDENTIALS_WIRE_VERSION,
            Some(sample_turn_credentials(FIXED_NOW + REFRESH_MARGIN_SECS)),
        );
        let preparer = VkTurnPreparer::new(None);

        let err = preparer
            .prepare_at(&binding, FIXED_NOW)
            .await
            .err()
            .expect("wire-2 credentials exactly at refresh margin must fail fast");

        assert_eq!(err.kind, IpcErrorKind::Unauthorized);
        assert_eq!(err.code, "vk_auth.not_connected");
    }

    #[tokio::test]
    async fn expired_wire_v2_vk_turn_without_token_fails_fast_as_unauthorized() {
        let binding = vk_turn_binding(
            VK_TURN_CREDENTIALS_WIRE_VERSION,
            Some(sample_turn_credentials(FIXED_NOW - 10)),
        );
        let preparer = VkTurnPreparer::new(None);

        let err = preparer
            .prepare_at(&binding, FIXED_NOW)
            .await
            .err()
            .expect("genuinely expired wire-2 VK TURN without token must fail fast");

        assert_eq!(err.kind, IpcErrorKind::Unauthorized);
        assert_eq!(err.code, "vk_auth.not_connected");
    }

    #[tokio::test]
    async fn non_vk_turn_binding_passes_through_without_token() {
        let binding = telemost_binding();
        let preparer = VkTurnPreparer::new(None);

        let prepared = preparer
            .prepare(&binding)
            .await
            .expect("non-VK binding should pass through unchanged");

        assert_eq!(prepared.binding, binding);
        assert!(prepared.resource.is_none());
    }
}
