//! Parsers for `route -n get`, `netstat -rn` and `networksetup -getdnsservers` output.

use std::net::IpAddr;

use crate::error::OsProxyError;
use crate::route::{parse_ip_addr_loose, DefaultRouteCandidate, ExistingRoute};

pub fn parse_route_get(output: &str) -> Result<(Option<IpAddr>, Option<String>), OsProxyError> {
    let mut gateway = None;
    let mut interface = None;

    for line in output.lines() {
        let line = line.trim();
        if let Some(value) = line.strip_prefix("gateway:") {
            let value = value.trim();
            if !value.is_empty() && !value.eq_ignore_ascii_case("default") {
                gateway = Some(parse_ip_addr_loose(value)?);
            }
        } else if let Some(value) = line.strip_prefix("interface:") {
            let value = value.trim();
            if !value.is_empty() {
                interface = Some(value.to_string());
            }
        }
    }

    Ok((gateway, interface))
}

/// Parses `route -n get` output into the route for exactly `wanted` (route get does
/// longest-prefix lookup, so a broader match such as `default` is NOT a hit).
pub fn parse_route_get_exact(output: &str, wanted: ipnet::IpNet) -> Option<ExistingRoute> {
    let mut destination: Option<IpAddr> = None;
    let mut prefix: Option<u8> = None;
    let mut gateway = None;
    let mut interface = None;
    let mut blackhole = false;

    for line in output.lines() {
        let line = line.trim();
        if let Some(value) = line.strip_prefix("destination:") {
            let value = value.trim();
            destination = if value.eq_ignore_ascii_case("default") {
                Some(match wanted {
                    ipnet::IpNet::V4(_) => IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED),
                    ipnet::IpNet::V6(_) => IpAddr::V6(std::net::Ipv6Addr::UNSPECIFIED),
                })
            } else {
                parse_ip_addr_loose(value).ok()
            };
        } else if let Some(value) = line.strip_prefix("mask:") {
            let value = value.trim();
            prefix = if value.eq_ignore_ascii_case("default") {
                Some(0)
            } else {
                parse_ip_addr_loose(value).ok().map(mask_prefix_len)
            };
        } else if let Some(value) = line.strip_prefix("gateway:") {
            gateway = parse_ip_addr_loose(value.trim()).ok();
        } else if let Some(value) = line.strip_prefix("interface:") {
            interface = Some(value.trim().to_string()).filter(|name| !name.is_empty());
        } else if let Some(value) = line.strip_prefix("flags:") {
            let flags = value.to_ascii_uppercase();
            blackhole = flags.contains("BLACKHOLE") || flags.contains("REJECT");
        }
    }

    let destination = destination?;
    // Host routes print no mask line.
    let prefix = prefix.unwrap_or(match destination {
        IpAddr::V4(_) => 32,
        IpAddr::V6(_) => 128,
    });
    if destination != wanted.addr() || prefix != wanted.prefix_len() {
        return None;
    }
    Some(ExistingRoute {
        gateway,
        interface,
        blackhole,
    })
}

fn mask_prefix_len(mask: IpAddr) -> u8 {
    match mask {
        IpAddr::V4(addr) => u32::from(addr).leading_ones() as u8,
        IpAddr::V6(addr) => u128::from(addr).leading_ones() as u8,
    }
}

pub fn parse_netstat_defaults(output: &str) -> Vec<DefaultRouteCandidate> {
    let mut candidates = Vec::new();
    for line in output.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.first().copied() != Some("default") || cols.len() < 4 {
            continue;
        }
        // `netstat -rn` columns: Destination Gateway Flags Netif [Expire]. Reject (R)
        // and blackhole (B) defaults, or the `!` marker, are never an uplink.
        let flags = cols.get(2).copied().unwrap_or_default();
        if flags.contains(['R', 'B']) || cols[3..].contains(&"!") {
            continue;
        }
        // Prefer the unscoped default; an interface-scoped one (`I`) ranks after it.
        let metric = if flags.contains('I') { 10 } else { 0 };
        candidates.push(DefaultRouteCandidate {
            interface: cols[3].to_string(),
            gateway: parse_ip_addr_loose(cols[1]).ok(),
            metric,
        });
    }
    candidates
}

pub fn parse_dnsservers(output: &str) -> Vec<IpAddr> {
    if output.to_ascii_lowercase().contains("aren't any") {
        return Vec::new();
    }

    output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .filter(|line| !line.to_ascii_lowercase().contains("dns server"))
        .filter_map(|line| line.parse::<IpAddr>().ok())
        .collect()
}

/// Parses `/usr/sbin/networksetup -listnetworkserviceorder` and returns the first
/// enabled macOS Network Service bound to `device` (exact match).
pub fn parse_network_service_for_device(output: &str, device: &str) -> Option<String> {
    if device.is_empty() {
        return None;
    }

    let mut current_service: Option<String> = None;
    for raw_line in output.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            current_service = None;
            continue;
        }
        if let Some(service_name) = parse_enabled_service_header(line) {
            current_service = Some(service_name);
            continue;
        }
        if line.starts_with("(*)") {
            current_service = None;
            continue;
        }
        if let Some(service) = current_service.take() {
            if extract_device_name(line).is_some_and(|found| found == device) {
                return Some(service);
            }
        }
    }
    None
}

fn parse_enabled_service_header(line: &str) -> Option<String> {
    let rest = line.strip_prefix('(')?;
    let (index, name) = rest.split_once(')')?;
    if index.is_empty() || !index.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_string())
}

fn extract_device_name(line: &str) -> Option<&str> {
    let (_, tail) = line.split_once("Device:")?;
    let device = tail.split([',', ')']).next()?.trim();
    (!device.is_empty()).then_some(device)
}
