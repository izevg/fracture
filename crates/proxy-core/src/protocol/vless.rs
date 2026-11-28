//! VLESS subscription link parsing and outbound JSON generation.

use std::collections::HashMap;

use serde_json::{json, Value};
use url::Url;

use crate::error::{IpcErrorKind, ProxyError};
use crate::profile::features::{build_profile_descriptor_from_vless_params, ProfileDescriptor};

/// Outbound transport classification for a VLESS link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VlessKind {
    Reality,
    Xhttp,
    Ws,
}

impl VlessKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Reality => "reality",
            Self::Xhttp => "xhttp",
            Self::Ws => "ws",
        }
    }
}

/// Prefix used for generated proxy outbound tags.
pub const PROXY_SELECTOR: &str = "proxy-";

/// Parsed VLESS profile: outbound JSON plus redacted UI-safe descriptor.
#[derive(Debug, Clone)]
pub struct ParsedVlessProfile {
    pub kind: VlessKind,
    pub outbound: Value,
    pub descriptor: ProfileDescriptor,
}

/// Parses a VLESS link into outbound JSON and a redacted profile descriptor.
pub fn parsed_vless_profile_from_link(
    link: &str,
    tag: &str,
) -> Result<ParsedVlessProfile, ProxyError> {
    let parsed = Url::parse(link).map_err(|err| invalid_link(err.to_string()))?;
    let query = parse_query(&parsed);

    if parsed.scheme() != "vless" {
        return Err(invalid_link(format!(
            "unsupported link scheme: {}",
            parsed.scheme()
        )));
    }

    let hostname = parsed
        .host_str()
        .ok_or_else(|| invalid_link("vless link must include host and uuid"))?;
    if parsed.username().is_empty() {
        return Err(invalid_link("vless link must include host and uuid"));
    }

    let transport_type = first(&query, "type", "tcp");
    let security = first(&query, "security", "tls");
    let flow = first_opt(&query, "flow");
    let xhttp_mode = first_opt(&query, "mode");
    let path = first_opt(&query, "path");
    let sni = first_opt(&query, "sni");
    let host = first_opt(&query, "host");
    let fp = first_opt(&query, "fp");

    let descriptor = build_profile_descriptor_from_vless_params(
        tag,
        link,
        &transport_type,
        &security,
        flow.as_deref(),
        xhttp_mode.as_deref(),
        path.as_deref(),
        sni.as_deref(),
        host.as_deref(),
        fp.as_deref(),
    );

    if !descriptor.supported {
        return Ok(ParsedVlessProfile {
            kind: VlessKind::Reality,
            outbound: json!({}),
            descriptor,
        });
    }

    let kind = classify_vless(&query)?;
    let outbound = match kind {
        VlessKind::Reality => reality_outbound(&parsed, &query, tag, hostname),
        VlessKind::Xhttp => xhttp_outbound(&parsed, &query, tag, hostname),
        VlessKind::Ws => ws_outbound(&parsed, &query, tag, hostname),
    }?;

    Ok(ParsedVlessProfile {
        kind,
        outbound,
        descriptor,
    })
}

/// Parses a VLESS link and builds the corresponding Xray outbound JSON.
pub fn outbound_from_link(link: &str, tag: &str) -> Result<(VlessKind, Value), ProxyError> {
    let parsed = parsed_vless_profile_from_link(link, tag)?;
    if !parsed.descriptor.supported {
        let detail = parsed
            .descriptor
            .warnings
            .first()
            .cloned()
            .unwrap_or_else(|| "unsupported vless profile".to_string());
        return Err(invalid_link(detail));
    }
    Ok((parsed.kind, parsed.outbound))
}

fn invalid_link(context: impl Into<String>) -> ProxyError {
    ProxyError::with_debug(
        IpcErrorKind::InvalidInput,
        "subscription.link_invalid",
        "Invalid VLESS subscription link",
        context,
    )
}

fn parse_query(url: &Url) -> HashMap<String, String> {
    let mut query = HashMap::new();
    for (key, value) in url.query_pairs() {
        query.entry(key.into_owned()).or_insert(value.into_owned());
    }
    query
}

