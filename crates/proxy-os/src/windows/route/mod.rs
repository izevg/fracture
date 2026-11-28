#[cfg(target_os = "windows")]
pub(super) mod adapter;

#[cfg(target_os = "windows")]
mod address;

use std::net::IpAddr;

use crate::error::{OsProxyError, RouteOperation};
use crate::route::{delete_outcome_from_error, RouteEntry};
#[cfg(test)]
use crate::route::{planned_route_entries, PhysicalRoute, TunnelRoutePlan};

/// Windows has no `blackhole` route type for the v6 split-default when the tun does not
/// carry v6: the drop route lives on the loopback pseudo-interface (on-link, no next hop).
pub const WINDOWS_LOOPBACK_ALIAS: &str = "Loopback Pseudo-Interface 1";

/// Outcome of `ConvertInterfaceAliasToLuid`, decided from the numeric status only.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AliasLookup {
    Exists,
    Missing,
    Failed(u32),
}

/// `NO_ERROR`.
const STATUS_OK: u32 = 0;
/// `ERROR_INVALID_PARAMETER`: how this API reports an unknown alias.
const STATUS_INVALID_PARAMETER: u32 = 87;
/// `ERROR_NOT_FOUND`.
const STATUS_NOT_FOUND: u32 = 1168;

/// Locale-independent: never inspects message text, only the Win32 status code.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn classify_alias_lookup(status: u32) -> AliasLookup {
    match status {
        STATUS_OK => AliasLookup::Exists,
        STATUS_INVALID_PARAMETER | STATUS_NOT_FOUND => AliasLookup::Missing,
        other => AliasLookup::Failed(other),
    }
}

/// NUL-terminated UTF-16 alias, valid for non-ASCII (localized) adapter names.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn alias_to_wide(alias: &str) -> Vec<u16> {
    let mut wide: Vec<u16> = alias.encode_utf16().collect();
    wide.push(0);
    wide
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedWindowsRoute {
    pub destination: ipnet::IpNet,
    pub gateway: Option<IpAddr>,
    pub interface_alias: String,
    pub metric: u32,
}

impl TryFrom<&RouteEntry> for PlannedWindowsRoute {
    type Error = OsProxyError;

    /// No entry without an interface may reach the Win32 layer: blackholes are mapped to
    /// loopback, anything else without an interface is invalid.
    fn try_from(entry: &RouteEntry) -> Result<Self, Self::Error> {
        let (interface_alias, gateway) = if entry.blackhole {
            (WINDOWS_LOOPBACK_ALIAS.to_string(), None)
        } else {
            match &entry.interface {
                Some(alias) => (alias.clone(), entry.gateway),
                None => {
                    return Err(OsProxyError::InvalidInput(format!(
                        "route {} has no interface",
                        entry.destination
                    )))
                }
            }
        };
        Ok(Self {
            destination: entry.destination,
            gateway,
            interface_alias,
            metric: entry.metric.unwrap_or(0),
        })
    }
}

/// True when a delete/restore failure means the object is already gone.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn is_idempotent_delete_error(error: &OsProxyError) -> bool {
    delete_outcome_from_error(error).is_ok()
}

