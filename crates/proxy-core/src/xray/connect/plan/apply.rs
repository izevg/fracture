//! Overlay application: supplement the profile outbound, never contradict it.
//! canon.connect-carousel C2 (immutables) and C3 (knobs).

use serde_json::{json, Map, Value};

use crate::xray::connect::overlay::ConnectOverlay;

/// Keepalive idle seconds written by `K_KEEPALIVE`.
const TCP_KEEPALIVE_IDLE_SECS: u32 = 20;
/// Keepalive probe interval seconds written by `K_KEEPALIVE`.
const TCP_KEEPALIVE_INTERVAL_SECS: u32 = 10;

const KEY_KEEPALIVE_IDLE: &str = "tcpKeepAliveIdle";
const KEY_KEEPALIVE_INTERVAL: &str = "tcpKeepAliveInterval";
const KEY_DIALER_PROXY: &str = "dialerProxy";

/// Security of the outbound's stream settings (`""` when absent).
pub(super) fn security(outbound: &Value) -> &str {
    outbound
        .pointer("/streamSettings/security")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// Network of the outbound's stream settings (`""` when absent).
pub(super) fn network(outbound: &Value) -> &str {
    outbound
        .pointer("/streamSettings/network")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// Key of the settings object that carries the uTLS fingerprint, if the
/// outbound has a TLS-like security layer.
fn fingerprint_settings_key(outbound: &Value) -> Option<&'static str> {
    match security(outbound) {
        "reality" => Some("realitySettings"),
        "tls" => Some("tlsSettings"),
        _ => None,
    }
}

/// The profile's own uTLS fingerprint, if any.
pub(super) fn profile_fingerprint(outbound: &Value) -> Option<&str> {
    let key = fingerprint_settings_key(outbound)?;
    outbound
        .pointer(&format!("/streamSettings/{key}/fingerprint"))
        .and_then(Value::as_str)
}

/// Whether `apply_overlay` can write into `streamSettings.sockopt`: the stream
/// settings are an object and `sockopt` is absent or an object.
fn sockopt_writable(outbound: &Value) -> bool {
    match outbound.get("streamSettings") {
        Some(Value::Object(stream)) => {
            matches!(stream.get("sockopt"), None | Some(Value::Object(_)))
        }
        _ => false,
    }
}

/// Whether the TLS-like settings object that carries the fingerprint exists.
fn fingerprint_settings_present(outbound: &Value) -> bool {
    fingerprint_settings_key(outbound).is_some_and(|key| {
        outbound
            .pointer(&format!("/streamSettings/{key}"))
            .is_some_and(Value::is_object)
    })
}

fn sockopt_has(outbound: &Value, key: &str) -> bool {
    outbound
        .pointer("/streamSettings/sockopt")
        .and_then(Value::as_object)
        .is_some_and(|sockopt| sockopt.contains_key(key))
}

fn xhttp_extra_is_free_for_xmux(outbound: &Value) -> bool {
    if network(outbound) != "xhttp" {
        return false;
    }
    match outbound.pointer("/streamSettings/xhttpSettings") {
        Some(Value::Object(settings)) => match settings.get("extra") {
            None => true,
            Some(Value::Object(extra)) => !extra.contains_key("xmux"),
            Some(_) => false,
        },
        _ => false,
    }
}

/// The part of `overlay` that would change this outbound.
///
/// Single source of truth for knob applicability: the planner uses it to skip
/// and dedupe candidates, [`apply_overlay`] uses it to decide what to write.
#[must_use]
pub fn effective_overlay(outbound: &Value, overlay: &ConnectOverlay) -> ConnectOverlay {
    // Every knob is gated on the exact JSON object `apply_overlay` writes into,
    // so `effective_overlay` non-verbatim implies the JSON changes.
    let tls_like = fingerprint_settings_present(outbound);
    let sockopt_ok = sockopt_writable(outbound);
    let fingerprint = overlay.fingerprint.filter(|fp| {
        tls_like
            && !profile_fingerprint(outbound)
                .is_some_and(|own| own.eq_ignore_ascii_case(fp.as_xray_str()))
    });
    ConnectOverlay {
        fingerprint,
        // No ClientHello to fragment without a TLS-like layer.
        hello_fragment: overlay.hello_fragment
            && tls_like
            && sockopt_ok
            && !sockopt_has(outbound, KEY_DIALER_PROXY),
        xhttp_xmux: overlay.xhttp_xmux && xhttp_extra_is_free_for_xmux(outbound),
        tcp_keepalive: overlay.tcp_keepalive
            && sockopt_ok
            && !(sockopt_has(outbound, KEY_KEEPALIVE_IDLE)
                && sockopt_has(outbound, KEY_KEEPALIVE_INTERVAL)),
    }
}

/// Hidden freedom outbound that fragments the TLS ClientHello (`K_FRAG`).
fn fragment_outbound(tag: &str) -> Value {
    json!({
        "tag": tag,
        "protocol": "freedom",
        "settings": {
            "fragment": {
                "packets": "tlshello",
                "length": "100-200",
                "interval": "10-20",
            },
        },
    })
}

fn insert_absent(map: &mut Map<String, Value>, key: &str, value: Value) {
    map.entry(key.to_string()).or_insert(value);
}

/// Applies `overlay` to a proxy outbound.
///
/// Only absent keys are inserted (canon.connect-carousel C2); the single
/// exception is the uTLS fingerprint, which is replaced. Knobs that do not
/// apply to this outbound are ignored. Returns the hidden fragment outbound
/// (tagged `frag_tag`) when `hello_fragment` took effect; the caller must add it
/// to the config's outbounds.
pub fn apply_overlay(
    outbound: &mut Value,
    overlay: &ConnectOverlay,
    frag_tag: &str,
) -> Option<Value> {
    let effective = effective_overlay(outbound, overlay);
    if effective.is_verbatim() {
        return None;
    }
    let settings_key = fingerprint_settings_key(outbound);
    let stream = outbound
        .get_mut("streamSettings")
        .and_then(Value::as_object_mut)?;

    if let (Some(fp), Some(key)) = (effective.fingerprint, settings_key) {
        if let Some(settings) = stream.get_mut(key).and_then(Value::as_object_mut) {
            settings.insert("fingerprint".to_string(), json!(fp.as_xray_str()));
        }
    }

    if effective.xhttp_xmux {
        if let Some(settings) = stream
            .get_mut("xhttpSettings")
            .and_then(Value::as_object_mut)
        {
            let extra = settings.entry("extra").or_insert_with(|| json!({}));
            if let Some(extra) = extra.as_object_mut() {
                insert_absent(
                    extra,
                    "xmux",
                    json!({
                        "maxConcurrency": "4-8",
                        "cMaxReuseTimes": "32-64",
                        "hMaxRequestTimes": "600-900",
                        "hKeepAlivePeriod": 20,
                    }),
                );
            }
        }
    }

    if effective.tcp_keepalive || effective.hello_fragment {
        let sockopt = stream.entry("sockopt").or_insert_with(|| json!({}));
        if let Some(sockopt) = sockopt.as_object_mut() {
            if effective.tcp_keepalive {
                insert_absent(sockopt, KEY_KEEPALIVE_IDLE, json!(TCP_KEEPALIVE_IDLE_SECS));
                insert_absent(
                    sockopt,
                    KEY_KEEPALIVE_INTERVAL,
                    json!(TCP_KEEPALIVE_INTERVAL_SECS),
                );
            }
            if effective.hello_fragment {
                insert_absent(sockopt, KEY_DIALER_PROXY, json!(frag_tag));
            }
        }
    }

    effective
        .hello_fragment
        .then(|| fragment_outbound(frag_tag))
}
