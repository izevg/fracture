//! Overlay knobs and profile identity. canon.connect-carousel C2, C3, C6.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Alternate uTLS fingerprint (canon.connect-carousel C3 `K_FP`).
///
/// Deliberately has no random variants: xray rolls `random*` once per process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UtlsFingerprint {
    Chrome,
    Firefox,
    Safari,
    Edge,
    Ios,
}

impl UtlsFingerprint {
    /// Value for xray `fingerprint`.
    #[must_use]
    pub fn as_xray_str(self) -> &'static str {
        match self {
            Self::Chrome => "chrome",
            Self::Firefox => "firefox",
            Self::Safari => "safari",
            Self::Edge => "edge",
            Self::Ios => "ios",
        }
    }
}

/// Client-side knobs that only ADD fields the profile did not set
/// (canon.connect-carousel C2/C3). `Default` is the profile verbatim.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ConnectOverlay {
    /// `K_FP`: replaces the profile fingerprint (only after it failed in the same run).
    #[serde(default)]
    pub fingerprint: Option<UtlsFingerprint>,
    /// `K_FRAG`: TLS ClientHello fragmentation via dialerProxy.
    #[serde(default)]
    pub hello_fragment: bool,
    /// `K_XMUX`: XHTTP client mux (xhttp only).
    #[serde(default)]
    pub xhttp_xmux: bool,
    /// `K_KEEPALIVE`: tcp keepalive sockopt.
    #[serde(default)]
    pub tcp_keepalive: bool,
}

impl ConnectOverlay {
    /// True when the overlay changes nothing (profile verbatim).
    #[must_use]
    pub fn is_verbatim(&self) -> bool {
        *self == Self::default()
    }
}

/// A [`ConnectOverlay`] bound to the one profile it was verified for.
#[derive(Debug, Clone, Copy)]
pub struct OverlayTarget<'a> {
    pub identity: &'a ProfileIdentity,
    pub overlay: &'a ConnectOverlay,
}

/// Separator between identity parts (ASCII unit separator).
const IDENTITY_SEPARATOR: char = '\u{1f}';

/// Store key: SHA-256 hex of the profile's connection-defining fields
/// (canon.connect-carousel C6). Contains no raw secrets.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProfileIdentity(String);

impl ProfileIdentity {
    /// Hashes `address, port, user_id, security, server_name, network, path` in this
    /// fixed order, joined by `U+001F`, as UTF-8.
    #[must_use]
    pub fn from_parts(
        address: &str,
        port: u16,
        user_id: &str,
        security: &str,
        server_name: &str,
        network: &str,
        path: &str,
    ) -> Self {
        let port = port.to_string();
        let parts = [
            address,
            &port,
            user_id,
            security,
            server_name,
            network,
            path,
        ];
        let mut hasher = Sha256::new();
        for (index, part) in parts.iter().enumerate() {
            if index > 0 {
                let mut buf = [0u8; 4];
                hasher.update(IDENTITY_SEPARATOR.encode_utf8(&mut buf).as_bytes());
            }
            hasher.update(part.as_bytes());
        }
        let digest = hasher.finalize();
        Self(digest.iter().map(|b| format!("{b:02x}")).collect())
    }

    /// Lowercase hex digest.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> ProfileIdentity {
        ProfileIdentity::from_parts(
            "h.example",
            443,
            "uid",
            "reality",
            "sni.example",
            "xhttp",
            "/p",
        )
    }

    #[test]
    fn identity_golden_and_sensitive_to_every_part() {
        let id = base();
        assert_eq!(id.as_str().len(), 64);
        assert_eq!(id, base());
        let variants = [
            ProfileIdentity::from_parts("x", 443, "uid", "reality", "sni.example", "xhttp", "/p"),
            ProfileIdentity::from_parts(
                "h.example",
                444,
                "uid",
                "reality",
                "sni.example",
                "xhttp",
                "/p",
            ),
            ProfileIdentity::from_parts(
                "h.example",
                443,
                "x",
                "reality",
                "sni.example",
                "xhttp",
                "/p",
            ),
            ProfileIdentity::from_parts(
                "h.example",
                443,
                "uid",
                "tls",
                "sni.example",
                "xhttp",
                "/p",
            ),
            ProfileIdentity::from_parts("h.example", 443, "uid", "reality", "x", "xhttp", "/p"),
            ProfileIdentity::from_parts(
                "h.example",
                443,
                "uid",
                "reality",
                "sni.example",
                "tcp",
                "/p",
            ),
            ProfileIdentity::from_parts(
                "h.example",
                443,
                "uid",
                "reality",
                "sni.example",
                "xhttp",
                "/q",
            ),
        ];
        for v in variants {
            assert_ne!(v, id);
        }
        // Separator prevents boundary ambiguity.
        assert_ne!(
            ProfileIdentity::from_parts("ab", 1, "c", "", "", "", ""),
            ProfileIdentity::from_parts("a", 1, "bc", "", "", "", "")
        );
    }

    #[test]
    fn identity_golden_hex() {
        assert_eq!(
            base().as_str(),
            GOLDEN,
            "identity hash format changed: store keys would be orphaned"
        );
    }

    const GOLDEN: &str = "a0566351d76bc95c6841cbc879169eed43bc60024bf39e054d41e9e874bd06b4";

    #[test]
    fn overlay_default_is_verbatim_and_roundtrips() {
        assert!(ConnectOverlay::default().is_verbatim());
        let o = ConnectOverlay {
            fingerprint: Some(UtlsFingerprint::Ios),
            hello_fragment: true,
            xhttp_xmux: true,
            tcp_keepalive: true,
        };
        assert!(!o.is_verbatim());
        let json = serde_json::to_string(&o).unwrap();
        assert!(json.contains(r#""fingerprint":"ios""#));
        assert_eq!(serde_json::from_str::<ConnectOverlay>(&json).unwrap(), o);
        assert!(serde_json::from_str::<ConnectOverlay>("{}")
            .unwrap()
            .is_verbatim());
    }

    #[test]
    fn fingerprint_xray_strings_are_never_random() {
        for fp in [
            UtlsFingerprint::Chrome,
            UtlsFingerprint::Firefox,
            UtlsFingerprint::Safari,
            UtlsFingerprint::Edge,
            UtlsFingerprint::Ios,
        ] {
            assert!(!fp.as_xray_str().contains("random"));
            let json = serde_json::to_string(&fp).unwrap();
            assert_eq!(json, format!("\"{}\"", fp.as_xray_str()));
        }
    }
}
