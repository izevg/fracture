//! Cross-platform VK OAuth redirect capture and VK Calls TURN credential issuance.

pub mod adapter;
pub mod calls;
pub mod oauth;

pub use adapter::{map_vk_error, VkCallResource, VkTurnPreparer};
pub use calls::{ActiveVkCall, IssuedVkTurnCredentials, VkCallsClient};
pub use oauth::{
    is_vk_host, parse_oauth_redirect, OAuthCapture, VK_BLANK_REDIRECT_PATH, VK_DESKTOP_AUTH_URL,
    VK_LOGIN_FALLBACK_URL, VK_MOBILE_AUTH_URL,
};

/// Typed error for VK account authentication and VK Calls TURN issuance.
#[derive(Debug, thiserror::Error)]
pub enum VkAuthError {
    #[error("Relay authorization token is missing or empty")]
    MissingToken,
    #[error("could not contact the signaling service over HTTPS")]
    Network,
    #[error("Signaling service rejected the request (HTTP {status}, code {code:?}, {stage})")]
    Api {
        status: u16,
        code: Option<i64>,
        stage: &'static str,
    },
    #[error("Signaling service returned an invalid response ({detail})")]
    InvalidResponse { detail: &'static str },
}

impl VkAuthError {
    /// Returns true when the VK API error code indicates the saved user token
    /// is expired, revoked, or lacks required authorization.
    pub fn is_token_invalid(&self) -> bool {
        matches!(
            self,
            Self::Api {
                code: Some(4 | 5 | 27 | 28),
                ..
            }
        )
    }
}
