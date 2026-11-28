//! Overlay application: C2 immutables and the build_xray_config integration.

use proxy_core::xray::config::CONNECT_FRAG_TAG;
use proxy_core::xray::connect::{
    apply_overlay, effective_overlay, profile_identity, ConnectOverlay, OverlayTarget,
    UtlsFingerprint,
};
use proxy_core::xray::tuning::TransportTuningProfile;
use proxy_core::{build_xray_config, TransportTuningConfig, XrayBuildInput, XrayInboundProfile};
use serde_json::{json, Value};

use super::{outbound, reality_tcp_link, reality_xhttp_link, tls_ws_link, ws_plain_link};

/// C2 immutable fields (JSON pointers). The fingerprint is deliberately absent.
const IMMUTABLE_POINTERS: &[&str] = &[
    "/protocol",
    "/settings/vnext",
    "/streamSettings/network",
    "/streamSettings/security",
    "/streamSettings/realitySettings/serverName",
    "/streamSettings/realitySettings/publicKey",
    "/streamSettings/realitySettings/shortId",
    "/streamSettings/realitySettings/spiderX",
    "/streamSettings/realitySettings/mldsa65Verify",
    "/streamSettings/tlsSettings/serverName",
    "/streamSettings/tlsSettings/alpn",
    "/streamSettings/tlsSettings/allowInsecure",
    "/streamSettings/xhttpSettings/path",
    "/streamSettings/xhttpSettings/host",
    "/streamSettings/xhttpSettings/mode",
    "/streamSettings/wsSettings",
];

fn all_overlays() -> Vec<ConnectOverlay> {
    let fps = [
        None,
        Some(UtlsFingerprint::Chrome),
        Some(UtlsFingerprint::Firefox),
        Some(UtlsFingerprint::Safari),
        Some(UtlsFingerprint::Edge),
        Some(UtlsFingerprint::Ios),
    ];
    let mut out = Vec::new();
    for fingerprint in fps {
        for bits in 0..8u8 {
            out.push(ConnectOverlay {
                fingerprint,
                hello_fragment: bits & 1 != 0,
                xhttp_xmux: bits & 2 != 0,
                tcp_keepalive: bits & 4 != 0,
            });
        }
    }
    out
}

