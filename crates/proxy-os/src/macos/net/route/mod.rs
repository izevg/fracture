use std::net::IpAddr;
use std::sync::Arc;

use crate::error::{OsProxyError, RouteOperation};
use crate::route::{
    add_outcome_from_error, delete_outcome_from_error, is_physical_candidate,
    select_physical_default, stderr_already_exists, DefaultRouteCandidate, DnsSnapshot,
    ExistingRoute, MacosDnsServiceSnapshot, OsCommand, PhysicalRoute, RouteApplyResult,
    RouteDeleteResult, RouteEntry, TunnelRouteAdapter, TunnelRoutePlan,
};

use super::super::command::{CommandOutput, CommandRunner};
use super::super::RealCommandRunner;

mod parse;
mod plan;
#[cfg(test)]
mod tests;

#[cfg(test)]
use parse::parse_route_get_exact;
#[allow(unused_imports)]
pub use parse::{
    parse_dnsservers, parse_netstat_defaults, parse_network_service_for_device, parse_route_get,
    parse_route_get_exact_streams,
};
use plan::{macos_add_entry, macos_delete_entry, macos_get_entry, set_dnsservers_command};
#[allow(unused_imports)]
pub use plan::{
    plan_macos_apply_commands, plan_macos_dns_apply_commands, plan_macos_restore_commands,
};

const ROUTE: &str = "/sbin/route";
const NETWORKSETUP: &str = "/usr/sbin/networksetup";
const NETSTAT: &str = "/usr/sbin/netstat";

pub struct MacOsTunnelRouteAdapter {
    runner: Arc<dyn CommandRunner>,
}

impl MacOsTunnelRouteAdapter {
    pub fn new() -> Self {
        Self::with_runner(Arc::new(RealCommandRunner))
    }

    pub fn with_runner(runner: Arc<dyn CommandRunner>) -> Self {
        Self { runner }
    }

    fn run(&self, command: &OsCommand) -> Result<String, OsProxyError> {
        self.runner.run(&command.program, &command.argv())
    }

    fn run_with_stderr(&self, command: &OsCommand) -> Result<CommandOutput, OsProxyError> {
        self.runner
            .run_with_stderr(&command.program, &command.argv())
    }

    fn netstat_candidates(&self, ipv6: bool) -> Result<Vec<DefaultRouteCandidate>, OsProxyError> {
        let family = if ipv6 { "inet6" } else { "inet" };
        let output = self
            .run(&OsCommand::new(NETSTAT, ["-rn", "-f", family]))
            .map_err(|error| {
                OsProxyError::route(RouteOperation::PhysicalDefault, error.to_string())
            })?;
        Ok(parse_netstat_defaults(&output))
    }

    fn capture_service_dns(
        &self,
        services: &[String],
        dns_servers: &[IpAddr],
    ) -> Result<DnsSnapshot, OsProxyError> {
        // Nothing to apply, or no service to apply it to: report Empty so the
        // adapter never claims a DNS override that did not happen.
        if services.is_empty() || dns_servers.is_empty() {
            return Ok(DnsSnapshot::Empty);
        }

        let mut captured = Vec::with_capacity(services.len());
        for name in services {
            let output = match self.run(&OsCommand::new(
                NETWORKSETUP,
                ["-getdnsservers", name.as_str()],
            )) {
                Ok(output) => output,
                Err(error) if is_unrecognized_service(&error.to_string()) => {
                    tracing::warn!(service = %name, "network service is gone; DNS not managed for it");
                    continue;
                }
                Err(error) => {
                    return Err(OsProxyError::route(RouteOperation::Dns, error.to_string()))
                }
            };
            if is_unrecognized_service(&output) {
                tracing::warn!(service = %name, "network service is gone; DNS not managed for it");
                continue;
            }
            captured.push(MacosDnsServiceSnapshot {
                name: name.clone(),
                servers: parse_dnsservers(&output),
            });
        }
        if captured.is_empty() {
            return Ok(DnsSnapshot::Empty);
        }
        Ok(DnsSnapshot::Macos { services: captured })
    }

    fn verify_added_route(
        &self,
        entry: &RouteEntry,
        output: &str,
    ) -> Result<RouteApplyResult, OsProxyError> {
        match self.query_route(entry)? {
            Some(existing) if entry.matches_existing(&existing) => Ok(RouteApplyResult::Added),
            Some(existing) => Err(OsProxyError::route(
                RouteOperation::Apply,
                format_route_verification_detail(
                    format!(
                        "route add {} exited 0, but routing table holds conflicting route ({})",
                        entry.destination,
                        existing.describe()
                    ),
                    output,
                ),
            )),
            None => {
                let detail = format_route_verification_detail(
                    format!(
                        "route add {} exited 0 without installing the route",
                        entry.destination
                    ),
                    output,
                );
                Err(OsProxyError::route(RouteOperation::Apply, detail))
            }
        }
    }

