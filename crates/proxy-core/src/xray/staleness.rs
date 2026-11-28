//! Pure verdict on whether an on-disk Xray config carries shapes that an older
//! builder produced and the current one never emits (canon.proxy-dead-rc2).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::protocol::vless::is_random_fingerprint;
use crate::xray::config::is_proxy_tag;

/// One known-bad shape found in a stored Xray config.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StaleConfigReason {
    /// A uTLS `random*` fingerprint on an outbound: one bad roll per process.
    RandomizedFingerprint,
    /// A balancer exists although there is exactly one `proxy-*` outbound.
    SingleOutboundBalancer,
    /// A leastLoad strategy with `baselines` (old 500 ms baseline disqualified the link).
    TightLeastLoadBaseline,
}

impl StaleConfigReason {
    /// Stable log label (never contains hosts, ids or keys).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RandomizedFingerprint => "randomized_fingerprint",
            Self::SingleOutboundBalancer => "single_outbound_balancer",
            Self::TightLeastLoadBaseline => "tight_least_load_baseline",
        }
    }
}

/// Reasons `config` must not be run as-is. Empty = acceptable.
pub fn stale_config_reasons(config: &Value) -> Vec<StaleConfigReason> {
    let outbounds = config
        .get("outbounds")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let balancers = config
        .pointer("/routing/balancers")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();

    let mut reasons = Vec::new();
    if outbounds.iter().any(has_random_fingerprint) {
        reasons.push(StaleConfigReason::RandomizedFingerprint);
    }
    let proxy_outbounds = outbounds.iter().filter(|o| is_proxy_tag(o)).count();
    if !balancers.is_empty() && proxy_outbounds == 1 {
        reasons.push(StaleConfigReason::SingleOutboundBalancer);
    }
    if balancers.iter().any(has_least_load_baselines) {
        reasons.push(StaleConfigReason::TightLeastLoadBaseline);
    }
    reasons
}

fn has_random_fingerprint(outbound: &Value) -> bool {
    ["realitySettings", "tlsSettings"].iter().any(|security| {
        outbound
            .pointer(&format!("/streamSettings/{security}/fingerprint"))
            .and_then(Value::as_str)
            .is_some_and(is_random_fingerprint)
    })
}

fn has_least_load_baselines(balancer: &Value) -> bool {
    balancer.pointer("/strategy/type").and_then(Value::as_str) == Some("leastLoad")
        && balancer.pointer("/strategy/settings/baselines").is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xray::config::{build_xray_config, XrayBuildInput, XrayInboundProfile};

    const POISON: &str =
        include_str!("../../tests/xray/golden/stale/stale_xray_config_poison.json");

    fn built(links: &[&str]) -> Value {
        let input = XrayBuildInput {
            port: 12_334,
            links: links.iter().map(|l| (*l).to_owned()).collect(),
            whitelist: &[],
            bypass: &[],
            inbound_profile: XrayInboundProfile::DesktopMixed,
            transport_tuning: crate::xray::tuning::TransportTuningConfig::default(),
            selected_profile_tag: None,
            bind_interface: None,
            connect_overlay: None,
        };
        build_xray_config(&input).expect("build").config
    }

    const REALITY: &str = "vless://00000000-0000-0000-0000-000000000000@example.invalid:443?type=xhttp&security=reality&pbk=fake-pbk&sid=0000&fp=randomized&sni=example.invalid&path=/";
    const WS: &str = "vless://33333333-3333-3333-3333-333333333333@ws.example.invalid:443?type=ws&security=tls&path=/&host=ws.example.invalid";

    #[test]
    fn operator_poison_fixture_hits_all_three_rules() {
        let config: Value = serde_json::from_str(POISON).unwrap();
        assert_eq!(
            stale_config_reasons(&config),
            vec![
                StaleConfigReason::RandomizedFingerprint,
                StaleConfigReason::SingleOutboundBalancer,
                StaleConfigReason::TightLeastLoadBaseline,
            ]
        );
    }

    #[test]
    fn head_builder_single_link_is_clean() {
        assert_eq!(stale_config_reasons(&built(&[REALITY])), vec![]);
    }

    #[test]
    fn head_builder_multi_outbound_is_clean() {
        let config = built(&[REALITY, WS]);
        assert!(config.pointer("/routing/balancers/0").is_some());
        assert_eq!(stale_config_reasons(&config), vec![]);
    }

    #[test]
    fn fingerprint_match_is_case_insensitive_and_covers_tls() {
        for fp in ["RANDOM", "Randomized", "randomizednoalpn"] {
            let config = serde_json::json!({"outbounds": [{
                "tag": "proxy-ws-1",
                "streamSettings": {"tlsSettings": {"fingerprint": fp}}
            }]});
            assert_eq!(
                stale_config_reasons(&config),
                vec![StaleConfigReason::RandomizedFingerprint]
            );
        }
        let ok = serde_json::json!({"outbounds": [{
            "tag": "proxy-ws-1",
            "streamSettings": {"tlsSettings": {"fingerprint": "firefox"}}
        }]});
        assert!(stale_config_reasons(&ok).is_empty());
    }

    #[test]
    fn reason_wire_form_is_snake_case() {
        assert_eq!(
            serde_json::to_string(&StaleConfigReason::SingleOutboundBalancer).unwrap(),
            "\"single_outbound_balancer\""
        );
    }

    #[test]
    fn empty_or_foreign_json_is_not_stale() {
        assert!(stale_config_reasons(&serde_json::json!({})).is_empty());
        assert!(stale_config_reasons(&Value::Null).is_empty());
    }
}