/// Reverts netsh-managed DNS on the tun. A vanished interface is already restored; a
/// netsh spawn failure is fail-loud (we cannot prove DNS was reverted).
#[cfg_attr(not(windows), allow(dead_code))]
pub fn restore_netsh_dns(
    runner: &dyn super::command::CommandRunner,
    tun_interface: &str,
    interface_exists: bool,
) -> Result<(), OsProxyError> {
    if !interface_exists {
        return Ok(());
    }
    for command in plan_windows_netsh_dns(tun_interface, &[]) {
        match runner.run(&command.program, &command.argv()) {
            Ok(_) => {}
            Err(error) if is_idempotent_delete_error(&error) => {}
            Err(error) => {
                return Err(OsProxyError::route(
                    RouteOperation::Restore,
                    error.to_string(),
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
pub fn plan_routes(plan: &TunnelRoutePlan, physical: &PhysicalRoute) -> Vec<PlannedWindowsRoute> {
    planned_route_entries(plan, physical)
        .iter()
        .map(|entry| PlannedWindowsRoute::try_from(entry).expect("planned route has interface"))
        .collect()
}

pub fn plan_windows_netsh_dns(
    tun_interface: &str,
    servers: &[IpAddr],
) -> Vec<crate::route::OsCommand> {
    if servers.is_empty() {
        return vec![crate::route::OsCommand::new(
            "netsh",
            [
                "interface",
                "ip",
                "set",
                "dns",
                &format!("name={tun_interface}"),
                "dhcp",
            ],
        )];
    }

    let mut commands = Vec::new();
    for (index, server) in servers.iter().enumerate() {
        if index == 0 {
            commands.push(crate::route::OsCommand::new(
                "netsh",
                [
                    "interface".to_string(),
                    "ip".to_string(),
                    "set".to_string(),
                    "dns".to_string(),
                    format!("name={tun_interface}"),
                    "static".to_string(),
                    server.to_string(),
                ],
            ));
        } else {
            commands.push(crate::route::OsCommand::new(
                "netsh",
                [
                    "interface".to_string(),
                    "ip".to_string(),
                    "add".to_string(),
                    "dns".to_string(),
                    format!("name={tun_interface}"),
                    server.to_string(),
                    format!("index={}", index + 1),
                ],
            ));
        }
    }
    commands
}

#[cfg(test)]
mod tests {
    use proxy_core::consts::service::TUN_INTERFACE_WINDOWS;

    #[test]
    fn alias_lookup_decision_uses_status_codes_only() {
        assert_eq!(super::classify_alias_lookup(0), super::AliasLookup::Exists);
        assert_eq!(
            super::classify_alias_lookup(87),
            super::AliasLookup::Missing
        );
        assert_eq!(
            super::classify_alias_lookup(1168),
            super::AliasLookup::Missing
        );
        assert_eq!(
            super::classify_alias_lookup(5),
            super::AliasLookup::Failed(5)
        );
    }

    #[test]
    fn alias_to_wide_keeps_non_english_names() {
        // Russian-locale Windows names the Ethernet adapter "Ethernet 2"/"Беспроводная сеть".
        let wide = super::alias_to_wide("Беспроводная сеть");
        assert_eq!(wide.last(), Some(&0));
        assert_eq!(
            String::from_utf16(&wide[..wide.len() - 1]).unwrap(),
            "Беспроводная сеть"
        );
        assert_eq!(
            super::alias_to_wide(TUN_INTERFACE_WINDOWS).len(),
            TUN_INTERFACE_WINDOWS.len() + 1
        );
    }

    use std::net::{IpAddr, Ipv4Addr};

    use super::*;

    fn sample_plan() -> TunnelRoutePlan {
        TunnelRoutePlan {
            tun_interface: TUN_INTERFACE_WINDOWS.into(),
            server_ips: vec![IpAddr::V4(Ipv4Addr::new(203, 0, 113, 5))],
            dns_servers: vec![
                IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)),
                IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8)),
            ],
            ipv6: true,
            bypass_cidrs: vec!["10.0.0.0/8".parse().unwrap()],
            managed_services: vec![],
        }
    }

    fn sample_physical() -> PhysicalRoute {
        PhysicalRoute {
            interface: "Ethernet".into(),
            gateway_v4: Some(Ipv4Addr::new(192, 168, 1, 1)),
            gateway_v6: None,
        }
    }

    #[test]
    fn physical_prefers_non_tun_when_tun_already_default() {
        let chosen = crate::route::select_physical_default(
            &[
                crate::route::DefaultRouteCandidate {
                    interface: TUN_INTERFACE_WINDOWS.into(),
                    gateway: None,
                    metric: 1,
                },
                crate::route::DefaultRouteCandidate {
                    interface: "Ethernet".into(),
                    gateway: Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1))),
                    metric: 25,
                },
            ],
            Some(TUN_INTERFACE_WINDOWS),
        )
        .unwrap();
        assert_eq!(chosen.interface, "Ethernet");
        assert_eq!(
            chosen.gateway,
            Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1)))
        );
    }

    #[test]
    fn plan_routes_split_default_and_host() {
        let planned = plan_routes(&sample_plan(), &sample_physical());
        let dests: Vec<String> = planned
            .iter()
            .map(|route| route.destination.to_string())
            .collect();
        assert_eq!(
            dests,
            vec![
                "203.0.113.5/32".to_string(),
                "10.0.0.0/8".to_string(),
                "0.0.0.0/1".to_string(),
                "128.0.0.0/1".to_string(),
                "::/1".to_string(),
                "8000::/1".to_string(),
            ]
        );

        let host = &planned[0];
        assert_eq!(
            host.gateway,
            Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1)))
        );
        assert_eq!(host.interface_alias, "Ethernet");

        let split = &planned[2];
        assert_eq!(split.gateway, None);
        assert_eq!(split.interface_alias, TUN_INTERFACE_WINDOWS);
        assert_eq!(split.metric, 0);
    }

    #[test]
    fn ipv6_disabled_blackholes_map_to_loopback_never_empty_interface() {
        let mut plan = sample_plan();
        plan.ipv6 = false;
        let planned = plan_routes(&plan, &sample_physical());
        let v6: Vec<_> = planned
            .iter()
            .filter(|route| route.destination.addr().is_ipv6())
            .collect();
        assert_eq!(v6.len(), 2);
        for route in v6 {
            assert_eq!(route.interface_alias, WINDOWS_LOOPBACK_ALIAS);
            assert_eq!(route.gateway, None);
        }
        assert!(planned
            .iter()
            .all(|route| !route.interface_alias.is_empty()));
    }

    #[test]
    fn route_without_interface_is_rejected() {
        let entry = RouteEntry {
            destination: "10.0.0.0/8".parse().unwrap(),
            gateway: None,
            interface: None,
            metric: None,
            preexisting: false,
            blackhole: false,
            step: crate::route::RouteStep::Pending,
        };
        assert!(matches!(
            PlannedWindowsRoute::try_from(&entry),
            Err(OsProxyError::InvalidInput(_))
        ));
    }

    struct FailingRunner(OsProxyError);

    impl super::super::command::CommandRunner for FailingRunner {
        fn run(&self, _program: &str, _args: &[&str]) -> Result<String, OsProxyError> {
            Err(self.0.clone())
        }
    }

    #[test]
    fn netsh_restore_classifies_command_failed_stdout_as_gone() {
        use crate::error::CommandFailureKind;
        let gone = FailingRunner(
            OsProxyError::command("netsh", CommandFailureKind::Exited(1), "exited", "")
                .with_stdout("Element not found."),
        );
        restore_netsh_dns(&gone, TUN_INTERFACE_WINDOWS, true).unwrap();
    }

    #[test]
    fn netsh_restore_skips_missing_interface_and_fails_loud_on_spawn() {
        use crate::error::CommandFailureKind;
        let spawn = FailingRunner(OsProxyError::command(
            "netsh",
            CommandFailureKind::Spawn,
            "failed to spawn netsh",
            "",
        ));
        restore_netsh_dns(&spawn, TUN_INTERFACE_WINDOWS, false).unwrap();
        let error = restore_netsh_dns(&spawn, TUN_INTERFACE_WINDOWS, true).unwrap_err();
        assert!(matches!(
            error,
            OsProxyError::Route {
                operation: RouteOperation::Restore,
                ..
            }
        ));
    }

    #[test]
    fn netsh_dns_fallback_argv() {
        let commands = plan_windows_netsh_dns(
            TUN_INTERFACE_WINDOWS,
            &[
                IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)),
                IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8)),
            ],
        );
        assert_eq!(
            commands[0].args,
            vec![
                "interface".to_string(),
                "ip".to_string(),
                "set".to_string(),
                "dns".to_string(),
                format!("name={TUN_INTERFACE_WINDOWS}"),
                "static".to_string(),
                "1.1.1.1".to_string(),
            ]
        );
        assert_eq!(
            commands[1].args,
            vec![
                "interface".to_string(),
                "ip".to_string(),
                "add".to_string(),
                "dns".to_string(),
                format!("name={TUN_INTERFACE_WINDOWS}"),
                "8.8.8.8".to_string(),
                "index=2".to_string(),
            ]
        );
    }
}
