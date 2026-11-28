//! Pure `route` / `networksetup` command builders for the macOS tunnel adapter.

use std::net::IpAddr;

use crate::route::{planned_route_entries, OsCommand, PhysicalRoute, RouteEntry, TunnelRoutePlan};

use super::{NETWORKSETUP, ROUTE};

#[cfg_attr(not(test), allow(dead_code))]
pub fn plan_macos_apply_commands(
    plan: &TunnelRoutePlan,
    physical: &PhysicalRoute,
) -> Vec<OsCommand> {
    planned_route_entries(plan, physical)
        .iter()
        .map(macos_add_entry)
        .collect()
}

#[allow(dead_code)]
pub fn plan_macos_restore_commands(entries: &[RouteEntry]) -> Vec<OsCommand> {
    entries.iter().rev().map(macos_delete_entry).collect()
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn plan_macos_dns_apply_commands(plan: &TunnelRoutePlan) -> Vec<OsCommand> {
    if plan.dns_servers.is_empty() {
        return Vec::new();
    }
    plan.managed_services
        .iter()
        .map(|service| set_dnsservers_command(service, &plan.dns_servers))
        .collect()
}

pub(super) fn macos_add_entry(entry: &RouteEntry) -> OsCommand {
    if entry.blackhole {
        return macos_add_blackhole(&entry.destination.to_string());
    }
    let ipv6 = entry.destination.addr().is_ipv6();
    let host = match entry.destination {
        ipnet::IpNet::V4(net) => net.prefix_len() == 32,
        ipnet::IpNet::V6(net) => net.prefix_len() == 128,
    };
    let destination = if host {
        entry.destination.addr().to_string()
    } else {
        entry.destination.to_string()
    };
    macos_add_destination(
        &destination,
        entry.gateway,
        entry.interface.as_deref().unwrap_or_default(),
        ipv6,
        host,
    )
}

/// Fail-fast v6 blackhole: reject (ICMP unreachable) via the loopback gateway.
pub(super) fn macos_add_blackhole(destination: &str) -> OsCommand {
    OsCommand::new(
        ROUTE,
        ["-n", "add", "-inet6", "-net", destination, "::1", "-reject"],
    )
}

pub(super) fn macos_get_entry(entry: &RouteEntry) -> OsCommand {
    let mut args = vec!["-n".to_string(), "get".to_string()];
    if entry.destination.addr().is_ipv6() {
        args.push("-inet6".to_string());
    }
    if entry.destination.prefix_len() == entry.destination.max_prefix_len() {
        args.push("-host".to_string());
        args.push(entry.destination.addr().to_string());
    } else {
        args.push("-net".to_string());
        args.push(entry.destination.to_string());
    }
    OsCommand::new(ROUTE, args)
}

/// A link-local v6 gateway is only meaningful with its scope (`fe80::1%en0`).
pub(super) fn gateway_arg(gateway: IpAddr, interface: &str) -> String {
    match gateway {
        IpAddr::V6(addr) if (addr.segments()[0] & 0xffc0) == 0xfe80 && !interface.is_empty() => {
            format!("{addr}%{interface}")
        }
        other => other.to_string(),
    }
}

pub(super) fn macos_add_destination(
    destination: &str,
    gateway: Option<IpAddr>,
    interface: &str,
    ipv6: bool,
    host: bool,
) -> OsCommand {
    let mut args = vec!["-n".to_string(), "add".to_string()];
    if ipv6 {
        args.push("-inet6".to_string());
    }
    args.push(if host { "-host" } else { "-net" }.to_string());
    args.push(destination.to_string());
    if let Some(gateway) = gateway {
        args.push(gateway_arg(gateway, interface));
    } else {
        args.push("-interface".to_string());
        args.push(interface.to_string());
    }
    OsCommand::new(ROUTE, args)
}

pub(super) fn macos_delete_entry(entry: &RouteEntry) -> OsCommand {
    let ipv6 = entry.destination.addr().is_ipv6();
    let host = match entry.destination {
        ipnet::IpNet::V4(net) => net.prefix_len() == 32,
        ipnet::IpNet::V6(net) => net.prefix_len() == 128,
    };
    let mut args = vec!["-n".to_string(), "delete".to_string()];
    if ipv6 {
        args.push("-inet6".to_string());
    }
    args.push(if host { "-host" } else { "-net" }.to_string());
    args.push(if host {
        entry.destination.addr().to_string()
    } else {
        entry.destination.to_string()
    });
    OsCommand::new(ROUTE, args)
}

pub(super) fn set_dnsservers_command(service: &str, servers: &[IpAddr]) -> OsCommand {
    let mut args = vec!["-setdnsservers".to_string(), service.to_string()];
    if servers.is_empty() {
        args.push("Empty".to_string());
    } else {
        args.extend(servers.iter().map(ToString::to_string));
    }
    OsCommand::new(NETWORKSETUP, args)
}
