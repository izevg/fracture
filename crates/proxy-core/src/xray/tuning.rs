//! Client-side Xray transport tuning overlays (presets applied after link parsing).

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::{IpcErrorKind, ProxyError};
use crate::profile::features::SubscriptionCapabilities;
use crate::protocol::vless::PROXY_SELECTOR;

/// Reference paths from Entry-node client templates (subscription link must include matching path).
pub const ENTRY_TEMPLATE_STREAM_UP_PATH: &str = "/stream/v1";
pub const ENTRY_TEMPLATE_PACKET_UP_PATH: &str = "/api/v1/data";

/// Client transport tuning profile (default: no overlay).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum TransportTuningProfile {
    #[default]
    Off,
    /// Safe `streamSettings.sockopt` defaults (`domainStrategy`, happy eyeballs, keepalive).
    Conservative,
    /// XHTTP `mode: stream-up` on xhttp outbounds (video/streams; path stays from subscription).
    XhttpStreamUp,
    /// XHTTP `mode: packet-up` on xhttp outbounds (low latency; path stays from subscription).
    XhttpPacketUp,
    /// Experimental `freedom` outbound fragmentation on the `direct` outbound only.
    /// Does not fragment VLESS/proxy selector traffic — not a subscription DPI/TSPU preset.
    FragmentExperimental,
    /// Experimental `streamSettings.finalmask` overlay (requires newer Xray; validate with `xray -test`).
    FinalmaskExperimental,
    /// Advanced: merge validated client overlay JSON (`sockopt`, optional `xhttp_mode`).
    CustomJsonOverlay,
}

/// Persisted tuning options in `AppConfig`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct TransportTuningConfig {
    #[serde(default)]
    pub profile: TransportTuningProfile,
    /// Raw JSON for `custom_json_overlay` profile only (`sockopt` object, optional `xhttp_mode` string).
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_overlay: Option<String>,
}

/// Minimum pinned Xray tag that supports `streamSettings.finalmask` overlays.
pub const FINALMASK_MIN_XRAY_VERSION: &str = "25.10.15";

/// Validates tuning against the resolved Xray binary version (e.g. `xray version` stdout line).
pub fn validate_transport_tuning(
    tuning: &TransportTuningConfig,
    xray_version_line: Option<&str>,
) -> Result<(), ProxyError> {
    if tuning.profile != TransportTuningProfile::FinalmaskExperimental {
        return Ok(());
    }

    let detected = xray_version_line.and_then(parse_xray_semver);
    let required = parse_xray_semver(FINALMASK_MIN_XRAY_VERSION).expect("pinned finalmask version");

    match detected {
        Some(found) if found >= required => Ok(()),
        Some(_) => Err(ProxyError::with_debug(
            IpcErrorKind::InvalidInput,
            "tuning.finalmask_xray_too_old",
            format!("Finalmask preset requires Xray {FINALMASK_MIN_XRAY_VERSION} or newer"),
            format!("detected: {:?}", xray_version_line),
        )),
        None => Err(ProxyError::new(
            IpcErrorKind::InvalidInput,
            "tuning.finalmask_xray_unknown",
            "Finalmask preset requires a detected Xray version (install or build the pinned binary)",
        )),
    }
}

fn tuning_profile_capability_key(profile: &TransportTuningProfile) -> &'static str {
    match profile {
        TransportTuningProfile::Off => "off",
        TransportTuningProfile::Conservative => "conservative",
        TransportTuningProfile::XhttpStreamUp => "xhttp_stream_up",
        TransportTuningProfile::XhttpPacketUp => "xhttp_packet_up",
        TransportTuningProfile::FragmentExperimental => "fragment_experimental",
        TransportTuningProfile::FinalmaskExperimental => "finalmask_experimental",
        TransportTuningProfile::CustomJsonOverlay => "custom_json_overlay",
    }
}

/// Validates that the selected tuning preset is allowed for the subscription capabilities.
pub fn validate_transport_tuning_capabilities(
    tuning: &TransportTuningConfig,
    capabilities: Option<&SubscriptionCapabilities>,
) -> Result<(), ProxyError> {
    if tuning.profile == TransportTuningProfile::Off {
        return Ok(());
    }

    let Some(caps) = capabilities else {
        return Err(ProxyError::new(
            IpcErrorKind::InvalidInput,
            "tuning.subscription_required",
            "Install a subscription before applying transport tuning presets.",
        ));
    };

    let key = tuning_profile_capability_key(&tuning.profile);
    if caps
        .available_tuning_profiles
        .iter()
        .any(|entry| entry == key)
    {
        return Ok(());
    }

    Err(ProxyError::new(
        IpcErrorKind::InvalidInput,
        "tuning.preset_unavailable",
        format!("Transport tuning preset '{key}' is not available for this subscription"),
    ))
}

