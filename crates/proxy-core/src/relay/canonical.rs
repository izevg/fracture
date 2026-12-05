//! RFC 8785 (JCS) JSON canonicalization, `subscription_digest`, `outbound_digest`,
//! and static pre-normalization relay eligibility checks.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use url::Url;

use super::{Digest256, RelayError, CANONICAL_OUTBOUND_TAG};
use crate::protocol::vless::parsed_vless_profile_from_link;
use crate::xray::connect::{profile_identity, ProfileIdentity};

/// Why a profile cannot use a relay binding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "snake_case")]
pub enum IneligibleReason {
    #[error("profile is not a VLESS outbound")]
    NotVless,
    #[error("profile must have exactly one vnext endpoint")]
    MultipleOrMissingEndpoints,
    #[error("relay requires REALITY security (got `{0}`)")]
    UnsupportedSecurity(String),
    #[error("relay requires xhttp or tcp transport (got `{0}`)")]
    UnsupportedTransport(String),
    #[error("relay does not support split XHTTP downloadSettings")]
    XhttpDownloadSettings,
    #[error("relay does not support XHTTP mode `{0}`")]
    UnsupportedXhttpMode(String),
    #[error("relay does not support proxy chain (dialerProxy / proxySettings)")]
    ProxyChain,
    #[error("relay does not support explicit interface binding")]
    ExplicitInterfaceBinding,
    #[error("relay does not support unknown address override or unsupported raw parameter `{0}`")]
    UnsupportedRawParameter(String),
    #[error("relay rejects duplicate raw URI query parameter `{0}`")]
    DuplicateRawParameter(String),
    #[error("profile failed base VLESS parsing: {0}")]
    MalformedProfile(String),
}

/// Static relay eligibility verdict computed from raw profile inputs BEFORE
/// panel JSON normalization.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelayEligibility {
    Eligible,
    Ineligible(IneligibleReason),
}

impl RelayEligibility {
    #[must_use]
    pub fn is_eligible(&self) -> bool {
        matches!(self, Self::Eligible)
    }
}

/// Identity, canonical `outbound_digest`, and static relay eligibility for one
/// subscription profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileFingerprint {
    pub profile_identity: ProfileIdentity,
    pub outbound_digest: Digest256,
    pub relay_eligibility: RelayEligibility,
}

/// Computes `subscription_digest`: SHA-256 of the raw HTTP-decoded response body
/// bytes BEFORE UTF-8 decoding, trim, base64, or JSON parsing.
#[must_use]
pub fn subscription_digest(raw_body_bytes: &[u8]) -> Digest256 {
    sha256_hex(raw_body_bytes)
}

/// Builds the canonical effective VLESS outbound JSON with tag `"proxy"`,
/// before overlay, adapter selection, and interface binding.
pub fn canonical_outbound_from_link(link: &str) -> Result<Value, RelayError> {
    let parsed = parsed_vless_profile_from_link(link, CANONICAL_OUTBOUND_TAG)
        .map_err(|err| RelayError::OutboundBuild(err.user_message))?;
    if !parsed.descriptor.supported {
        let reason = parsed
            .descriptor
            .warnings
            .first()
            .cloned()
            .unwrap_or_else(|| "unsupported VLESS profile".to_string());
        return Err(RelayError::OutboundBuild(reason));
    }
    Ok(parsed.outbound)
}

/// Computes `outbound_digest`: SHA-256 of the RFC 8785 canonical JSON of the
/// effective VLESS outbound with `tag` normalized to `"proxy"`.
pub fn outbound_digest(outbound: &Value) -> Result<Digest256, RelayError> {
    let mut canonical_obj = outbound.clone();
    if let Some(map) = canonical_obj.as_object_mut() {
        map.insert("tag".to_string(), json!(CANONICAL_OUTBOUND_TAG));
    }
    let canonical = canonicalize_json_rfc8785(&canonical_obj)?;
    Ok(sha256_hex(canonical.as_bytes()))
}

/// Computes `ProfileIdentity`, canonical `outbound_digest`, and static relay
/// eligibility from a raw VLESS URI.
pub fn profile_fingerprint_from_link(link: &str) -> Result<ProfileFingerprint, RelayError> {
    let relay_eligibility = inspect_raw_vless_eligibility(link);
    let outbound = canonical_outbound_from_link(link)?;
    let identity = profile_identity(&outbound)
        .ok_or_else(|| RelayError::OutboundBuild("built outbound lacks identity fields".into()))?;
    let digest = outbound_digest(&outbound)?;
    Ok(ProfileFingerprint {
        profile_identity: identity,
        outbound_digest: digest,
        relay_eligibility,
    })
}

