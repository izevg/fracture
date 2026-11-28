//! Planner golden orders (canon.connect-carousel C4) and profile identity.

use proxy_core::xray::connect::probe::PROBE_MAX_CANDIDATES;
use proxy_core::xray::connect::{
    plan_candidates, plan_candidates_scoped, profile_identity, Candidate, CandidateOrigin,
    ConnectOverlay, PlanScope, UtlsFingerprint,
};
use serde_json::{json, Value};

use super::{outbound, reality_xhttp_link, tls_ws_link, ws_plain_link};

fn label(c: &Candidate) -> String {
    let o = &c.overlay;
    let mut parts = Vec::new();
    if let Some(fp) = o.fingerprint {
        parts.push(format!("fp:{}", fp.as_xray_str()));
    }
    if o.hello_fragment {
        parts.push("frag".to_string());
    }
    if o.xhttp_xmux {
        parts.push("xmux".to_string());
    }
    if o.tcp_keepalive {
        parts.push("ka".to_string());
    }
    if parts.is_empty() {
        "verbatim".to_string()
    } else {
        parts.join("+")
    }
}

fn labels(cands: &[Candidate]) -> Vec<String> {
    cands.iter().map(label).collect()
}

fn assert_invariants(cands: &[Candidate]) {
    assert!(cands.len() <= PROBE_MAX_CANDIDATES);
    for (i, c) in cands.iter().enumerate() {
        assert_eq!(usize::from(c.index), i);
        assert_eq!(cands.iter().filter(|x| x.overlay == c.overlay).count(), 1);
    }
    let all = serde_json::to_string(cands).unwrap();
    assert!(!all.contains("random"));
}

#[test]
fn golden_xhttp_reality_chrome_no_last_good() {
    let cands = plan_candidates(&outbound(&reality_xhttp_link()), None);
    assert_invariants(&cands);
    assert_eq!(
        labels(&cands),
        [
            "verbatim",
            "frag",
            "xmux+ka",
            "fp:firefox",
            "fp:firefox+frag",
            "fp:safari"
        ]
    );
    assert_eq!(cands[0].origin, CandidateOrigin::Profile);
    assert!(cands[1..]
        .iter()
        .all(|c| c.origin == CandidateOrigin::Supplement));
}

#[test]
fn golden_last_good_goes_first_and_caps_at_six() {
    let lg = ConnectOverlay {
        hello_fragment: true,
        ..Default::default()
    };
    let cands = plan_candidates(&outbound(&reality_xhttp_link()), Some(&lg));
    assert_invariants(&cands);
    assert_eq!(
        labels(&cands),
        [
            "frag",
            "verbatim",
            "xmux+ka",
            "fp:firefox",
            "fp:firefox+frag",
            "fp:safari"
        ]
    );
    assert_eq!(cands[0].origin, CandidateOrigin::LastGood);
}

#[test]
fn golden_verbatim_last_good_is_not_duplicated() {
    let lg = ConnectOverlay::default();
    let cands = plan_candidates(&outbound(&reality_xhttp_link()), Some(&lg));
    assert_invariants(&cands);
    assert_eq!(labels(&cands)[0], "verbatim");
    assert_eq!(cands[0].origin, CandidateOrigin::LastGood);
    assert_eq!(cands.len(), 6);
}

#[test]
fn golden_profile_with_xmux_and_dialer_proxy_skips_those_knobs() {
    let mut ob = outbound(&reality_xhttp_link());
    ob["streamSettings"]["xhttpSettings"]["extra"] = json!({ "xmux": { "maxConcurrency": "1" } });
    ob["streamSettings"]["sockopt"] = json!({
        "dialerProxy": "mine", "tcpKeepAliveIdle": 5, "tcpKeepAliveInterval": 5
    });
    let cands = plan_candidates(&ob, None);
    assert_invariants(&cands);
    // No frag/xmux/ka candidates remain; only fingerprint alternates.
    assert_eq!(
        labels(&cands),
        ["verbatim", "fp:firefox", "fp:safari", "fp:edge", "fp:ios"]
    );
}

#[test]
fn golden_security_none_has_no_fp_or_frag_knobs() {
    let cands = plan_candidates(&outbound(&ws_plain_link()), None);
    assert_invariants(&cands);
    assert_eq!(labels(&cands), ["verbatim", "ka"]);
}