fn immutable_bytes(outbound: &Value) -> String {
    IMMUTABLE_POINTERS
        .iter()
        .map(|p| {
            format!(
                "{p}={}",
                outbound.pointer(p).map_or("-".into(), Value::to_string)
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Every key/value present before must be present and equal after, except the
/// uTLS `fingerprint` leaf (the single authorized replacement).
fn assert_only_adds(before: &Value, after: &Value, path: &str) {
    match (before, after) {
        (Value::Object(b), Value::Object(a)) => {
            for (key, bv) in b {
                let here = format!("{path}/{key}");
                let av = a.get(key).unwrap_or_else(|| panic!("removed {here}"));
                if key == "fingerprint" {
                    continue;
                }
                assert_only_adds(bv, av, &here);
            }
        }
        _ => assert_eq!(before, after, "mutated {path}"),
    }
}

fn with_sockopt_and_extra(mut ob: Value) -> Value {
    ob["streamSettings"]["sockopt"] = json!({ "tcpKeepAliveIdle": 99, "mark": 7 });
    if ob["streamSettings"]["network"] == "xhttp" {
        ob["streamSettings"]["xhttpSettings"]["extra"] =
            json!({ "xPaddingBytes": "100-1000", "noGRPCHeader": true });
    }
    ob
}

#[test]
fn immutables_are_byte_identical_for_every_knob_combo() {
    let links = [
        reality_xhttp_link(),
        tls_ws_link(),
        reality_tcp_link(),
        ws_plain_link(),
    ];
    for link in links {
        for base in [outbound(&link), with_sockopt_and_extra(outbound(&link))] {
            let before = immutable_bytes(&base);
            for overlay in all_overlays() {
                let mut after = base.clone();
                let frag = apply_overlay(&mut after, &overlay, "frag-t");
                assert_eq!(before, immutable_bytes(&after), "{overlay:?}");
                assert_only_adds(&base, &after, "");
                assert_eq!(
                    frag.is_some(),
                    after["streamSettings"]["sockopt"]["dialerProxy"] == "frag-t"
                );
            }
        }
    }
}

#[test]
fn existing_sockopt_and_extra_keys_win_over_the_overlay() {
    let base = with_sockopt_and_extra(outbound(&reality_xhttp_link()));
    let mut ob = base.clone();
    let overlay = ConnectOverlay {
        xhttp_xmux: true,
        tcp_keepalive: true,
        ..Default::default()
    };
    assert!(apply_overlay(&mut ob, &overlay, "frag-t").is_none());
    let sockopt = &ob["streamSettings"]["sockopt"];
    assert_eq!(sockopt["tcpKeepAliveIdle"], 99, "existing key kept");
    assert_eq!(sockopt["tcpKeepAliveInterval"], 10, "absent key added");
    assert_eq!(sockopt["mark"], 7);
    let extra = &ob["streamSettings"]["xhttpSettings"]["extra"];
    assert_eq!(extra["xPaddingBytes"], "100-1000");
    assert_eq!(extra["xmux"]["maxConcurrency"], "4-8");

    // Profile that already has xmux or dialerProxy is left alone.
    let mut ob = base.clone();
    ob["streamSettings"]["xhttpSettings"]["extra"]["xmux"] = json!({ "maxConcurrency": "1" });
    ob["streamSettings"]["sockopt"]["dialerProxy"] = json!("mine");
    let before = ob.clone();
    let all = ConnectOverlay {
        hello_fragment: true,
        xhttp_xmux: true,
        ..Default::default()
    };
    assert!(apply_overlay(&mut ob, &all, "frag-t").is_none());
    assert_eq!(ob, before);
}

#[test]
fn fingerprint_lands_in_the_matching_security_block() {
    let overlay = ConnectOverlay {
        fingerprint: Some(UtlsFingerprint::Firefox),
        ..Default::default()
    };
    let mut reality = outbound(&reality_tcp_link());
    apply_overlay(&mut reality, &overlay, "f");
    assert_eq!(
        reality["streamSettings"]["realitySettings"]["fingerprint"],
        "firefox"
    );
    assert!(reality["streamSettings"].get("tlsSettings").is_none());
    let mut tls = outbound(&tls_ws_link());
    apply_overlay(&mut tls, &overlay, "f");
    assert_eq!(
        tls["streamSettings"]["tlsSettings"]["fingerprint"],
        "firefox"
    );
    let mut plain = outbound(&ws_plain_link());
    let before = plain.clone();
    apply_overlay(&mut plain, &overlay, "f");
    assert_eq!(plain, before, "never for security=none");
}

#[test]
fn fragment_outbound_shape() {
    let mut ob = outbound(&tls_ws_link());
    let overlay = ConnectOverlay {
        hello_fragment: true,
        ..Default::default()
    };
    let frag = apply_overlay(&mut ob, &overlay, "frag-3").expect("fragment outbound");
    assert_eq!(
        frag,
        json!({
            "tag": "frag-3",
            "protocol": "freedom",
            "settings": { "fragment": {
                "packets": "tlshello", "length": "100-200", "interval": "10-20"
            }},
        })
    );
    assert_eq!(ob["streamSettings"]["sockopt"]["dialerProxy"], "frag-3");
}

/// Builds the 2-link feed; the overlay (if any) targets the reality+xhttp link.
fn build(overlay: Option<&ConnectOverlay>, tuning: TransportTuningConfig) -> Value {
    let identity = profile_identity(&outbound(&reality_xhttp_link())).expect("identity");
    let input = XrayBuildInput {
        port: 12_334,
        links: vec![reality_xhttp_link(), tls_ws_link()],
        whitelist: &[],
        bypass: &[],
        inbound_profile: XrayInboundProfile::DesktopMixed,
        transport_tuning: tuning,
        selected_profile_tag: None,
        bind_interface: None,
        connect_overlay: overlay.map(|overlay| OverlayTarget {
            identity: &identity,
            overlay,
        }),
    };
    build_xray_config(&input).expect("build").config
}

#[test]
fn build_applies_overlay_only_to_target_identity_and_adds_one_frag() {
    let overlay = ConnectOverlay {
        fingerprint: Some(UtlsFingerprint::Safari),
        hello_fragment: true,
        tcp_keepalive: true,
        ..Default::default()
    };
    let with = build(Some(&overlay), TransportTuningConfig::default());
    let without = build(None, TransportTuningConfig::default());
    let proxies = |config: &Value| -> Vec<Value> {
        config["outbounds"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|o| o["tag"].as_str().unwrap().starts_with("proxy-"))
            .cloned()
            .collect()
    };
    let (with_p, without_p) = (proxies(&with), proxies(&without));
    assert_eq!(with_p.len(), 2);
    let target = with_p
        .iter()
        .position(|o| o["streamSettings"]["network"] == "xhttp")
        .expect("target");
    let other = 1 - target;
    // Target changed; the other outbound is byte-identical.
    assert_ne!(with_p[target], without_p[target]);
    assert_eq!(with_p[other], without_p[other]);
    let sockopt = &with_p[target]["streamSettings"]["sockopt"];
    assert_eq!(sockopt["dialerProxy"], CONNECT_FRAG_TAG);
    assert_eq!(sockopt["tcpKeepAliveIdle"], 20);
    assert_eq!(
        with["outbounds"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|o| o["tag"] == CONNECT_FRAG_TAG)
            .count(),
        1
    );
    // Observatory/balancer selectors only see proxy-* tags.
    assert!(!CONNECT_FRAG_TAG.starts_with("proxy-"));
}

#[test]
fn overlay_for_unknown_identity_changes_nothing() {
    let other = proxy_core::xray::connect::ProfileIdentity::from_parts(
        "nowhere", 1, "u", "reality", "s", "tcp", "",
    );
    let overlay = ConnectOverlay {
        hello_fragment: true,
        ..Default::default()
    };
    let input = XrayBuildInput {
        port: 12_334,
        links: vec![reality_xhttp_link(), tls_ws_link()],
        whitelist: &[],
        bypass: &[],
        inbound_profile: XrayInboundProfile::DesktopMixed,
        transport_tuning: TransportTuningConfig::default(),
        selected_profile_tag: None,
        bind_interface: None,
        connect_overlay: Some(OverlayTarget {
            identity: &other,
            overlay: &overlay,
        }),
    };
    let config = build_xray_config(&input).expect("build").config;
    assert_eq!(config, build(None, TransportTuningConfig::default()));
}

#[test]
fn build_ignores_overlay_when_tuning_is_not_off() {
    let overlay = ConnectOverlay {
        fingerprint: Some(UtlsFingerprint::Safari),
        hello_fragment: true,
        xhttp_xmux: true,
        tcp_keepalive: true,
    };
    for profile in [
        TransportTuningProfile::Conservative,
        TransportTuningProfile::XhttpStreamUp,
    ] {
        let tuning = TransportTuningConfig {
            profile,
            custom_overlay: None,
        };
        let with = build(Some(&overlay), tuning.clone());
        let without = build(None, tuning);
        assert_eq!(with, without);
        assert!(!with.to_string().contains(CONNECT_FRAG_TAG));
    }
    // Sanity: with tuning Off the overlay does change the config.
    assert_ne!(
        build(Some(&overlay), TransportTuningConfig::default()),
        build(None, TransportTuningConfig::default())
    );
}

#[test]
fn verbatim_or_absent_overlay_leaves_build_unchanged() {
    let base = build(None, TransportTuningConfig::default());
    let verbatim = ConnectOverlay::default();
    assert_eq!(
        build(Some(&verbatim), TransportTuningConfig::default()),
        base
    );
}

/// The four link fixtures plus degraded variants (missing / malformed blocks).
fn effective_fixtures() -> Vec<Value> {
    let mut fixtures = Vec::new();
    for link in [
        reality_xhttp_link(),
        tls_ws_link(),
        reality_tcp_link(),
        ws_plain_link(),
    ] {
        let base = outbound(&link);
        let mut no_stream = base.clone();
        no_stream.as_object_mut().unwrap().remove("streamSettings");
        let mut no_tls_block = base.clone();
        for key in ["realitySettings", "tlsSettings"] {
            if let Some(stream) = no_tls_block["streamSettings"].as_object_mut() {
                stream.remove(key);
            }
        }
        let mut bad_sockopt = base.clone();
        bad_sockopt["streamSettings"]["sockopt"] = json!("not-an-object");
        let mut bad_stream = base.clone();
        bad_stream["streamSettings"] = json!("not-an-object");
        fixtures.extend([base, no_stream, no_tls_block, bad_sockopt, bad_stream]);
    }
    fixtures
}

#[test]
fn effective_overlay_non_empty_implies_apply_changes_json() {
    for fixture in effective_fixtures() {
        for overlay in all_overlays() {
            let effective = effective_overlay(&fixture, &overlay);
            let mut applied = fixture.clone();
            let frag = apply_overlay(&mut applied, &overlay, "frag-0");
            if effective.is_verbatim() {
                assert_eq!(applied, fixture, "verbatim effective must not change");
                assert!(frag.is_none());
            } else {
                assert_ne!(
                    applied, fixture,
                    "effective {effective:?} but apply was a no-op for {fixture}"
                );
            }
            assert_eq!(frag.is_some(), effective.hello_fragment);
        }
    }
}

#[test]
fn effective_overlay_skips_knobs_without_their_target_block() {
    let keepalive = ConnectOverlay {
        tcp_keepalive: true,
        ..Default::default()
    };
    let fingerprint = ConnectOverlay {
        fingerprint: Some(UtlsFingerprint::Safari),
        ..Default::default()
    };
    let mut no_stream = outbound(&tls_ws_link());
    no_stream.as_object_mut().unwrap().remove("streamSettings");
    assert!(effective_overlay(&no_stream, &keepalive).is_verbatim());
    let mut no_tls = outbound(&tls_ws_link());
    no_tls["streamSettings"]
        .as_object_mut()
        .unwrap()
        .remove("tlsSettings");
    assert!(effective_overlay(&no_tls, &fingerprint).is_verbatim());
}