/// Validates tuning against runtime version and subscription capability gates.
pub fn validate_transport_tuning_full(
    tuning: &TransportTuningConfig,
    xray_version_line: Option<&str>,
    capabilities: Option<&SubscriptionCapabilities>,
) -> Result<(), ProxyError> {
    validate_transport_tuning(tuning, xray_version_line)?;
    validate_transport_tuning_capabilities(tuning, capabilities)
}

/// Returns true when the resolved Xray version supports the finalmask experimental preset.
pub fn supports_finalmask_preset(xray_version_line: Option<&str>) -> bool {
    let detected = xray_version_line.and_then(parse_xray_semver);
    let required = parse_xray_semver(FINALMASK_MIN_XRAY_VERSION).expect("pinned finalmask version");
    detected.is_some_and(|found| found >= required)
}

fn parse_xray_semver(version_line: &str) -> Option<(u32, u32, u32)> {
    let token = version_line
        .split_whitespace()
        .find(|part| part.chars().next().is_some_and(|ch| ch.is_ascii_digit()))?;
    let mut parts = token.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    Some((major, minor, patch))
}

/// Applies the selected tuning profile to generated outbounds (after `outbound_from_link`).
pub fn apply_transport_tuning(
    outbounds: &mut [Value],
    tuning: &TransportTuningConfig,
) -> Result<(), ProxyError> {
    match tuning.profile {
        TransportTuningProfile::Off => Ok(()),
        TransportTuningProfile::Conservative => {
            apply_conservative_to_proxy_outbounds(outbounds);
            Ok(())
        }
        TransportTuningProfile::XhttpStreamUp => {
            apply_conservative_to_proxy_outbounds(outbounds);
            apply_xhttp_mode_to_proxy_outbounds(outbounds, "stream-up");
            Ok(())
        }
        TransportTuningProfile::XhttpPacketUp => {
            apply_conservative_to_proxy_outbounds(outbounds);
            apply_xhttp_mode_to_proxy_outbounds(outbounds, "packet-up");
            Ok(())
        }
        TransportTuningProfile::FragmentExperimental => {
            apply_conservative_to_proxy_outbounds(outbounds);
            apply_fragment_to_direct_outbound(outbounds);
            Ok(())
        }
        TransportTuningProfile::FinalmaskExperimental => {
            apply_conservative_to_proxy_outbounds(outbounds);
            apply_finalmask_experimental(outbounds);
            Ok(())
        }
        TransportTuningProfile::CustomJsonOverlay => {
            apply_conservative_to_proxy_outbounds(outbounds);
            let overlay = parse_custom_overlay(tuning.custom_overlay.as_deref())?;
            apply_custom_overlay(outbounds, &overlay);
            Ok(())
        }
    }
}