#[test]
fn golden_tls_ws_has_no_xmux_and_fp_alternates_exclude_own() {
    let cands = plan_candidates(&outbound(&tls_ws_link()), None);
    assert_invariants(&cands);
    assert_eq!(
        labels(&cands),
        [
            "verbatim",
            "frag",
            "ka",
            "fp:firefox",
            "fp:firefox+frag",
            "fp:safari"
        ]
    );
}

#[test]
fn profile_firefox_fp_is_never_an_alternate() {
    let mut ob = outbound(&reality_xhttp_link());
    ob["streamSettings"]["realitySettings"]["fingerprint"] = json!("Firefox");
    let cands = plan_candidates(&ob, None);
    assert_invariants(&cands);
    assert_eq!(
        labels(&cands),
        [
            "verbatim",
            "frag",
            "xmux+ka",
            "fp:chrome",
            "fp:chrome+frag",
            "fp:safari"
        ]
    );
    assert!(cands
        .iter()
        .all(|c| c.overlay.fingerprint != Some(UtlsFingerprint::Firefox)));
}

#[test]
fn planner_is_deterministic() {
    let ob = outbound(&reality_xhttp_link());
    assert_eq!(plan_candidates(&ob, None), plan_candidates(&ob, None));
}

#[test]
fn identity_matches_contract_constructor_and_ignores_overlay() {
    let ob = outbound(&reality_xhttp_link());
    let id = profile_identity(&ob).expect("identity");
    let expected = proxy_core::xray::connect::ProfileIdentity::from_parts(
        "xh.example.com",
        443,
        "11111111-1111-1111-1111-111111111111",
        "reality",
        "xh.example.com",
        "xhttp",
        "/stream/v1",
    );
    assert_eq!(id, expected);
    let mut tweaked = ob.clone();
    proxy_core::xray::connect::apply_overlay(
        &mut tweaked,
        &ConnectOverlay {
            fingerprint: Some(UtlsFingerprint::Ios),
            hello_fragment: true,
            xhttp_xmux: true,
            tcp_keepalive: true,
        },
        "frag-0",
    );
    assert_eq!(profile_identity(&tweaked), Some(id));
    assert_eq!(profile_identity(&Value::Null), None);
    assert_eq!(profile_identity(&json!({ "settings": {} })), None);
}

#[test]
fn golden_fingerprint_only_scope_has_no_transport_knobs() {
    let ob = outbound(&reality_xhttp_link());
    let cands = plan_candidates_scoped(&ob, None, PlanScope::FingerprintOnly);
    assert_invariants(&cands);
    assert_eq!(
        labels(&cands),
        ["verbatim", "fp:firefox", "fp:safari", "fp:edge", "fp:ios"]
    );
}

#[test]
fn fingerprint_only_scope_drops_transport_knobs_of_a_stored_last_good() {
    let ob = outbound(&reality_xhttp_link());
    let lg = ConnectOverlay {
        fingerprint: Some(UtlsFingerprint::Firefox),
        hello_fragment: true,
        xhttp_xmux: true,
        ..Default::default()
    };
    let cands = plan_candidates_scoped(&ob, Some(&lg), PlanScope::FingerprintOnly);
    assert_invariants(&cands);
    assert_eq!(cands[0].origin, CandidateOrigin::LastGood);
    assert_eq!(labels(&cands)[0], "fp:firefox");
}

/// Xray 26 A/B: a chrome profile fails, firefox passes. The plan must put the
/// verbatim profile first (it may win elsewhere) and firefox right after, in
/// both scopes, so a chrome-fail run recovers on the second candidate.
#[test]
fn chrome_fail_firefox_pass_plan_reaches_firefox_second_in_both_scopes() {
    let ob = outbound(&reality_xhttp_link());
    let fp_only = plan_candidates_scoped(&ob, None, PlanScope::FingerprintOnly);
    assert_eq!(labels(&fp_only)[..2], ["verbatim", "fp:firefox"]);
    let full = plan_candidates(&ob, None);
    assert!(labels(&full).contains(&"fp:firefox".to_string()));
}