    fn verify_deleted_route(
        &self,
        entry: &RouteEntry,
        output: &str,
    ) -> Result<RouteDeleteResult, OsProxyError> {
        match self.query_route(entry)? {
            None => Ok(RouteDeleteResult::Deleted),
            Some(existing) if entry.matches_existing(&existing) => {
                let detail = format_route_verification_detail(
                    format!(
                        "route delete {} exited 0, but route ({}) is still present",
                        entry.destination,
                        existing.describe()
                    ),
                    output,
                );
                Err(OsProxyError::route(RouteOperation::Restore, detail))
            }
            Some(existing) if has_affirmative_mismatch(entry, &existing) => {
                Ok(RouteDeleteResult::AlreadyGone)
            }
            Some(existing) => {
                let detail = format_route_verification_detail(
                    format!(
                        "route delete {} exited 0, but post-delete route identity ({}) is indeterminate",
                        entry.destination,
                        existing.describe()
                    ),
                    output,
                );
                Err(OsProxyError::route(RouteOperation::Restore, detail))
            }
        }
    }
}

impl Default for MacOsTunnelRouteAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl TunnelRouteAdapter for MacOsTunnelRouteAdapter {
    fn physical_default(
        &self,
        exclude_interface: Option<&str>,
    ) -> Result<PhysicalRoute, OsProxyError> {
        let v4 = self
            .run(&OsCommand::new(ROUTE, ["-n", "get", "default"]))
            .map_err(|error| {
                OsProxyError::route(RouteOperation::PhysicalDefault, error.to_string())
            })?;
        let (gateway_v4, interface) = parse_route_get(&v4)?;
        let tun_is_default = match (interface.as_deref(), exclude_interface) {
            (Some(iface), Some(tun)) => iface.eq_ignore_ascii_case(tun),
            _ => false,
        } || interface
            .as_deref()
            .is_some_and(|iface| !is_physical_candidate(iface));

        let (interface, gateway_v4) = match interface {
            Some(iface) if !tun_is_default => (
                iface,
                gateway_v4.and_then(|ip| match ip {
                    IpAddr::V4(addr) => Some(addr),
                    IpAddr::V6(_) => None,
                }),
            ),
            _ => {
                let chosen =
                    select_physical_default(&self.netstat_candidates(false)?, exclude_interface)
                        .ok_or_else(|| {
                            OsProxyError::route(
                                RouteOperation::PhysicalDefault,
                                "no non-tun IPv4 default route",
                            )
                        })?;
                (
                    chosen.interface,
                    chosen.gateway.and_then(|ip| match ip {
                        IpAddr::V4(addr) => Some(addr),
                        IpAddr::V6(_) => None,
                    }),
                )
            }
        };

        let gateway_v6 = match self.run(&OsCommand::new(ROUTE, ["-n", "get", "-inet6", "default"]))
        {
            Ok(output) => {
                let (gateway, v6_iface) = parse_route_get(&output)?;
                if v6_iface.is_some_and(|name| name.eq_ignore_ascii_case(&interface)) {
                    gateway
                } else {
                    // A link-local IPv6 gateway is scoped to the selected uplink.
                    self.netstat_candidates(true)?
                        .into_iter()
                        .filter(|candidate| candidate.interface.eq_ignore_ascii_case(&interface))
                        .min_by_key(|candidate| candidate.metric)
                        .and_then(|candidate| candidate.gateway)
                }
            }
            Err(_) => None,
        };

        Ok(PhysicalRoute {
            interface,
            gateway_v4,
            gateway_v6: match gateway_v6 {
                Some(IpAddr::V6(addr)) => Some(addr),
                _ => None,
            },
        })
    }

    fn capture_dns(&self, plan: &TunnelRoutePlan) -> Result<DnsSnapshot, OsProxyError> {
        self.capture_service_dns(&plan.managed_services, &plan.dns_servers)
    }

