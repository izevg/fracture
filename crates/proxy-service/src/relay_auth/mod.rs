//! Service-side VK account token storage and dynamic VK Calls TURN credential issuance.

use std::fmt;
use std::path::{Path, PathBuf};

use proxy_core::relay::{
    BindingPreparer, BindingV1, NoopPreparer, PreparedBinding, RelayProvider, SessionResource,
};
use proxy_core::{IpcErrorKind, IpcResponse, ProxyError, VkAuthStatus, VkTurnTestResult};
use relay_auth::{map_vk_error, VkCallsClient, VkTurnPreparer};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use crate::actor::ServiceHandle;

const VK_AUTH_FILE_NAME: &str = "vk-auth.json";
const REFRESH_MARGIN_SECS: i64 = 60;

#[derive(Clone, Serialize, Deserialize)]
struct StoredVkAccount {
    access_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    user_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expires_at: Option<i64>,
}

impl Drop for StoredVkAccount {
    fn drop(&mut self) {
        self.access_token.zeroize();
    }
}

impl StoredVkAccount {
    fn is_expired_at(&self, now_unix: i64) -> bool {
        self.expires_at
            .is_some_and(|exp| exp <= now_unix.saturating_add(REFRESH_MARGIN_SECS))
    }
}

impl fmt::Debug for StoredVkAccount {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoredVkAccount")
            .field("user_id", &self.user_id)
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

/// Actor-owned persistence for the desktop VK account token.
pub(crate) struct VkAuthStore {
    path: PathBuf,
    current: Option<StoredVkAccount>,
}

impl VkAuthStore {
    pub(crate) fn load_from_state_dir(state_dir: &Path) -> Self {
        let path = state_dir.join(VK_AUTH_FILE_NAME);
        let current = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<StoredVkAccount>(&bytes).ok())
            .filter(|rec| !rec.access_token.trim().is_empty());
        Self { path, current }
    }

    pub(crate) fn status(&self) -> VkAuthStatus {
        let now = chrono::Utc::now().timestamp();
        match &self.current {
            Some(account) if !account.is_expired_at(now) => VkAuthStatus {
                connected: true,
                user_id: account.user_id.clone(),
                expires_at: account.expires_at,
            },
            _ => VkAuthStatus::default(),
        }
    }

    pub(crate) fn access_token(&self) -> Option<Zeroizing<String>> {
        let now = chrono::Utc::now().timestamp();
        self.current
            .as_ref()
            .filter(|account| !account.is_expired_at(now))
            .map(|account| Zeroizing::new(account.access_token.clone()))
    }

    pub(crate) fn save(
        &mut self,
        access_token: String,
        user_id: Option<String>,
        expires_in_secs: Option<u64>,
    ) -> Result<VkAuthStatus, ProxyError> {
        let token = access_token.trim();
        if token.is_empty() {
            return Err(ProxyError::with_kind(
                IpcErrorKind::InvalidInput,
                "vk_auth.empty_token",
                "Relay authorization token must not be empty",
            ));
        }
        let now = chrono::Utc::now().timestamp();
        let expires_at = expires_in_secs
            .filter(|&secs| secs > 0)
            .and_then(|secs| i64::try_from(secs).ok())
            .map(|secs| now.saturating_add(secs));
        let account = StoredVkAccount {
            access_token: token.to_owned(),
            user_id: user_id
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty()),
            expires_at,
        };
        write_secret_file(&self.path, &account)?;
        self.current = Some(account);
        Ok(self.status())
    }

    pub(crate) fn clear(&mut self) -> Result<VkAuthStatus, ProxyError> {
        self.current = None;
        match std::fs::remove_file(&self.path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(ProxyError::with_debug(
                    IpcErrorKind::Io,
                    "vk_auth.clear_failed",
                    "Could not remove saved relay authorization",
                    error.to_string(),
                ));
            }
        }
        Ok(self.status())
    }
}

fn write_secret_file(path: &Path, account: &StoredVkAccount) -> Result<(), ProxyError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            ProxyError::with_debug(
                IpcErrorKind::Io,
                "vk_auth.save_failed",
                "Could not create relay authorization state directory",
                error.to_string(),
            )
        })?;
    }
    let payload = Zeroizing::new(serde_json::to_vec(account).map_err(|error| {
        ProxyError::with_debug(
            IpcErrorKind::Internal,
            "vk_auth.serialize_failed",
            "Could not serialize relay authorization state",
            error.to_string(),
        )
    })?);
    let tmp = path.with_extension("json.tmp");
    write_private_bytes(&tmp, &payload)?;
    std::fs::rename(&tmp, path).map_err(|error| {
        let _ = std::fs::remove_file(&tmp);
        ProxyError::with_debug(
            IpcErrorKind::Io,
            "vk_auth.save_failed",
            "Could not persist relay authorization state",
            error.to_string(),
        )
    })?;
    Ok(())
}

