//! Routing rules for whitelist/bypass entries and the default-proxy catch-all.

use super::*;

/// Local tag for the proxy pool and the server-provided Auto choice.
pub(super) const PROXY_BALANCER_TAG: &str = "proxy-auto";

pub(super) fn append_server_auto_profile(profiles: &mut Vec<ProfileDescriptor>, fallback: &str) {
    if let Some(mut auto) = profiles.iter().find(|p| p.tag == fallback).cloned() {
        auto.tag = PROXY_BALANCER_TAG.to_string();
        auto.display_name = "Auto · 3x-ui".to_string();
        auto.host = None;
        auto.sni = None;
        auto.path = None;
        profiles.push(auto);
    }
}

/// Where proxied traffic goes: the balancer (several outbounds) or the only outbound.
#[derive(Clone, Copy, Debug)]
pub(super) enum ProxyRoute<'a> {
    Balancer(&'a str),
    Outbound(&'a str),
}

impl ProxyRoute<'_> {
    fn apply(self, rule: &mut Value) {
        match self {
            Self::Balancer(tag) => rule["balancerTag"] = json!(tag),
            Self::Outbound(tag) => rule["outboundTag"] = json!(tag),
        }
    }
}

pub(super) fn build_routing_rules(
    whitelist: &[WhitelistEntry],
    bypass: &[BypassEntry],
    profile: &XrayInboundProfile,
    route: ProxyRoute<'_>,
) -> Vec<Value> {
    let mut rules = Vec::new();

    if profile.is_tunnel() {
        // Remote DNS lookups (tcp:// upstreams) follow the proxy; must precede the
        // direct rule below. Bootstrap (UDP) lookups of the proxy host stay direct.
        let mut remote_dns = json!({
            "type": "field",
            "inboundTag": [TUNNEL_DNS_INTERNAL_TAG],
            "network": "tcp",
        });
        route.apply(&mut remote_dns);
        rules.push(remote_dns);
        rules.push(json!({
            "type": "field",
            "inboundTag": [TUNNEL_DNS_INTERNAL_TAG],
            "outboundTag": "direct",
        }));
        // App DNS captured by the tun → built-in DNS, not proxy.
        let mut dns_rule = json!({
            "type": "field",
            "port": "53",
            "outboundTag": TUNNEL_DNS_OUT_TAG,
        });
        if matches!(profile, XrayInboundProfile::DesktopTun { .. }) {
            dns_rule["inboundTag"] = json!([profile.inbound_tag()]);
            dns_rule["network"] = json!("tcp,udp");
        }
        rules.push(dns_rule);
    }

    for entry in whitelist.iter().filter(|entry| entry.enabled) {
        if let Some(rule) = whitelist_rule(entry, route) {
            rules.push(rule);
        }
    }

    for entry in bypass.iter().filter(|entry| entry.enabled) {
        if let Some(rule) = bypass_rule(entry) {
            rules.push(rule);
        }
    }

    rules.push(json!({
        "type": "field",
        "domain": ["domain:local"],
        "outboundTag": "direct",
    }));
    rules.push(json!({
        "type": "field",
        "ip": LOCAL_CIDRS,
        "outboundTag": "direct",
    }));
    let mut proxied_inbounds = vec![profile.inbound_tag()];
    if matches!(profile, XrayInboundProfile::DesktopTun { .. }) {
        // Mixed inbound stays live for probes/metrics and must also use the proxy.
        proxied_inbounds.push(MIXED_INBOUND_TAG);
    }
    let mut catch_all = json!({
        "type": "field",
        "inboundTag": proxied_inbounds,
    });
    route.apply(&mut catch_all);
    rules.push(catch_all);

    rules
}

pub(super) fn whitelist_rule(entry: &WhitelistEntry, route: ProxyRoute<'_>) -> Option<Value> {
    routing_field_rule(entry.kind, &entry.value, route)
}

pub(super) fn bypass_rule(entry: &BypassEntry) -> Option<Value> {
    routing_field_rule(entry.kind, &entry.value, ProxyRoute::Outbound("direct"))
}

pub(super) fn routing_field_rule(
    kind: RuleKind,
    value: &str,
    route: ProxyRoute<'_>,
) -> Option<Value> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }

    let mut rule = json!({ "type": "field" });

    match kind {
        RuleKind::Domain => {
            rule["domain"] = json!([domain_match_value(trimmed)]);
        }
        RuleKind::Ip => {
            rule["ip"] = json!([trimmed]);
        }
        RuleKind::Cidr => {
            rule["ip"] = json!([trimmed]);
        }
    }

    route.apply(&mut rule);

    Some(rule)
}

pub(super) fn domain_match_value(value: &str) -> String {
    if let Some(suffix) = value.strip_prefix("*.") {
        format!("domain:{suffix}")
    } else {
        value.to_string()
    }
}