/// Inspects a raw VLESS URI BEFORE normalization to determine relay eligibility.
#[must_use]
pub fn inspect_raw_vless_eligibility(raw_link: &str) -> RelayEligibility {
    let Ok(parsed) = Url::parse(raw_link) else {
        return RelayEligibility::Ineligible(IneligibleReason::MalformedProfile(
            "invalid URI".into(),
        ));
    };
    if parsed.scheme() != "vless" {
        return RelayEligibility::Ineligible(IneligibleReason::NotVless);
    }

    let mut transport = "tcp".to_string();
    let mut security = "tls".to_string();
    let mut xhttp_mode: Option<String> = None;
    let mut seen_keys = BTreeSet::new();

    for (k, v) in parsed.query_pairs() {
        if !seen_keys.insert(k.to_string()) {
            return RelayEligibility::Ineligible(IneligibleReason::DuplicateRawParameter(
                k.to_string(),
            ));
        }
        match k.as_ref() {
            "type" => transport = v.to_ascii_lowercase(),
            "security" => security = v.to_ascii_lowercase(),
            "mode" => xhttp_mode = Some(v.to_ascii_lowercase()),
            "extra" => {
                // Mirror `vless.rs::parse_extra`: decode an extra percent-encoding
                // layer (handles double-encoded URIs) and require a JSON object.
                let decoded = percent_decode_utf8(v.as_ref());
                let Ok(extra_val) = serde_json::from_str::<Value>(&decoded) else {
                    return RelayEligibility::Ineligible(IneligibleReason::MalformedProfile(
                        "invalid xhttp extra JSON".into(),
                    ));
                };
                if !extra_val.is_object() {
                    return RelayEligibility::Ineligible(IneligibleReason::MalformedProfile(
                        "xhttp extra must decode to a JSON object".into(),
                    ));
                }
                if extra_val.get("downloadSettings").is_some() {
                    return RelayEligibility::Ineligible(IneligibleReason::XhttpDownloadSettings);
                }
                if has_proxy_chain_or_interface(&extra_val) {
                    return RelayEligibility::Ineligible(IneligibleReason::ProxyChain);
                }
            }
            "dialerProxy" | "proxySettings" => {
                if !v.is_empty() {
                    return RelayEligibility::Ineligible(IneligibleReason::ProxyChain);
                }
            }
            "interface" => {
                if !v.is_empty() {
                    return RelayEligibility::Ineligible(
                        IneligibleReason::ExplicitInterfaceBinding,
                    );
                }
            }
            // 3x-ui advertises its REALITY key-share hint in VLESS URLs.
            // The pinned Xray negotiates it through the existing fingerprint.
            "support-x25519mlkem768" if v == "true" => {}
            // Known safe VLESS URI query parameters
            "encryption" | "flow" | "sni" | "fp" | "pbk" | "sid" | "spx" | "path" | "host"
            | "alpn" | "headerType" | "seed" | "serviceName" | "authority" | "pqv"
            | "mldsa65Verify" | "x_padding_bytes" => {}
            other => {
                return RelayEligibility::Ineligible(IneligibleReason::UnsupportedRawParameter(
                    other.to_string(),
                ));
            }
        }
    }

    if security != "reality" {
        return RelayEligibility::Ineligible(IneligibleReason::UnsupportedSecurity(security));
    }
    match transport.as_str() {
        "tcp" => RelayEligibility::Eligible,
        "xhttp" => {
            if let Some(mode) = xhttp_mode.as_deref() {
                if !matches!(mode, "" | "auto" | "stream-up") {
                    return RelayEligibility::Ineligible(IneligibleReason::UnsupportedXhttpMode(
                        mode.to_string(),
                    ));
                }
            }
            RelayEligibility::Eligible
        }
        other => {
            RelayEligibility::Ineligible(IneligibleReason::UnsupportedTransport(other.to_string()))
        }
    }
}