#[cfg(unix)]
fn write_private_bytes(path: &Path, bytes: &[u8]) -> Result<(), ProxyError> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;

    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .map_err(|error| {
            ProxyError::with_debug(
                IpcErrorKind::Io,
                "vk_auth.save_failed",
                "Could not write relay authorization state",
                error.to_string(),
            )
        })?;
    file.write_all(bytes).map_err(|error| {
        ProxyError::with_debug(
            IpcErrorKind::Io,
            "vk_auth.save_failed",
            "Could not write relay authorization state",
            error.to_string(),
        )
    })?;
    file.sync_all().ok();
    Ok(())
}

#[cfg(not(unix))]
fn write_private_bytes(path: &Path, bytes: &[u8]) -> Result<(), ProxyError> {
    std::fs::write(path, bytes).map_err(|error| {
        ProxyError::with_debug(
            IpcErrorKind::Io,
            "vk_auth.save_failed",
            "Could not write relay authorization state",
            error.to_string(),
        )
    })
}

/// Off-actor handler for `IpcCommand::TestVkTurnCredentials`.
pub(crate) async fn handle_test_vk_turn(handle: &ServiceHandle) -> Vec<IpcResponse> {
    let Some(token) = handle.vk_auth_token() else {
        return vec![IpcResponse::err(ProxyError::with_kind(
            IpcErrorKind::Unauthorized,
            "vk_auth.not_connected",
            "Sign in to the signaling channel first",
        ))];
    };
    let client = match VkCallsClient::new() {
        Ok(client) => client,
        Err(error) => return vec![IpcResponse::err(map_vk_error(error))],
    };
    match client.test_turn_credentials(&token).await {
        Ok(issued) => vec![IpcResponse::VkTurnTest {
            result: VkTurnTestResult {
                server_count: u32::try_from(issued.server_count()).unwrap_or(u32::MAX),
                primary_address: Some(issued.primary_address().to_owned()),
                ttl_secs: issued.ttl_secs(),
            },
        }],
        Err(error) => vec![IpcResponse::err(map_vk_error(error))],
    }
}

/// Prepares a relay binding through the hexagonal [`BindingPreparer`] port for
/// its provider (e.g. [`VkTurnPreparer`] for `VkTurn`, [`NoopPreparer`] otherwise).
pub(crate) async fn prepare_binding(
    binding: &BindingV1,
    access_token: Option<&str>,
) -> Result<PreparedBinding, ProxyError> {
    let preparer: Box<dyn BindingPreparer> = match binding.provider {
        RelayProvider::VkTurn => Box::new(VkTurnPreparer::from_token_str(access_token)),
        other => Box::new(NoopPreparer::new(other)),
    };
    preparer.prepare(binding).await
}

/// Releases an opaque provider [`SessionResource`] (best-effort).
pub(crate) async fn release_session_resource(resource: Option<Box<dyn SessionResource>>) {
    if let Some(res) = resource {
        res.release().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vk_auth_store_roundtrips_and_clears() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut store = VkAuthStore::load_from_state_dir(dir.path());
        assert!(!store.status().connected);
        assert!(store.access_token().is_none());

        let saved = store
            .save(
                "vk1.a.test_token".to_owned(),
                Some("12345".to_owned()),
                Some(3600),
            )
            .expect("save should succeed");
        assert!(saved.connected);
        assert_eq!(saved.user_id.as_deref(), Some("12345"));
        assert!(saved.expires_at.is_some());

        let reloaded = VkAuthStore::load_from_state_dir(dir.path());
        assert!(reloaded.status().connected);
        assert_eq!(
            reloaded.access_token().as_deref().map(String::as_str),
            Some("vk1.a.test_token")
        );

        let cleared = store.clear().expect("clear should succeed");
        assert!(!cleared.connected);
        assert!(store.access_token().is_none());
        assert!(!dir.path().join(VK_AUTH_FILE_NAME).exists());
    }

    #[test]
    fn vk_auth_store_rejects_empty_token() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut store = VkAuthStore::load_from_state_dir(dir.path());
        let err = store.save("   ".to_owned(), None, None).unwrap_err();
        assert_eq!(err.kind, IpcErrorKind::InvalidInput);
        assert_eq!(err.code, "vk_auth.empty_token");
    }
}