fn first(query: &HashMap<String, String>, key: &str, default: &str) -> String {
    query
        .get(key)
        .map(String::as_str)
        .unwrap_or(default)
        .to_string()
}

fn first_opt(query: &HashMap<String, String>, key: &str) -> Option<String> {
    query.get(key).cloned()
}

fn split_csv(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(String::from)
        .collect()
}

fn classify_vless(query: &HashMap<String, String>) -> Result<VlessKind, ProxyError> {
    let transport_type = first(query, "type", "tcp");
    let security = first(query, "security", "tls");

    if transport_type == "tcp" && security == "reality" {
        return Ok(VlessKind::Reality);
    }
    if transport_type == "xhttp" {
        return Ok(VlessKind::Xhttp);
    }
    if transport_type == "ws" {
        return Ok(VlessKind::Ws);
    }

    Err(invalid_link(format!(
        "unsupported vless transport/security: type={transport_type}, security={security}"
    )))
}

fn user_from_link(parsed: &Url, query: &HashMap<String, String>) -> Value {
    let mut user = json!({
        "id": parsed.username(),
        "encryption": first(query, "encryption", "none"),
    });

    if let Some(flow) = first_opt(query, "flow") {
        user["flow"] = json!(flow);
    }

    user
}

fn base_outbound(
    parsed: &Url,
    query: &HashMap<String, String>,
    tag: &str,
    hostname: &str,
    stream_settings: Value,
) -> Value {
    json!({
        "tag": tag,
        "protocol": "vless",
        "settings": {
            "vnext": [{
                "address": hostname,
                "port": parsed.port().unwrap_or(443),
                "users": [user_from_link(parsed, query)],
            }],
        },
        "streamSettings": stream_settings,
    })
}

fn apply_tls(stream_settings: &mut Value, query: &HashMap<String, String>, server_name: &str) {
    stream_settings["security"] = json!("tls");
    let mut tls_settings = json!({
        "serverName": server_name,
        "allowInsecure": false,
    });

    if let Some(fingerprint) = first_opt(query, "fp") {
        tls_settings["fingerprint"] = json!(normalized_fingerprint(&fingerprint));
    }
    if let Some(alpn) = first_opt(query, "alpn") {
        tls_settings["alpn"] = json!(split_csv(&alpn));
    }

    stream_settings["tlsSettings"] = tls_settings;
}

// The replacement is `firefox`: on the pinned Xray 26.3.27 a `chrome` ClientHello
/// is not authenticated by the REALITY/XHTTP servers we run against (the server
/// proxies it to its dest: "received real certificate"), while `firefox` and
/// `safari` pass (lead A/B, canon.proxy-dead-rc).
const DEFAULT_UTLS_FINGERPRINT: &str = "firefox";

/// Maps a link `fp` to a deterministic uTLS fingerprint for `security=tls` and REALITY.
///
/// xray-core (`transport/internet/tls/tls.go` `init()`) resolves `random` and
/// `randomized` once per process, and uTLS `HelloRandomized` builds a fresh
/// random ClientHello. Some rolls cap at TLS 1.2 or lack the X25519 share:
/// REALITY then fails with "received real certificate", and a TLS 1.3-only
/// edge answers with a `protocol_version` alert (intermittent per-connection
/// failures). In-process libXray (Android) keeps a bad roll across reconnects.
/// So these values are normalized to [`DEFAULT_UTLS_FINGERPRINT`] for both securities; all others
/// stay verbatim.
fn normalized_fingerprint(raw: &str) -> &str {
    if is_random_fingerprint(raw) {
        DEFAULT_UTLS_FINGERPRINT
    } else {
        raw
    }
}

/// True for the uTLS fingerprints that roll a random ClientHello (case-insensitive).
pub(crate) fn is_random_fingerprint(raw: &str) -> bool {
    matches!(
        raw.to_ascii_lowercase().as_str(),
        "random" | "randomized" | "randomizednoalpn"
    )
}

