//! Hexagonal [`BindingPreparer`] and [`SessionResource`] adapter for VK Calls TURN.
//!
//! Shared by both Desktop (`proxy-service`) and Android (`tauri/mobile`) so VK
//! credential issuance and call teardown live in one place rather than being
//! duplicated across platforms.

use std::time::Duration;

use proxy_core::relay::{
    BindingPreparer, BindingV1, BoxFuture, PreparedBinding, ProviderParameters, RelayProvider,
    SessionResource, VkTurnParameters, VK_TURN_CREDENTIALS_WIRE_VERSION,
};
use proxy_core::{IpcErrorKind, ProxyError};
use zeroize::Zeroizing;

use crate::{ActiveVkCall, VkAuthError, VkCallsClient};

/// Margin before TURN credential expiry at which we mint fresh credentials.
const REFRESH_MARGIN_SECS: i64 = 120;
const CALL_FINISH_TIMEOUT: Duration = Duration::from_secs(6);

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
}

impl BindingPreparer for VkTurnPreparer {
    fn provider(&self) -> RelayProvider {
        RelayProvider::VkTurn
    }

    fn prepare<'a>(
        &'a self,
        binding: &'a BindingV1,
    ) -> BoxFuture<'a, Result<PreparedBinding, ProxyError>> {
        Box::pin(async move {
            if binding.provider != RelayProvider::VkTurn {
                return Ok(PreparedBinding {
                    binding: binding.clone(),
                    resource: None,
                });
            }
            let ProviderParameters::VkTurn(ref params) = binding.parameters else {
                return Ok(PreparedBinding {
                    binding: binding.clone(),
                    resource: None,
                });
            };
            let now = chrono::Utc::now().timestamp();
            let has_fresh_creds = binding.wire_version == VK_TURN_CREDENTIALS_WIRE_VERSION
                && params.turn_credentials.as_ref().is_some_and(|creds| {
                    creds.expires_at > now.saturating_add(REFRESH_MARGIN_SECS)
                });
            if has_fresh_creds {
                return Ok(PreparedBinding {
                    binding: binding.clone(),
                    resource: None,
                });
            }
            let Some(token) = self
                .access_token
                .as_deref()
                .map(String::as_str)
                .filter(|t| !t.trim().is_empty())
            else {
                return Err(map_vk_error(VkAuthError::MissingToken));
            };

            let client = VkCallsClient::new().map_err(map_vk_error)?;
            let (issued, active_call) = client
                .start_and_acquire_turn(token)
                .await
                .map_err(map_vk_error)?;

            let mut upgraded = binding.clone();
            upgraded.wire_version = VK_TURN_CREDENTIALS_WIRE_VERSION;
            upgraded.parameters = ProviderParameters::VkTurn(Box::new(VkTurnParameters {
                turnable_client: params.turnable_client.clone(),
                turn_credentials: Some(issued.to_relay_credentials(now)),
            }));
            Ok(PreparedBinding {
                binding: upgraded,
                resource: Some(Box::new(VkCallResource::new(active_call))),
            })
        })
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

    use super::VkTurnPreparer;

    fn vk_turn_binding(
        wire_version: u32,
        turn_credentials: Option<VkTurnCredentials>,
    ) -> BindingV1 {
        let now = chrono::Utc::now().timestamp();
        BindingV1 {
            binding_id: PublisherId::parse("vk-turn-test").expect("valid publisher id"),
            wire_version,
            expires_at: now + 3_600,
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
    async fn fresh_wire_v2_vk_turn_passes_through_without_token() {
        let now = chrono::Utc::now().timestamp();
        let binding = vk_turn_binding(
            VK_TURN_CREDENTIALS_WIRE_VERSION,
            Some(sample_turn_credentials(now + 600)),
        );
        let preparer = VkTurnPreparer::new(None);

        let prepared = preparer
            .prepare(&binding)
            .await
            .expect("fresh wire-2 VK TURN credentials should pass through");

        assert_eq!(prepared.binding, binding);
        assert!(prepared.resource.is_none());
    }

    #[tokio::test]
    async fn expiring_wire_v2_vk_turn_within_refresh_margin_without_token_fails_fast() {
        let now = chrono::Utc::now().timestamp();
        let binding = vk_turn_binding(
            VK_TURN_CREDENTIALS_WIRE_VERSION,
            Some(sample_turn_credentials(now + 30)),
        );
        let preparer = VkTurnPreparer::new(None);

        let err = preparer
            .prepare(&binding)
            .await
            .err()
            .expect("expiring wire-2 VK TURN without token must fail fast");

        assert_eq!(err.kind, IpcErrorKind::Unauthorized);
        assert_eq!(err.code, "vk_auth.not_connected");
    }

    #[tokio::test]
    async fn expired_wire_v2_vk_turn_without_token_fails_fast_as_unauthorized() {
        let now = chrono::Utc::now().timestamp();
        let binding = vk_turn_binding(
            VK_TURN_CREDENTIALS_WIRE_VERSION,
            Some(sample_turn_credentials(now - 10)),
        );
        let preparer = VkTurnPreparer::new(None);

        let err = preparer
            .prepare(&binding)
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