/// Returns a copy of the config with secrets redacted for UI preview.
pub fn redact_xray_config(config: &Value) -> Value {
    let mut copy = config.clone();
    if let Some(outbounds) = copy.get_mut("outbounds").and_then(Value::as_array_mut) {
        for outbound in outbounds {
            redact_outbound(outbound);
        }
    }
    copy
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct CustomOverlay {
    #[serde(default)]
    sockopt: Option<Value>,
    #[serde(default)]
    xhttp_mode: Option<String>,
}

/// Sockopt keys allowed in custom overlay JSON (client-side only; validated before merge).
const ALLOWED_SOCKOPT_KEYS: &[&str] = &[
    "domainStrategy",
    "happyEyeballs",
    "tcpKeepAliveInterval",
    "tcpKeepAliveIdle",
    "tcpFastOpen",
    "tcpNoDelay",
    "tcpUserTimeout",
    "tcpMaxSeg",
    "tcpCongestion",
];

const ALLOWED_XHTTP_MODES: &[&str] = &["auto", "stream-up", "packet-up"];

fn parse_custom_overlay(raw: Option<&str>) -> Result<CustomOverlay, ProxyError> {
    let raw = raw
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or_default();
    if raw.is_empty() {
        return Err(ProxyError::new(
            IpcErrorKind::InvalidInput,
            "tuning.custom_overlay_empty",
            "Custom overlay JSON is required for the custom profile",
        ));
    }

    let overlay: CustomOverlay = serde_json::from_str(raw).map_err(|err| {
        ProxyError::with_debug(
            IpcErrorKind::InvalidInput,
            "tuning.custom_overlay_invalid",
            "Custom overlay JSON is invalid",
            err.to_string(),
        )
    })?;

    validate_custom_overlay(&overlay)?;
    Ok(overlay)
}

fn validate_custom_overlay(overlay: &CustomOverlay) -> Result<(), ProxyError> {
    if overlay.sockopt.is_none() && overlay.xhttp_mode.is_none() {
        return Err(ProxyError::new(
            IpcErrorKind::InvalidInput,
            "tuning.custom_overlay_empty",
            "Custom overlay must include sockopt and/or xhttp_mode",
        ));
    }

    if let Some(sockopt) = overlay.sockopt.as_ref() {
        let obj = sockopt.as_object().ok_or_else(|| {
            ProxyError::new(
                IpcErrorKind::InvalidInput,
                "tuning.custom_overlay_invalid",
                "sockopt must be a JSON object",
            )
        })?;
        for key in obj.keys() {
            if !ALLOWED_SOCKOPT_KEYS.contains(&key.as_str()) {
                return Err(ProxyError::with_debug(
                    IpcErrorKind::InvalidInput,
                    "tuning.custom_overlay_invalid",
                    format!("sockopt key '{key}' is not allowed in custom overlay"),
                    format!("allowed: {}", ALLOWED_SOCKOPT_KEYS.join(", ")),
                ));
            }
        }
    }

    if let Some(mode) = overlay.xhttp_mode.as_deref() {
        if !ALLOWED_XHTTP_MODES.contains(&mode) {
            return Err(ProxyError::with_debug(
                IpcErrorKind::InvalidInput,
                "tuning.custom_overlay_invalid",
                format!("xhttp_mode '{mode}' is not supported"),
                format!("allowed: {}", ALLOWED_XHTTP_MODES.join(", ")),
            ));
        }
    }

    Ok(())
}

fn apply_custom_overlay(outbounds: &mut [Value], overlay: &CustomOverlay) {
    if let Some(sockopt) = overlay.sockopt.as_ref() {
        for outbound in outbounds.iter_mut().filter(|o| is_proxy_outbound(o)) {
            merge_sockopt(outbound, sockopt);
        }
    }
    if let Some(mode) = overlay.xhttp_mode.as_deref() {
        apply_xhttp_mode_to_proxy_outbounds(outbounds, mode);
    }
}

fn apply_conservative_to_proxy_outbounds(outbounds: &mut [Value]) {
    let sockopt = json!({
        "domainStrategy": "UseIP",
        "happyEyeballs": { "prioritizeIPv6": false },
        "tcpKeepAliveInterval": 30,
        "tcpKeepAliveIdle": 30,
    });
    for outbound in outbounds.iter_mut().filter(|o| is_proxy_outbound(o)) {
        merge_sockopt(outbound, &sockopt);
    }
}

fn apply_xhttp_mode_to_proxy_outbounds(outbounds: &mut [Value], mode: &str) {
    for outbound in outbounds.iter_mut().filter(|o| is_proxy_outbound(o)) {
        let stream = outbound
            .as_object_mut()
            .and_then(|map| map.get_mut("streamSettings"))
            .and_then(Value::as_object_mut);
        if stream.is_none() {
            continue;
        }
        let stream = stream.expect("stream object");
        if stream.get("network").and_then(Value::as_str) != Some("xhttp") {
            continue;
        }
        let xhttp = stream.entry("xhttpSettings").or_insert_with(|| json!({}));
        if let Some(xhttp_obj) = xhttp.as_object_mut() {
            xhttp_obj.insert("mode".to_string(), json!(mode));
        }
    }
}

fn apply_fragment_to_direct_outbound(outbounds: &mut [Value]) {
    for outbound in outbounds.iter_mut() {
        if outbound.get("tag").and_then(Value::as_str) != Some("direct") {
            continue;
        }
        let outbound_map = outbound.as_object_mut();
        if outbound_map.is_none() {
            continue;
        }
        let outbound_map = outbound_map.expect("outbound object");
        if !outbound_map.contains_key("settings") {
            outbound_map.insert("settings".to_string(), json!({}));
        }
        let settings = outbound_map
            .get_mut("settings")
            .and_then(Value::as_object_mut);
        if settings.is_none() {
            continue;
        }
        settings.expect("settings object").insert(
            "fragment".to_string(),
            json!({
                "packets": "1-3",
                "length": "100-200",
                "interval": "10-20",
            }),
        );
        break;
    }
}

fn apply_finalmask_experimental(outbounds: &mut [Value]) {
    let finalmask = json!({
        "type": "tlshello",
        "settings": {
            "padding": "100-500",
        },
    });
    for outbound in outbounds.iter_mut().filter(|o| is_proxy_outbound(o)) {
        let stream = outbound
            .as_object_mut()
            .and_then(|map| map.get_mut("streamSettings"))
            .and_then(Value::as_object_mut);
        if let Some(stream) = stream {
            stream.insert("finalmask".to_string(), finalmask.clone());
        }
    }
}

fn merge_sockopt(outbound: &mut Value, overlay: &Value) {
    let stream = outbound
        .as_object_mut()
        .and_then(|map| map.get_mut("streamSettings"))
        .and_then(Value::as_object_mut);
    if stream.is_none() {
        return;
    }
    let stream = stream.expect("stream object");
    let sockopt = stream.entry("sockopt").or_insert_with(|| json!({}));
    if let (Some(sockopt_obj), Some(overlay_obj)) = (sockopt.as_object_mut(), overlay.as_object()) {
        for (key, value) in overlay_obj {
            sockopt_obj.insert(key.clone(), value.clone());
        }
    }
}

fn is_proxy_outbound(outbound: &Value) -> bool {
    outbound
        .get("tag")
        .and_then(Value::as_str)
        .is_some_and(|tag| tag.starts_with(PROXY_SELECTOR))
}

fn redact_outbound(outbound: &mut Value) {
    if let Some(vnext) = outbound
        .pointer_mut("/settings/vnext")
        .and_then(Value::as_array_mut)
    {
        for server in vnext {
            if let Some(address) = server.get_mut("address") {
                *address = json!(redact_host(address.as_str().unwrap_or("")));
            }
        }
    }

    if let Some(users) = outbound
        .pointer_mut("/settings/vnext/0/users")
        .and_then(Value::as_array_mut)
    {
        for user in users {
            if let Some(id) = user.get_mut("id") {
                *id = json!(redact_token(id.as_str().unwrap_or("")));
            }
        }
    }

    if let Some(settings) = outbound
        .pointer_mut("/streamSettings/realitySettings")
        .and_then(Value::as_object_mut)
    {
        if settings.contains_key("publicKey") {
            settings.insert("publicKey".to_string(), json!("<redacted>"));
        }
        if settings.contains_key("shortId") {
            settings.insert("shortId".to_string(), json!("<redacted>"));
        }
        if let Some(server_name) = settings.get_mut("serverName") {
            *server_name = json!(redact_host(server_name.as_str().unwrap_or("")));
        }
    }

    if let Some(settings) = outbound
        .pointer_mut("/streamSettings/tlsSettings")
        .and_then(Value::as_object_mut)
    {
        if settings.contains_key("publicKey") {
            settings.insert("publicKey".to_string(), json!("<redacted>"));
        }
        if let Some(server_name) = settings.get_mut("serverName") {
            *server_name = json!(redact_host(server_name.as_str().unwrap_or("")));
        }
    }

    if let Some(xhttp) = outbound
        .pointer_mut("/streamSettings/xhttpSettings")
        .and_then(Value::as_object_mut)
    {
        if let Some(host) = xhttp.get_mut("host") {
            *host = json!(redact_host(host.as_str().unwrap_or("")));
        }
    }
}

fn redact_host(value: &str) -> String {
    if value.is_empty() {
        return "<redacted>".to_string();
    }
    if value.len() <= 6 {
        return "<redacted>".to_string();
    }
    format!("{}…{}", &value[..3], &value[value.len() - 3..])
}

fn redact_token(value: &str) -> String {
    if value.len() <= 8 {
        return "<redacted>".to_string();
    }
    format!("{}…{}", &value[..4], &value[value.len() - 4..])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::vless::outbound_from_link;

    const XHTTP_REALITY_LINK: &str = "vless://11111111-1111-1111-1111-111111111111@entry.example.com:443?type=xhttp&security=reality&pbk=test-pbk&sni=entry.example.com&fp=chrome&flow=xtls-rprx-vision&path=/stream/v1&mode=auto&host=entry.example.com";

    fn sample_proxy_outbounds() -> Vec<Value> {
        let (_, outbound) = outbound_from_link(XHTTP_REALITY_LINK, "proxy-xhttp-1").unwrap();
        vec![outbound]
    }

    fn sample_outbounds_with_direct() -> Vec<Value> {
        let mut outbounds = sample_proxy_outbounds();
        outbounds.push(json!({
            "tag": "direct",
            "protocol": "freedom",
        }));
        outbounds
    }

    #[test]
    fn conservative_applies_sockopt_without_changing_server_fields() {
        let mut outbounds = sample_proxy_outbounds();
        let before_address = outbounds[0]["settings"]["vnext"][0]["address"].clone();
        let before_path = outbounds[0]["streamSettings"]["xhttpSettings"]["path"].clone();

        apply_transport_tuning(
            &mut outbounds,
            &TransportTuningConfig {
                profile: TransportTuningProfile::Conservative,
                custom_overlay: None,
            },
        )
        .unwrap();

        assert_eq!(
            outbounds[0]["settings"]["vnext"][0]["address"],
            before_address
        );
        assert_eq!(
            outbounds[0]["streamSettings"]["xhttpSettings"]["path"],
            before_path
        );
        assert_eq!(
            outbounds[0]["streamSettings"]["sockopt"]["domainStrategy"],
            "UseIP"
        );
    }

    #[test]
    fn xhttp_stream_up_sets_mode_not_path() {
        let mut outbounds = sample_proxy_outbounds();
        let before_path = outbounds[0]["streamSettings"]["xhttpSettings"]["path"].clone();

        apply_transport_tuning(
            &mut outbounds,
            &TransportTuningConfig {
                profile: TransportTuningProfile::XhttpStreamUp,
                custom_overlay: None,
            },
        )
        .unwrap();

        assert_eq!(
            outbounds[0]["streamSettings"]["xhttpSettings"]["mode"],
            "stream-up"
        );
        assert_eq!(
            outbounds[0]["streamSettings"]["xhttpSettings"]["path"],
            before_path
        );
    }

    #[test]
    fn xhttp_packet_up_sets_mode() {
        let mut outbounds = sample_proxy_outbounds();
        apply_transport_tuning(
            &mut outbounds,
            &TransportTuningConfig {
                profile: TransportTuningProfile::XhttpPacketUp,
                custom_overlay: None,
            },
        )
        .unwrap();
        assert_eq!(
            outbounds[0]["streamSettings"]["xhttpSettings"]["mode"],
            "packet-up"
        );
    }

    #[test]
    fn fragment_experimental_targets_direct_outbound() {
        let mut outbounds = sample_outbounds_with_direct();
        apply_transport_tuning(
            &mut outbounds,
            &TransportTuningConfig {
                profile: TransportTuningProfile::FragmentExperimental,
                custom_overlay: None,
            },
        )
        .unwrap();
        assert!(outbounds[1]["settings"]["fragment"].is_object());
    }

    #[test]
    fn redact_xray_config_masks_secrets() {
        let mut outbounds = sample_proxy_outbounds();
        apply_transport_tuning(
            &mut outbounds,
            &TransportTuningConfig {
                profile: TransportTuningProfile::XhttpStreamUp,
                custom_overlay: None,
            },
        )
        .unwrap();
        let config = json!({ "outbounds": outbounds });
        let redacted = redact_xray_config(&config);
        assert_eq!(
            redacted["outbounds"][0]["streamSettings"]["realitySettings"]["publicKey"],
            "<redacted>"
        );
        assert!(
            redacted["outbounds"][0]["settings"]["vnext"][0]["users"][0]["id"]
                .as_str()
                .unwrap()
                .contains('…')
        );
        assert!(redacted["outbounds"][0]["settings"]["vnext"][0]["address"]
            .as_str()
            .unwrap()
            .contains('…'));
        assert_eq!(
            redacted["outbounds"][0]["streamSettings"]["realitySettings"]["serverName"],
            json!("ent…com")
        );
    }

    #[test]
    fn custom_overlay_requires_json() {
        let err = apply_transport_tuning(
            &mut sample_proxy_outbounds(),
            &TransportTuningConfig {
                profile: TransportTuningProfile::CustomJsonOverlay,
                custom_overlay: None,
            },
        )
        .unwrap_err();
        assert_eq!(err.code, "tuning.custom_overlay_empty");
    }

    #[test]
    fn custom_overlay_rejects_unknown_top_level_keys() {
        let err = apply_transport_tuning(
            &mut sample_proxy_outbounds(),
            &TransportTuningConfig {
                profile: TransportTuningProfile::CustomJsonOverlay,
                custom_overlay: Some(r#"{"sockopt":{"tcpFastOpen":true},"extra":1}"#.to_string()),
            },
        )
        .unwrap_err();
        assert_eq!(err.code, "tuning.custom_overlay_invalid");
    }

    #[test]
    fn custom_overlay_rejects_disallowed_sockopt_key() {
        let err = apply_transport_tuning(
            &mut sample_proxy_outbounds(),
            &TransportTuningConfig {
                profile: TransportTuningProfile::CustomJsonOverlay,
                custom_overlay: Some(r#"{"sockopt":{"notARealKey":true}}"#.to_string()),
            },
        )
        .unwrap_err();
        assert_eq!(err.code, "tuning.custom_overlay_invalid");
    }

    #[test]
    fn custom_overlay_rejects_invalid_xhttp_mode() {
        let err = apply_transport_tuning(
            &mut sample_proxy_outbounds(),
            &TransportTuningConfig {
                profile: TransportTuningProfile::CustomJsonOverlay,
                custom_overlay: Some(r#"{"xhttp_mode":"invalid-mode"}"#.to_string()),
            },
        )
        .unwrap_err();
        assert_eq!(err.code, "tuning.custom_overlay_invalid");
    }

    #[test]
    fn custom_overlay_merges_sockopt_and_xhttp_mode() {
        let mut outbounds = sample_proxy_outbounds();
        let overlay = json!({
            "sockopt": { "tcpFastOpen": true },
            "xhttp_mode": "packet-up",
        });
        apply_transport_tuning(
            &mut outbounds,
            &TransportTuningConfig {
                profile: TransportTuningProfile::CustomJsonOverlay,
                custom_overlay: Some(overlay.to_string()),
            },
        )
        .unwrap();
        assert_eq!(
            outbounds[0]["streamSettings"]["sockopt"]["tcpFastOpen"],
            true
        );
        assert_eq!(
            outbounds[0]["streamSettings"]["xhttpSettings"]["mode"],
            "packet-up"
        );
    }

    #[test]
    fn validate_finalmask_requires_minimum_xray_version() {
        let tuning = TransportTuningConfig {
            profile: TransportTuningProfile::FinalmaskExperimental,
            custom_overlay: None,
        };
        assert!(validate_transport_tuning(
            &tuning,
            Some("Xray 25.10.15 (Xray, Penetrates Everything.)"),
        )
        .is_ok());
        assert!(validate_transport_tuning(&tuning, Some("Xray 25.9.0")).is_err());
        assert!(validate_transport_tuning(&tuning, None).is_err());
    }

    #[test]
    fn supports_finalmask_preset_for_pinned_xray_26_3_27() {
        assert!(supports_finalmask_preset(Some(
            "Xray 26.3.27 (Xray, Penetrates Everything.)"
        )));
        assert!(supports_finalmask_preset(Some("26.3.27")));
        assert!(!supports_finalmask_preset(Some("Xray 25.9.0")));
        assert!(!supports_finalmask_preset(None));
        let tuning = TransportTuningConfig {
            profile: TransportTuningProfile::FinalmaskExperimental,
            custom_overlay: None,
        };
        assert!(validate_transport_tuning(&tuning, Some("Xray 26.3.27")).is_ok());
    }

    #[test]
    fn conservative_profile_skips_version_gate() {
        let tuning = TransportTuningConfig {
            profile: TransportTuningProfile::Conservative,
            custom_overlay: None,
        };
        assert!(validate_transport_tuning(&tuning, None).is_ok());
    }

    #[test]
    fn validate_transport_tuning_capabilities_rejects_unavailable_xhttp_preset() {
        use crate::profile::features::SubscriptionCapabilities;

        let caps = SubscriptionCapabilities {
            available_tuning_profiles: vec!["off".to_string(), "conservative".to_string()],
            ..Default::default()
        };

        let tuning = TransportTuningConfig {
            profile: TransportTuningProfile::XhttpStreamUp,
            custom_overlay: None,
        };

        assert!(validate_transport_tuning_capabilities(&tuning, Some(&caps)).is_err());
        assert!(validate_transport_tuning_capabilities(
            &TransportTuningConfig::default(),
            Some(&caps)
        )
        .is_ok());
    }
}