/// Inspects a raw 3x-ui / Xray panel JSON outbound object BEFORE normalization
/// to determine relay eligibility.
#[must_use]
pub fn inspect_raw_panel_json_eligibility(raw_outbound: &Value) -> RelayEligibility {
    if raw_outbound.get("protocol").and_then(Value::as_str) != Some("vless") {
        return RelayEligibility::Ineligible(IneligibleReason::NotVless);
    }
    if raw_outbound
        .pointer("/proxySettings/tag")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty())
    {
        return RelayEligibility::Ineligible(IneligibleReason::ProxyChain);
    }
    if raw_outbound
        .pointer("/streamSettings/sockopt/dialerProxy")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty())
    {
        return RelayEligibility::Ineligible(IneligibleReason::ProxyChain);
    }
    if raw_outbound
        .pointer("/streamSettings/sockopt/interface")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty())
    {
        return RelayEligibility::Ineligible(IneligibleReason::ExplicitInterfaceBinding);
    }
    if raw_outbound
        .get("sendThrough")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty() && s != "0.0.0.0" && s != "::")
    {
        return RelayEligibility::Ineligible(IneligibleReason::UnsupportedRawParameter(
            "sendThrough".into(),
        ));
    }

    // Check endpoint count: either `settings.vnext` (length 1) or flat `settings.address` + `port`.
    let settings = &raw_outbound["settings"];
    if let Some(vnext) = settings.get("vnext").and_then(Value::as_array) {
        if vnext.len() != 1 {
            return RelayEligibility::Ineligible(IneligibleReason::MultipleOrMissingEndpoints);
        }
    } else if settings.get("address").and_then(Value::as_str).is_none()
        || settings.get("port").and_then(Value::as_u64).is_none()
    {
        return RelayEligibility::Ineligible(IneligibleReason::MultipleOrMissingEndpoints);
    }

    let stream = &raw_outbound["streamSettings"];
    let security = stream
        .get("security")
        .and_then(Value::as_str)
        .unwrap_or("none");
    if security != "reality" {
        return RelayEligibility::Ineligible(IneligibleReason::UnsupportedSecurity(
            security.to_string(),
        ));
    }

    let network = stream
        .get("network")
        .and_then(Value::as_str)
        .unwrap_or("tcp");
    match network {
        "tcp" => RelayEligibility::Eligible,
        "xhttp" => {
            let xhttp = &stream["xhttpSettings"];
            if xhttp.get("downloadSettings").is_some()
                || xhttp.pointer("/extra/downloadSettings").is_some()
            {
                return RelayEligibility::Ineligible(IneligibleReason::XhttpDownloadSettings);
            }
            if let Some(mode) = xhttp.get("mode").and_then(Value::as_str) {
                if !matches!(mode, "" | "auto" | "stream-up") {
                    return RelayEligibility::Ineligible(IneligibleReason::UnsupportedXhttpMode(
                        mode.to_string(),
                    ));
                }
            }
            RelayEligibility::Eligible
        }
        other => {
            RelayEligibility::Ineligible(IneligibleReason::UnsupportedTransport(other.to_string()))
        }
    }
}

fn has_proxy_chain_or_interface(value: &Value) -> bool {
    value
        .pointer("/sockopt/dialerProxy")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty())
        || value
            .pointer("/sockopt/interface")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty())
}

fn percent_decode_utf8(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Serializes a [`serde_json::Value`] according to RFC 8785 (JSON Canonicalization
/// Scheme / JCS).
///
/// - Object properties are sorted by UTF-16 code units (RFC 8785 §3.2.3).
/// - No insignificant whitespace.
/// - Strings use minimal escaping per RFC 8785 §3.2.2.2.
/// - Numbers are formatted deterministically (exact integers, finite floats).
pub fn canonicalize_json_rfc8785(value: &Value) -> Result<String, RelayError> {
    let mut out = String::new();
    write_jcs_value(value, &mut out)?;
    Ok(out)
}

fn write_jcs_value(value: &Value, out: &mut String) -> Result<(), RelayError> {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Number(num) => write_jcs_number(num, out)?,
        Value::String(s) => write_jcs_string(s, out),
        Value::Array(items) => {
            out.push('[');
            for (idx, item) in items.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                write_jcs_value(item, out)?;
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut entries: Vec<(&String, &Value)> = map.iter().collect();
            entries.sort_by(|(a, _), (b, _)| cmp_utf16(a, b));
            out.push('{');
            for (idx, (k, v)) in entries.into_iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                write_jcs_string(k, out);
                out.push(':');
                write_jcs_value(v, out)?;
            }
            out.push('}');
        }
    }
    Ok(())
}

fn cmp_utf16(a: &str, b: &str) -> std::cmp::Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

fn write_jcs_string(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{0008}' => out.push_str("\\b"),
            '\u{000C}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                use std::fmt::Write as _;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn write_jcs_number(num: &serde_json::Number, out: &mut String) -> Result<(), RelayError> {
    if let Some(i) = num.as_i64() {
        out.push_str(&i.to_string());
        return Ok(());
    }
    if let Some(u) = num.as_u64() {
        out.push_str(&u.to_string());
        return Ok(());
    }
    let Some(f) = num.as_f64() else {
        return Err(RelayError::NonCanonicalJson("unrepresentable JSON number"));
    };
    if !f.is_finite() {
        return Err(RelayError::NonCanonicalJson(
            "NaN and Infinity are forbidden in RFC 8785",
        ));
    }
    if f == 0.0 {
        out.push('0');
        return Ok(());
    }
    if f.fract() == 0.0 && f.abs() < 9_007_199_254_740_992.0 {
        #[allow(clippy::cast_possible_truncation)]
        let i = f as i64;
        out.push_str(&i.to_string());
        return Ok(());
    }
    out.push_str(&f.to_string());
    Ok(())
}

fn sha256_hex(bytes: &[u8]) -> Digest256 {
    let digest = Sha256::digest(bytes);
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    Digest256::parse(hex).expect("SHA-256 produces 64 lowercase hex chars")
}
