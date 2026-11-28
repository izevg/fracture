//! Inbound, sniffing, TUN and tunnel-DNS sections of the generated Xray config.

use super::*;

/// Hostnames of the proxy servers (non-IP `vnext`/`servers` addresses of `proxy-*`
/// outbounds), sorted and deduplicated. These are the only names that must resolve
/// directly: the proxy dial needs DNS before the tunnel to the proxy exists.
pub(super) fn bootstrap_hostnames(outbounds: &[Value]) -> Vec<String> {
    let mut hosts: Vec<String> = outbounds
        .iter()
        .filter(|outbound| is_proxy_tag(outbound))
        .filter_map(|outbound| outbound.get("settings"))
        .flat_map(|settings| {
            ["vnext", "servers"]
                .into_iter()
                .filter_map(|key| settings.get(key).and_then(Value::as_array))
                .flatten()
        })
        .filter_map(|server| server.get("address").and_then(Value::as_str))
        .map(|host| host.trim().trim_start_matches('[').trim_end_matches(']'))
        .filter(|host| !host.is_empty() && host.parse::<std::net::IpAddr>().is_err())
        // xray's `full:` domain matcher is case-sensitive and the DNS app does not lowercase.
        .map(|host| host.to_ascii_lowercase())
        .collect();
    hosts.sort();
    hosts.dedup();
    hosts
}

/// Tunnel DNS shared by Android and desktop tun (`None` for mixed, which resolves
/// remotely via CONNECT/socks5h).
///
/// Two classes of lookups:
/// - **Bootstrap** (`bootstrap`, the proxy server hostnames): plain UDP servers
///   pinned with `domains: ["full:<host>"]`; routing sends `dns-internal` UDP to
///   `direct`. Required, otherwise dialing the proxy would need the proxy (loop).
///   On Android `localhost` (system resolver) is added for these names only.
/// - **Everything else**: `tcp://` upstreams; routing sends `dns-internal` TCP to the
///   proxy route, so the ISP never sees or tampers with user lookups.
///
/// Trap: a server entry with an empty `domains` list matches *every* name in xray,
/// so when `bootstrap` is empty (all proxy servers are IP literals) no bootstrap
/// entries are emitted at all.
pub(super) fn tunnel_dns(profile: &XrayInboundProfile, bootstrap: &[String]) -> Option<Value> {
    let query_strategy = match profile {
        XrayInboundProfile::DesktopMixed => return None,
        XrayInboundProfile::AndroidTun | XrayInboundProfile::DesktopTun { ipv6: true, .. } => {
            "UseIP"
        }
        XrayInboundProfile::DesktopTun { ipv6: false, .. } => "UseIPv4",
    };
    let mut servers: Vec<Value> = Vec::new();
    if !bootstrap.is_empty() {
        let domains: Vec<String> = bootstrap.iter().map(|h| format!("full:{h}")).collect();
        let mut addresses: Vec<&str> = TUNNEL_DNS_SERVERS.to_vec();
        // `localhost` (Go system resolver) is the ISP resolver on Android, where the
        // xray process is excluded from the VpnService: acceptable for bootstrap only.
        // On desktop it points into the tun and would loop through tun-in:53.
        if matches!(profile, XrayInboundProfile::AndroidTun) {
            addresses.push("localhost");
        }
        servers.extend(addresses.into_iter().map(|address| {
            json!({
                "address": address,
                "domains": domains,
                "skipFallback": true,
            })
        }));
    }
    servers.extend(TUNNEL_DNS_SERVERS.iter().map(|address| {
        json!({
            "address": format!("tcp://{address}:53"),
            "skipFallback": false,
        })
    }));
    Some(json!({
        "servers": servers,
        "queryStrategy": query_strategy,
        "tag": TUNNEL_DNS_INTERNAL_TAG,
    }))
}

/// Sets `streamSettings.sockopt.interface` on every outbound except `block`.
pub(super) fn bind_outbounds_to_interface(outbounds: &mut [Value], interface: &str) {
    for outbound in outbounds
        .iter_mut()
        .filter(|outbound| outbound.get("tag").and_then(Value::as_str) != Some("block"))
    {
        outbound["streamSettings"]["sockopt"]["interface"] = json!(interface);
    }
}

pub(super) fn build_inbounds_json(port: u16, profile: &XrayInboundProfile) -> Value {
    let mixed = json!({
        "tag": MIXED_INBOUND_TAG,
        "listen": LOOPBACK_HOST,
        "port": port,
        "protocol": "mixed",
        "settings": {
            "auth": "noauth",
            "udp": true,
        },
        "sniffing": inbound_sniffing(),
    });
    match profile {
        XrayInboundProfile::DesktopMixed => json!([mixed]),
        XrayInboundProfile::AndroidTun => json!([tun_inbound("xray0", ANDROID_TUN_MTU)]),
        XrayInboundProfile::DesktopTun { name, mtu, .. } => {
            json!([tun_inbound(name, *mtu), mixed])
        }
    }
}

pub(super) fn inbound_sniffing() -> Value {
    json!({
        "enabled": true,
        "destOverride": ["http", "tls", "quic"],
    })
}

pub(super) fn tun_inbound(name: &str, mtu: u16) -> Value {
    json!({
        "tag": TUNNEL_INBOUND_TAG,
        "protocol": "tun",
        "settings": {
            "name": name,
            "MTU": mtu,
        },
        "sniffing": inbound_sniffing(),
    })
}
