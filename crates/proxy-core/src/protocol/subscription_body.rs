//! Decode subscription payloads into VLESS (or other) link lines.

mod panel_json;

pub use panel_json::ServerAuto;

use crate::relay::{profile_fingerprint_from_link, ProfileFingerprint};

/// Parsed connection profiles and the optional supported 3x-ui Auto policy.
pub fn parse_subscription(raw: &str) -> (Vec<String>, Option<ServerAuto>) {
    if matches!(raw.trim_start().chars().next(), Some('[' | '{')) {
        return panel_json::decode(raw).unwrap_or_default();
    }
    (parse_subscription_links(raw), None)
}

/// Computes relay fingerprints before the normal import loses raw routing options.
pub fn relay_profile_fingerprints(raw: &str) -> Vec<ProfileFingerprint> {
    if matches!(raw.trim_start().chars().next(), Some('[' | '{')) {
        return panel_json::relay_fingerprints(raw).unwrap_or_default();
    }
    parse_subscription_links(raw)
        .iter()
        .filter_map(|link| profile_fingerprint_from_link(link).ok())
        .collect()
}

/// Decodes a subscription body: base64 when applicable, then splits into link lines.
pub fn decode_subscription_body(raw: &str) -> Vec<String> {
    let text = raw.trim();
    let decoded = try_decode_base64(text).unwrap_or_else(|| text.to_string());

    decoded
        .lines()
        .flat_map(|line| line.split('\r'))
        .map(str::trim)
        .filter(|line| line.contains("://"))
        .map(String::from)
        .collect()
}

/// Trims and returns non-empty link lines from a subscription body.
pub fn parse_subscription_links(raw: &str) -> Vec<String> {
    decode_subscription_body(raw)
        .into_iter()
        .map(|line| line.trim().to_string())
        .filter(|line| !line.is_empty() && line.contains("://"))
        .collect()
}

fn try_decode_base64(text: &str) -> Option<String> {
    let padded_len = (4 - text.len() % 4) % 4;
    let padded = format!("{text}{}", "=".repeat(padded_len));

    let decoded_bytes = base64::Engine::decode(
        &base64::engine::general_purpose::URL_SAFE,
        padded.as_bytes(),
    )
    .or_else(|_| {
        base64::Engine::decode(
            &base64::engine::general_purpose::STANDARD,
            padded.as_bytes(),
        )
    })
    .ok()?;

    let decoded = String::from_utf8_lossy(&decoded_bytes).into_owned();
    if decoded.contains("://") {
        Some(decoded.trim().to_string())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;

    #[test]
    fn panel_import_cannot_hide_an_ineligible_raw_relay_outbound() {
        let panel = serde_json::json!({
            "outbounds": [{
                "tag": "panel-outbound",
                "protocol": "vless",
                "settings": {
                    "address": "proxy.example",
                    "port": 443,
                    "id": "00000000-0000-4000-8000-000000000001",
                    "encryption": "none"
                },
                "streamSettings": {
                    "network": "xhttp",
                    "security": "reality",
                    "realitySettings": {
                        "serverName": "reality.example",
                        "publicKey": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
                    },
                    "xhttpSettings": {
                        "host": "reality.example",
                        "path": "/profile",
                        "mode": "stream-up",
                        "extra": {"downloadSettings": {"address": "other.example"}}
                    }
                }
            }]
        });
        let raw = panel.to_string();
        let (links, _) = parse_subscription(&raw);

        let fingerprints = relay_profile_fingerprints(&raw);
        let imported = profile_fingerprint_from_link(&links[0]).unwrap();

        assert_eq!(fingerprints.len(), 1);
        assert_eq!(fingerprints[0].outbound_digest, imported.outbound_digest);
        assert!(imported.relay_eligibility.is_eligible());
        assert_eq!(
            fingerprints[0].relay_eligibility,
            crate::relay::RelayEligibility::Ineligible(
                crate::relay::IneligibleReason::XhttpDownloadSettings
            )
        );
    }

    #[test]
    fn decode_subscription_body_decodes_base64_payload() {
        let links = "vless://uuid@example.com:443?type=tcp&security=reality&pbk=key\nvless://uuid2@host:443?type=ws&security=tls";
        let encoded = base64::engine::general_purpose::URL_SAFE.encode(links);
        let decoded = decode_subscription_body(&encoded);
        assert_eq!(decoded.len(), 2);
        assert!(decoded[0].starts_with("vless://"));
    }

    #[test]
    fn parse_subscription_links_trims_and_filters_empty() {
        let raw = "\n  vless://uuid@host:443?type=tcp&security=reality&pbk=k  \n\n";
        let links = parse_subscription_links(raw);
        assert_eq!(links.len(), 1);
        assert_eq!(
            links[0],
            "vless://uuid@host:443?type=tcp&security=reality&pbk=k"
        );
    }
}