fn apply_reality(
    stream_settings: &mut Value,
    query: &HashMap<String, String>,
    server_name: &str,
) -> Result<(), ProxyError> {
    let public_key =
        first_opt(query, "pbk").ok_or_else(|| invalid_link("reality vless link is missing pbk"))?;

    stream_settings["security"] = json!("reality");
    let mut reality_settings = json!({
        "serverName": server_name,
        "publicKey": public_key,
    });

    if let Some(fingerprint) = first_opt(query, "fp") {
        reality_settings["fingerprint"] = json!(normalized_fingerprint(&fingerprint));
    }
    if let Some(short_id) = first_opt(query, "sid") {
        reality_settings["shortId"] = json!(short_id);
    }
    if let Some(spider_x) = first_opt(query, "spx") {
        reality_settings["spiderX"] = json!(spider_x);
    }
    let mldsa65_verify = first_opt(query, "mldsa65Verify").or_else(|| first_opt(query, "pqv"));
    if let Some(mldsa65_verify) = mldsa65_verify {
        reality_settings["mldsa65Verify"] = json!(mldsa65_verify);
    }

    stream_settings["realitySettings"] = reality_settings;
    Ok(())
}

fn secure_stream_settings(
    network: &str,
    query: &HashMap<String, String>,
    server_name: &str,
) -> Result<Value, ProxyError> {
    let mut stream_settings = json!({ "network": network });
    let security = first(query, "security", "tls");

    match security.as_str() {
        "tls" => apply_tls(&mut stream_settings, query, server_name),
        "reality" => apply_reality(&mut stream_settings, query, server_name)?,
        "none" | "" => {
            stream_settings["security"] = json!("none");
        }
        _ => {
            return Err(invalid_link(format!("unsupported security: {security}")));
        }
    }

    Ok(stream_settings)
}

fn parse_extra(
    raw_extra: Option<&str>,
    query: &HashMap<String, String>,
) -> Result<Value, ProxyError> {
    let mut extra = serde_json::Map::new();

    if let Some(raw_extra) = raw_extra {
        let decoded = percent_decode(raw_extra);
        let parsed: Value = serde_json::from_str(&decoded)
            .map_err(|err| invalid_link(format!("invalid xhttp extra JSON: {err}")))?;
        let Value::Object(map) = parsed else {
            return Err(invalid_link("extra must decode to a JSON object"));
        };
        extra = map;
    }

    let padding = first(query, "x_padding_bytes", "");
    if !padding.is_empty() && !extra.contains_key("xPaddingBytes") {
        extra.insert("xPaddingBytes".to_string(), json!(padding));
    }

    Ok(Value::Object(extra))
}

fn ws_outbound(
    parsed: &Url,
    query: &HashMap<String, String>,
    tag: &str,
    hostname: &str,
) -> Result<Value, ProxyError> {
    let host_header = first_opt(query, "host").unwrap_or_else(|| hostname.to_string());
    let sni = first_opt(query, "sni").unwrap_or_else(|| host_header.clone());
    let path = {
        let path = first(query, "path", "/");
        if path.is_empty() {
            "/".to_string()
        } else {
            path
        }
    };

    let mut stream_settings = secure_stream_settings("ws", query, &sni)?;
    let mut ws_settings = json!({ "path": path });
    if !host_header.is_empty() {
        ws_settings["host"] = json!(host_header);
    }
    stream_settings["wsSettings"] = ws_settings;

    Ok(base_outbound(parsed, query, tag, hostname, stream_settings))
}

fn xhttp_outbound(
    parsed: &Url,
    query: &HashMap<String, String>,
    tag: &str,
    hostname: &str,
) -> Result<Value, ProxyError> {
    let host_header = first_opt(query, "host").unwrap_or_else(|| hostname.to_string());
    let sni = first_opt(query, "sni").unwrap_or_else(|| host_header.clone());
    let path = {
        let path = first(query, "path", "/");
        if path.is_empty() {
            "/".to_string()
        } else {
            path
        }
    };
    let mode = first_opt(query, "mode");
    let extra = parse_extra(first_opt(query, "extra").as_deref(), query)?;

    let mut stream_settings = secure_stream_settings("xhttp", query, &sni)?;
    let mut xhttp_settings = json!({
        "host": host_header,
        "path": path,
    });
    if let Some(mode) = mode {
        xhttp_settings["mode"] = json!(mode);
    }
    if !extra.as_object().is_some_and(|map| map.is_empty()) {
        xhttp_settings["extra"] = extra;
    }
    stream_settings["xhttpSettings"] = xhttp_settings;

    Ok(base_outbound(parsed, query, tag, hostname, stream_settings))
}

