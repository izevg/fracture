//! Android Keystore sealed persistence for `StoredRelayManifest`.
//!
//! Plaintext provider secrets and discovery `source_url` are NEVER written to disk.
//! On Android, every seal/unseal delegates to `AndroidKeyStore` (`AES/GCM/NoPadding`)
//! via `AndroidVpnPlugin`; if the keystore key is lost or ciphertext fails authentication,
//! the envelope fails closed (returns `None` and removes the stale ciphertext) so the
//! runtime falls back to legacy Direct cleanly without recovering plaintext.

use serde::{Deserialize, Serialize};
use tauri::AppHandle;

use crate::android::vpn_plugin;

pub const SEALED_FORMAT_V1: &str = "android_keystore_aes256gcm_v1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SealedManifestEnvelope {
    pub format: String,
    pub iv_b64: String,
    pub ciphertext_b64: String,
}

impl SealedManifestEnvelope {
    #[must_use]
    pub fn is_valid_format(&self) -> bool {
        self.format == SEALED_FORMAT_V1
            && !self.iv_b64.is_empty()
            && !self.ciphertext_b64.is_empty()
    }
}

pub trait RelaySecretBox {
    fn seal(&self, plaintext_json: &str) -> Result<SealedManifestEnvelope, String>;
    fn unseal(&self, envelope: &SealedManifestEnvelope) -> Result<String, String>;
}

pub struct AppRelaySecretBox<'a> {
    app: &'a AppHandle,
}

impl<'a> AppRelaySecretBox<'a> {
    #[must_use]
    pub fn new(app: &'a AppHandle) -> Self {
        Self { app }
    }
}

impl RelaySecretBox for AppRelaySecretBox<'_> {
    fn seal(&self, plaintext_json: &str) -> Result<SealedManifestEnvelope, String> {
        let sealed = vpn_plugin::seal_relay_secret(self.app, plaintext_json)?;
        Ok(SealedManifestEnvelope {
            format: sealed.format,
            iv_b64: sealed.iv_b64,
            ciphertext_b64: sealed.ciphertext_b64,
        })
    }

    fn unseal(&self, envelope: &SealedManifestEnvelope) -> Result<String, String> {
        vpn_plugin::unseal_relay_secret(
            self.app,
            vpn_plugin::SealedRelayBlob {
                format: envelope.format.clone(),
                iv_b64: envelope.iv_b64.clone(),
                ciphertext_b64: envelope.ciphertext_b64.clone(),
            },
        )
    }
}