    fn capture_dns_for_physical(
        &self,
        plan: &TunnelRoutePlan,
        physical: &PhysicalRoute,
    ) -> Result<DnsSnapshot, OsProxyError> {
        if plan.dns_servers.is_empty() {
            return Ok(DnsSnapshot::Empty);
        }
        let output = self
            .run(&OsCommand::new(NETWORKSETUP, ["-listnetworkserviceorder"]))
            .map_err(|error| OsProxyError::route(RouteOperation::Dns, error.to_string()))?;
        let Some(active_service) = parse_network_service_for_device(&output, &physical.interface)
        else {
            tracing::warn!(
                interface = %physical.interface,
                "no enabled macOS network service matches active uplink; DNS not overridden"
            );
            return Ok(DnsSnapshot::Empty);
        };

        let mut target_services = vec![active_service.clone()];
        for service in &plan.managed_services {
            if !target_services.iter().any(|existing| existing == service) {
                target_services.push(service.clone());
            }
        }

        let snapshot = self.capture_service_dns(&target_services, &plan.dns_servers)?;
        let active_captured = matches!(
            &snapshot,
            DnsSnapshot::Macos { services }
                if services.iter().any(|service| service.name == active_service)
        );
        if !active_captured {
            tracing::warn!(
                interface = %physical.interface,
                service = %active_service,
                "active macOS network service could not be captured; DNS not overridden"
            );
            return Ok(DnsSnapshot::Empty);
        }
        Ok(snapshot)
    }

    fn supports_route_query(&self) -> bool {
        true
    }

    fn query_route(&self, entry: &RouteEntry) -> Result<Option<ExistingRoute>, OsProxyError> {
        match self.run_with_stderr(&macos_get_entry(entry)) {
            Ok(output) => {
                parse_route_get_exact_streams(&output.stdout, &output.stderr, entry.destination)
            }
            Err(error) => match delete_outcome_from_error(&error) {
                Ok(_) => Ok(None),
                Err(error) => Err(error),
            },
        }
    }

    fn add_route(&self, entry: &RouteEntry) -> Result<RouteApplyResult, OsProxyError> {
        match self.run_with_stderr(&macos_add_entry(entry)) {
            Ok(output) => {
                if stderr_already_exists(&output.stdout) || stderr_already_exists(&output.stderr) {
                    return Ok(RouteApplyResult::Preexisting);
                }
                self.verify_added_route(entry, &output.combined())
            }
            Err(error) => add_outcome_from_error(&error),
        }
    }

    fn delete_route(&self, entry: &RouteEntry) -> Result<RouteDeleteResult, OsProxyError> {
        match self.run_with_stderr(&macos_delete_entry(entry)) {
            Ok(output) => self.verify_deleted_route(entry, &output.combined()),
            Err(error) => delete_outcome_from_error(&error),
        }
    }

    fn apply_dns(
        &self,
        plan: &TunnelRoutePlan,
        dns: &DnsSnapshot,
    ) -> Result<DnsSnapshot, OsProxyError> {
        // Only services captured for restore may be mutated: every override has a way back.
        let DnsSnapshot::Macos { services } = dns else {
            return Ok(dns.clone());
        };
        if plan.dns_servers.is_empty() {
            return Ok(dns.clone());
        }
        for service in services {
            self.run(&set_dnsservers_command(&service.name, &plan.dns_servers))
                .map_err(|error| OsProxyError::route(RouteOperation::Dns, error.to_string()))?;
        }
        Ok(dns.clone())
    }

    fn restore_dns(&self, dns: &DnsSnapshot) -> Result<(), OsProxyError> {
        let DnsSnapshot::Macos { services } = dns else {
            return Ok(());
        };
        // Best effort over ALL services: one vanished service (Wi-Fi removed, adapter
        // unplugged) must not leave the others on the tunnel resolver.
        let mut failures = Vec::new();
        for service in services {
            match self.run(&set_dnsservers_command(&service.name, &service.servers)) {
                Ok(_) => {}
                Err(error) if is_unrecognized_service(&error.to_string()) => {}
                Err(error) => failures.push(format!("{}: {error}", service.name)),
            }
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(OsProxyError::route(
                RouteOperation::Dns,
                failures.join("; "),
            ))
        }
    }
}

/// True only when `existing` affirmatively names a different target (blackhole/reject
/// state, gateway, or interface), never when fields are simply missing/truncated.
fn has_affirmative_mismatch(entry: &RouteEntry, existing: &ExistingRoute) -> bool {
    if entry.blackhole != existing.blackhole {
        return true;
    }
    if entry.blackhole {
        return false;
    }
    let gateway_differs = match (entry.gateway, existing.gateway) {
        (Some(expected), Some(actual)) => expected != actual,
        (None, Some(_)) => true,
        _ => false,
    };
    let interface_differs = match (entry.interface.as_deref(), existing.interface.as_deref()) {
        (Some(expected), Some(actual)) => !expected.eq_ignore_ascii_case(actual),
        _ => false,
    };
    gateway_differs || interface_differs
}

fn format_route_verification_detail(base: String, output: &str) -> String {
    let trimmed = output.trim();
    if trimmed.is_empty() {
        base
    } else {
        format!("{base}: {trimmed}")
    }
}

/// `networksetup` says this for a service that no longer exists.
fn is_unrecognized_service(text: &str) -> bool {
    text.to_ascii_lowercase()
        .contains("not a recognized network service")
}