fn reality_outbound(
    parsed: &Url,
    query: &HashMap<String, String>,
    tag: &str,
    hostname: &str,
) -> Result<Value, ProxyError> {
    let sni = first_opt(query, "sni")
        .or_else(|| first_opt(query, "host"))
        .unwrap_or_else(|| hostname.to_string());
    let stream_settings = secure_stream_settings("tcp", query, &sni)?;

    Ok(base_outbound(parsed, query, tag, hostname, stream_settings))
}

fn percent_decode(value: &str) -> String {
    let mut bytes = Vec::with_capacity(value.len());
    let raw = value.as_bytes();
    let mut index = 0;

    while index < raw.len() {
        match raw[index] {
            b'%' if index + 2 < raw.len() => {
                let hex = &raw[index + 1..index + 3];
                if let Ok(parsed) = u8::from_str_radix(std::str::from_utf8(hex).unwrap_or(""), 16) {
                    bytes.push(parsed);
                    index += 3;
                    continue;
                }
                bytes.push(b'%');
            }
            b'+' => bytes.push(b' '),
            byte => bytes.push(byte),
        }
        index += 1;
    }

    String::from_utf8_lossy(&bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::features::{
        ProfileFeature, ProfileProtocol, ProfileSecurity, ProfileTransport,
    };

    const REALITY_LINK: &str = "vless://11111111-1111-1111-1111-111111111111@reality.example.com:443?type=tcp&security=reality&pbk=test-pbk&sni=sni.example.com&fp=chrome&flow=xtls-rprx-vision#My%20Reality%20Node";

    const XHTTP_LINK: &str = "vless://11111111-1111-1111-1111-111111111111@entry.example.com:443?type=xhttp&security=reality&path=/stream/v1&mode=stream-up&host=entry.example.com&pbk=test-pbk";

    const WS_LINK: &str = "vless://11111111-1111-1111-1111-111111111111@ws.example.com:443?type=ws&security=tls&path=/ws-path&host=ws-host.example.com&sni=ws-sni.example.com&fp=chrome#WS%20Profile";

    fn descriptor_json_has_no_secrets(desc: &ProfileDescriptor) -> bool {
        let json = serde_json::to_string(desc).expect("descriptor serializes");
        !json.contains("pbk")
            && !json.contains("test-pbk")
            && !json.contains("11111111-1111-1111-1111-111111111111")
            && !json.contains("sid")
    }

    #[test]
    fn outbound_from_link_builds_reality_outbound() {
        let (kind, outbound) = outbound_from_link(REALITY_LINK, "proxy-reality-1").unwrap();
        assert_eq!(kind, VlessKind::Reality);
        assert_eq!(outbound["protocol"], "vless");
        assert_eq!(outbound["streamSettings"]["security"], "reality");
        assert_eq!(
            outbound["streamSettings"]["realitySettings"]["publicKey"],
            "test-pbk"
        );
    }

    #[test]
    fn outbound_from_link_rejects_missing_pbk() {
        let link =
            "vless://11111111-1111-1111-1111-111111111111@host:443?type=tcp&security=reality";
        assert!(outbound_from_link(link, "proxy-reality-1").is_err());
    }

    #[test]
    fn parsed_vless_profile_reality_descriptor_fields() {
        let parsed = parsed_vless_profile_from_link(REALITY_LINK, "proxy-reality-1").unwrap();
        let desc = &parsed.descriptor;

        assert_eq!(parsed.kind, VlessKind::Reality);
        assert!(desc.supported);
        assert_eq!(desc.protocol, ProfileProtocol::Vless);
        assert_eq!(desc.transport, ProfileTransport::Tcp);
        assert_eq!(desc.security, ProfileSecurity::Reality);
        assert_eq!(desc.flow.as_deref(), Some("xtls-rprx-vision"));
        assert_eq!(desc.sni.as_deref(), Some("sni.example.com"));
        assert_eq!(desc.display_name, "My Reality Node");
        assert_eq!(
            parsed.outbound["streamSettings"]["realitySettings"]["fingerprint"],
            "chrome"
        );
        assert!(desc.features.contains(&ProfileFeature::FlowVision));
        assert!(desc.features.contains(&ProfileFeature::SecurityReality));
        assert!(descriptor_json_has_no_secrets(desc));
    }

    #[test]
    fn parsed_vless_profile_xhttp_descriptor_fields() {
        let parsed = parsed_vless_profile_from_link(XHTTP_LINK, "proxy-xhttp-1").unwrap();
        let desc = &parsed.descriptor;

        assert_eq!(parsed.kind, VlessKind::Xhttp);
        assert!(desc.supported);
        assert_eq!(desc.transport, ProfileTransport::Xhttp);
        assert_eq!(desc.xhttp_mode.as_deref(), Some("stream-up"));
        assert_eq!(desc.path.as_deref(), Some("/stream/v1"));
        assert_eq!(desc.host.as_deref(), Some("entry.example.com"));
        assert!(desc.features.contains(&ProfileFeature::TransportXhttp));
        assert!(descriptor_json_has_no_secrets(desc));
    }

    #[test]
    fn parsed_vless_profile_ws_descriptor_fields() {
        let parsed = parsed_vless_profile_from_link(WS_LINK, "proxy-ws-1").unwrap();
        let desc = &parsed.descriptor;

        assert_eq!(parsed.kind, VlessKind::Ws);
        assert!(desc.supported);
        assert_eq!(desc.transport, ProfileTransport::Ws);
        assert_eq!(desc.security, ProfileSecurity::Tls);
        assert_eq!(desc.path.as_deref(), Some("/ws-path"));
        assert_eq!(desc.host.as_deref(), Some("ws-host.example.com"));
        assert_eq!(desc.sni.as_deref(), Some("ws-sni.example.com"));
        assert_eq!(desc.display_name, "WS Profile");
        assert_eq!(
            parsed.outbound["streamSettings"]["tlsSettings"]["fingerprint"],
            "chrome"
        );
        assert!(desc.features.contains(&ProfileFeature::TransportWs));
        assert!(desc.features.contains(&ProfileFeature::SecurityTls));
        assert!(descriptor_json_has_no_secrets(desc));
    }

    fn reality_fp(link_fp: Option<&str>, security: &str) -> Option<String> {
        let ty = if security == "tls" { "ws" } else { "tcp" };
        let fp = link_fp.map(|f| format!("&fp={f}")).unwrap_or_default();
        let link = format!(
            "vless://11111111-1111-1111-1111-111111111111@h.example.com:443?type={ty}&security={security}&pbk=k&sni=s.example.com{fp}"
        );
        let (_, ob) = outbound_from_link(&link, "proxy-fp-1").unwrap();
        let key = if security == "reality" {
            "realitySettings"
        } else {
            "tlsSettings"
        };
        ob["streamSettings"][key]["fingerprint"]
            .as_str()
            .map(str::to_owned)
    }

    #[test]
    fn reality_nondeterministic_fingerprints_map_to_default() {
        for fp in ["randomized", "random", "RandomizedNoALPN", "Random"] {
            assert_eq!(
                reality_fp(Some(fp), "reality").as_deref(),
                Some("firefox"),
                "{fp}"
            );
        }
    }

    #[test]
    fn reality_explicit_fingerprint_stays_verbatim() {
        assert_eq!(
            reality_fp(Some("firefox"), "reality").as_deref(),
            Some("firefox")
        );
    }

    #[test]
    fn reality_absent_fingerprint_stays_absent() {
        assert_eq!(reality_fp(None, "reality"), None);
    }

    #[test]
    fn tls_nondeterministic_fingerprints_map_to_default() {
        for fp in ["randomized", "random", "Random", "RandomizedNoALPN"] {
            assert_eq!(
                reality_fp(Some(fp), "tls").as_deref(),
                Some("firefox"),
                "{fp}"
            );
        }
    }

    #[test]
    fn tls_explicit_fingerprint_stays_verbatim() {
        assert_eq!(
            reality_fp(Some("firefox"), "tls").as_deref(),
            Some("firefox")
        );
    }

    #[test]
    fn tls_absent_fingerprint_stays_absent() {
        assert_eq!(reality_fp(None, "tls"), None);
    }
}
