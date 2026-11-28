//! Pure route planning and error classification helpers (no OS access).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::{SystemTime, UNIX_EPOCH};

use ipnet::{IpNet, Ipv4Net, Ipv6Net};

use super::{DefaultRouteCandidate, PhysicalRoute, RouteEntry, RouteStep, TunnelRoutePlan};
use crate::error::{OsProxyError, RouteErrorKind, RouteOperation};

pub fn parse_ip_addr_loose(value: &str) -> Result<IpAddr, OsProxyError> {
    let stripped = value.split('%').next().unwrap_or(value).trim();
    stripped.parse::<IpAddr>().map_err(|error| {
        OsProxyError::route_kind(
            RouteOperation::Parse,
            RouteErrorKind::Parse,
            format!("invalid address {value}: {error}"),
        )
    })
}

pub fn select_physical_default(
    candidates: &[DefaultRouteCandidate],
    exclude_interface: Option<&str>,
) -> Option<DefaultRouteCandidate> {
    candidates
        .iter()
        .filter(|candidate| {
            exclude_interface.is_none_or(|tun| !iface_eq(&candidate.interface, tun))
                && is_physical_candidate(&candidate.interface)
        })
        .min_by_key(|candidate| candidate.metric)
        .cloned()
}

/// Interface families that are never the physical uplink for the tunnel bypass:
/// VM/internet-sharing bridges (`bridge100`), AirDrop/AWDL (`awdl0`), low-latency
/// WLAN (`llw0`), `anpi*` and Wi-Fi access-point (`ap1`) links, plus loopback.
/// A third-party VPN (`ipsec0`, `utun*` of another tool) stays legitimate.
const NON_PHYSICAL_FAMILIES: [&str; 6] = ["bridge", "awdl", "llw", "anpi", "ap", "lo"];

/// False for interfaces named `<non-physical family><digits>`.
pub fn is_physical_candidate(interface: &str) -> bool {
    let lower = interface.to_ascii_lowercase();
    let family = lower.trim_end_matches(|c: char| c.is_ascii_digit());
    let has_index = family.len() < lower.len();
    !(has_index && NON_PHYSICAL_FAMILIES.contains(&family))
}

pub(super) fn iface_eq(left: &str, right: &str) -> bool {
    left.eq_ignore_ascii_case(right)
}

pub fn split_default_v4() -> [IpNet; 2] {
    [
        IpNet::V4(Ipv4Net::new(Ipv4Addr::new(0, 0, 0, 0), 1).expect("0.0.0.0/1")),
        IpNet::V4(Ipv4Net::new(Ipv4Addr::new(128, 0, 0, 0), 1).expect("128.0.0.0/1")),
    ]
}

pub fn split_default_v6() -> [IpNet; 2] {
    [
        IpNet::V6(Ipv6Net::new(Ipv6Addr::UNSPECIFIED, 1).expect("::/1")),
        IpNet::V6(Ipv6Net::new(Ipv6Addr::new(0x8000, 0, 0, 0, 0, 0, 0, 0), 1).expect("8000::/1")),
    ]
}

pub fn host_prefix(ip: IpAddr) -> IpNet {
    match ip {
        IpAddr::V4(addr) => IpNet::V4(Ipv4Net::new(addr, 32).expect("v4 /32")),
        IpAddr::V6(addr) => IpNet::V6(Ipv6Net::new(addr, 128).expect("v6 /128")),
    }
}

pub fn physical_gateway_for(ip: IpAddr, physical: &PhysicalRoute) -> Option<IpAddr> {
    match ip {
        IpAddr::V4(_) => physical.gateway_v4.map(IpAddr::V4),
        IpAddr::V6(_) => physical.gateway_v6.map(IpAddr::V6),
    }
}

fn bypass_gateway_for(destination: IpNet, physical: &PhysicalRoute) -> Option<IpAddr> {
    // The gateway itself is reached on-link through the physical interface.
    physical_gateway_for(destination.addr(), physical)
        .filter(|gateway| host_prefix(*gateway) != destination)
}

pub fn planned_route_entries(plan: &TunnelRoutePlan, physical: &PhysicalRoute) -> Vec<RouteEntry> {
    let mut entries = Vec::new();

    for ip in &plan.server_ips {
        if ip.is_ipv6() && !plan.ipv6 {
            continue;
        }
        let destination = host_prefix(*ip);
        entries.push(RouteEntry {
            destination,
            gateway: bypass_gateway_for(destination, physical),
            interface: Some(physical.interface.clone()),
            metric: None,
            preexisting: false,
            blackhole: false,
            step: RouteStep::Pending,
        });
    }

    for cidr in &plan.bypass_cidrs {
        if cidr.addr().is_ipv6() && !plan.ipv6 {
            continue;
        }
        entries.push(RouteEntry {
            destination: *cidr,
            gateway: bypass_gateway_for(*cidr, physical),
            interface: Some(physical.interface.clone()),
            metric: None,
            preexisting: false,
            blackhole: false,
            step: RouteStep::Pending,
        });
    }

    for destination in split_default_v4() {
        entries.push(RouteEntry {
            destination,
            gateway: None,
            interface: Some(plan.tun_interface.clone()),
            metric: Some(0),
            preexisting: false,
            blackhole: false,
            step: RouteStep::Pending,
        });
    }

    for destination in split_default_v6() {
        entries.push(RouteEntry {
            destination,
            gateway: None,
            interface: if plan.ipv6 {
                Some(plan.tun_interface.clone())
            } else {
                None
            },
            metric: Some(0),
            preexisting: false,
            blackhole: !plan.ipv6,
            step: RouteStep::Pending,
        });
    }

    entries
}

/// Interface names reach argv of privileged commands: restrict to a safe charset and
/// never allow a leading `-` (option injection).
pub fn validate_interface_name(name: &str) -> Result<(), OsProxyError> {
    let valid = !name.is_empty()
        && name.len() <= 32
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'));
    if valid {
        Ok(())
    } else {
        Err(OsProxyError::InvalidInput(format!(
            "invalid interface name {name:?} (expected ^[A-Za-z0-9._-]{{1,32}}$, no leading '-')"
        )))
    }
}

pub fn unix_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}
