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
                return Ok(PreparedBinding {
                    binding: binding.clone(),
                    resource: None,
                });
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
