use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::Arc;

use windows::core::{GUID, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_INVALID_PARAMETER, ERROR_NOT_FOUND, ERROR_OBJECT_ALREADY_EXISTS,
    WIN32_ERROR,
};
use windows::Win32::NetworkManagement::IpHelper::{
    ConvertInterfaceAliasToLuid, ConvertInterfaceLuidToAlias, ConvertInterfaceLuidToGuid,
    CreateIpForwardEntry2, DeleteIpForwardEntry2, FreeInterfaceDnsSettings, FreeMibTable,
    GetBestRoute2, GetInterfaceDnsSettings, GetIpForwardTable2, GetIpInterfaceEntry,
    InitializeIpForwardEntry, InitializeIpInterfaceEntry, SetInterfaceDnsSettings,
    DNS_INTERFACE_SETTINGS, DNS_INTERFACE_SETTINGS_VERSION1, DNS_SETTING_NAMESERVER,
    MIB_IPFORWARD_ROW2, MIB_IPFORWARD_TABLE2, MIB_IPINTERFACE_ROW,
};
use windows::Win32::NetworkManagement::Ndis::{IF_MAX_STRING_SIZE, NET_LUID_LH};
use windows::Win32::Networking::WinSock::{
    ADDRESS_FAMILY, AF_INET, AF_INET6, IN6_ADDR, IN_ADDR, SOCKADDR_IN, SOCKADDR_IN6, SOCKADDR_INET,
};

use crate::error::{OsProxyError, RouteErrorKind, RouteOperation};
use crate::route::{
    add_outcome_from_error, delete_outcome_from_error, select_physical_default,
    DefaultRouteCandidate, DnsSnapshot, ExistingRoute, PhysicalRoute, RouteApplyResult,
    RouteDeleteResult, RouteEntry, TunnelRouteAdapter, TunnelRoutePlan,
};
use crate::windows::command::CommandRunner;
use crate::windows::route::address::{
    install_tun_addresses, plan_tun_addresses, remove_tun_addresses,
};
use crate::windows::route::{
    alias_to_wide, classify_alias_lookup, plan_windows_netsh_dns, restore_netsh_dns, AliasLookup,
    PlannedWindowsRoute, WINDOWS_LOOPBACK_ALIAS,
};
use crate::windows::RealCommandRunner;

const IF_ALIAS_CHARS: usize = IF_MAX_STRING_SIZE as usize + 1;

pub struct WindowsTunnelRouteAdapter {
    runner: Arc<dyn CommandRunner>,
}

impl WindowsTunnelRouteAdapter {
    pub fn new() -> Self {
        Self::with_runner(Arc::new(RealCommandRunner))
    }

    pub fn with_runner(runner: Arc<dyn CommandRunner>) -> Self {
        Self { runner }
    }

    fn apply_dns_inner(&self, plan: &TunnelRoutePlan) -> Result<bool, OsProxyError> {
        if set_tun_dns_settings(&plan.tun_interface, &plan.dns_servers).is_ok() {
            return Ok(false);
        }
        self.set_netsh_dns(&plan.tun_interface, &plan.dns_servers)?;
        Ok(true)
    }

    fn set_netsh_dns(&self, interface: &str, servers: &[IpAddr]) -> Result<(), OsProxyError> {
        if servers.is_empty() {
            return restore_netsh_dns(self.runner.as_ref(), interface, true);
        }
        for command in plan_windows_netsh_dns(interface, servers) {
            self.runner
                .run(&command.program, &command.argv())
                .map_err(|error| OsProxyError::route(RouteOperation::Dns, error.to_string()))?;
        }
        Ok(())
    }

    fn restore_dns_inner(&self, dns: &DnsSnapshot) -> Result<(), OsProxyError> {
        let DnsSnapshot::Windows {
            tun_interface,
            servers,
            used_netsh,
            provisioned_addresses,
            leave_dns_unchanged,
        } = dns
        else {
            return Ok(());
        };

        if !interface_exists(tun_interface)? {
            return Ok(());
        }
        let dns_result = if *leave_dns_unchanged {
            Ok(())
        } else if *used_netsh {
            self.set_netsh_dns(tun_interface, servers)
        } else {
            set_tun_dns_settings(tun_interface, servers)
                .or_else(|_| self.set_netsh_dns(tun_interface, servers))
        };
        let address_result = remove_tun_addresses(tun_interface, provisioned_addresses);
        dns_result.and(address_result)
    }
}

impl Default for WindowsTunnelRouteAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl TunnelRouteAdapter for WindowsTunnelRouteAdapter {
    fn validate_physical_interface(&self, interface: &str) -> Result<(), OsProxyError> {
        // Windows aliases can contain spaces and localized characters. Resolve the
        // alias with the same native API used to apply each route.
        interface_luid(interface).map(|_| ())
    }

    fn physical_default(
        &self,
        exclude_interface: Option<&str>,
    ) -> Result<PhysicalRoute, OsProxyError> {
        let v4_candidates = default_route_candidates(AF_INET)?;
        let chosen = select_physical_default(&v4_candidates, exclude_interface)
            .or_else(|| {
                best_route(IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)))
                    .ok()
                    .and_then(|(interface, gateway)| {
                        if exclude_interface.is_some_and(|tun| interface.eq_ignore_ascii_case(tun))
                        {
                            None
                        } else {
                            Some(DefaultRouteCandidate {
                                interface,
                                gateway,
                                metric: u32::MAX,
                            })
                        }
                    })
            })
            .ok_or_else(|| {
                OsProxyError::route(
                    RouteOperation::PhysicalDefault,
                    "no non-tun IPv4 default route",
                )
            })?;

        let gateway_v6 = default_route_candidates(AF_INET6)
            .ok()
            .and_then(|rows| select_physical_default(&rows, exclude_interface))
            .and_then(|row| match row.gateway {
                Some(IpAddr::V6(addr)) => Some(addr),
                _ => None,
            });

        Ok(PhysicalRoute {
            interface: chosen.interface,
            gateway_v4: match chosen.gateway {
                Some(IpAddr::V4(addr)) => Some(addr),
                _ => None,
            },
            gateway_v6,
        })
    }

    fn query_route(&self, entry: &RouteEntry) -> Result<Option<ExistingRoute>, OsProxyError> {
        let family = family_of(entry.destination.addr());
        for row in read_forward_table(family)? {
            if row.DestinationPrefix.PrefixLength != entry.destination.prefix_len()
                || inet_addr_raw(&row.DestinationPrefix.Prefix) != Some(entry.destination.addr())
            {
                continue;
            }
            let Ok(interface) = luid_alias(&row.InterfaceLuid) else {
                continue;
            };
            let blackhole = interface.eq_ignore_ascii_case(WINDOWS_LOOPBACK_ALIAS);
            return Ok(Some(ExistingRoute {
                gateway: inet_ip(&row.NextHop),
                interface: Some(interface),
                blackhole,
            }));
        }
        Ok(None)
    }

    fn add_route(&self, entry: &RouteEntry) -> Result<RouteApplyResult, OsProxyError> {
        let planned = PlannedWindowsRoute::try_from(entry)?;
        match create_forward_entry(&planned) {
            Ok(()) => Ok(RouteApplyResult::Added),
            Err(error) => add_outcome_from_error(&error),
        }
    }

    fn delete_route(&self, entry: &RouteEntry) -> Result<RouteDeleteResult, OsProxyError> {
        let planned = PlannedWindowsRoute::try_from(entry)?;
        if !interface_exists(&planned.interface_alias)? {
            return Ok(RouteDeleteResult::AlreadyGone);
        }
        match delete_forward_entry(&planned) {
            Ok(()) => Ok(RouteDeleteResult::Deleted),
            Err(error) => delete_outcome_from_error(&error),
        }
    }

    fn capture_dns(&self, plan: &TunnelRoutePlan) -> Result<DnsSnapshot, OsProxyError> {
        let provisioned_addresses = plan_tun_addresses(&plan.tun_interface, plan.ipv6)?;
        if plan.dns_servers.is_empty() && provisioned_addresses.is_empty() {
            return Ok(DnsSnapshot::Empty);
        }
        let leave_dns_unchanged = plan.dns_servers.is_empty();
        let servers = if leave_dns_unchanged {
            Vec::new()
        } else {
            get_tun_dns_settings(&plan.tun_interface)?
        };
        Ok(DnsSnapshot::Windows {
            tun_interface: plan.tun_interface.clone(),
            servers,
            used_netsh: false,
            provisioned_addresses,
            leave_dns_unchanged,
        })
    }

    fn apply_dns(
        &self,
        plan: &TunnelRoutePlan,
        dns: &DnsSnapshot,
    ) -> Result<DnsSnapshot, OsProxyError> {
        let mut applied = dns.clone();
        if let DnsSnapshot::Windows {
            tun_interface,
            provisioned_addresses,
            leave_dns_unchanged,
            used_netsh,
            ..
        } = &mut applied
        {
            install_tun_addresses(tun_interface, provisioned_addresses)?;
            if !*leave_dns_unchanged {
                *used_netsh = self.apply_dns_inner(plan)?;
            }
        }
        Ok(applied)
    }

    fn restore_dns(&self, dns: &DnsSnapshot) -> Result<(), OsProxyError> {
        self.restore_dns_inner(dns)
    }

    fn apply(
        &self,
        plan: &TunnelRoutePlan,
    ) -> Result<crate::route::TunnelRouteSnapshot, OsProxyError> {
        let _luid = interface_luid(&plan.tun_interface)?;
        crate::route::apply_plan(self, plan, None)
    }
}

fn family_of(ip: IpAddr) -> ADDRESS_FAMILY {
    match ip {
        IpAddr::V4(_) => AF_INET,
        IpAddr::V6(_) => AF_INET6,
    }
}

/// Copies the forward table rows and frees the OS table before returning.
fn read_forward_table(family: ADDRESS_FAMILY) -> Result<Vec<MIB_IPFORWARD_ROW2>, OsProxyError> {
    let mut table: *mut MIB_IPFORWARD_TABLE2 = std::ptr::null_mut();
    let status = unsafe { GetIpForwardTable2(family, &mut table) };
    check_win32(
        status,
        RouteOperation::PhysicalDefault,
        "GetIpForwardTable2",
    )?;
    if table.is_null() {
        return Ok(Vec::new());
    }

    // SAFETY: GetIpForwardTable2 returned success and a non-null table. The
    // flexible Table array is NumEntries long. Rows are plain-old-data and are copied
    // out before FreeMibTable.
    let rows = unsafe {
        let table_ref = &*table;
        std::slice::from_raw_parts(table_ref.Table.as_ptr(), table_ref.NumEntries as usize).to_vec()
    };

    // SAFETY: table came from GetIpForwardTable2 and is not used after this call.
    unsafe {
        FreeMibTable(table.cast());
    }
    Ok(rows)
}

/// Default-route candidates ranked like Windows does: route metric + interface metric.
/// Rows are ordered by interface index so a metric tie resolves to the lowest index
/// (`select_physical_default` keeps the first minimum).
fn default_route_candidates(
    family: ADDRESS_FAMILY,
) -> Result<Vec<DefaultRouteCandidate>, OsProxyError> {
    let mut ranked: Vec<(u32, DefaultRouteCandidate)> = Vec::new();
    for row in read_forward_table(family)? {
        if row.DestinationPrefix.PrefixLength != 0 {
            continue;
        }
        let Ok(interface) = luid_alias(&row.InterfaceLuid) else {
            continue;
        };
        ranked.push((
            row.InterfaceIndex,
            DefaultRouteCandidate {
                interface,
                gateway: inet_ip(&row.NextHop),
                metric: row
                    .Metric
                    .saturating_add(interface_metric(family, &row.InterfaceLuid)),
            },
        ));
    }
    ranked.sort_by_key(|(index, _)| *index);
    Ok(ranked.into_iter().map(|(_, candidate)| candidate).collect())
}

fn interface_metric(family: ADDRESS_FAMILY, luid: &NET_LUID_LH) -> u32 {
    let mut row = MIB_IPINTERFACE_ROW::default();
    unsafe { InitializeIpInterfaceEntry(&mut row) };
    row.Family = family;
    row.InterfaceLuid = *luid;
    let status = unsafe { GetIpInterfaceEntry(&mut row) };
    if status.is_ok() {
        row.Metric
    } else {
        0
    }
}

/// `Ok(false)` only when Windows says the alias does not exist; other failures propagate.
fn interface_exists(alias: &str) -> Result<bool, OsProxyError> {
    match interface_luid(alias) {
        Ok(_) => Ok(true),
        Err(error) if error.route_error_kind() == Some(RouteErrorKind::NotFound) => Ok(false),
        Err(error) => Err(error),
    }
}

fn best_route(destination: IpAddr) -> Result<(String, Option<IpAddr>), OsProxyError> {
    let dest = sockaddr_inet(destination);
    let mut row = MIB_IPFORWARD_ROW2::default();
    let mut source = SOCKADDR_INET::default();
    let status = unsafe { GetBestRoute2(None, 0, None, &dest, 0, &mut row, &mut source) };
    check_win32(status, RouteOperation::PhysicalDefault, "GetBestRoute2")?;
    let alias = luid_alias(&row.InterfaceLuid)?;
    Ok((alias, inet_ip(&row.NextHop)))
}

fn create_forward_entry(route: &PlannedWindowsRoute) -> Result<(), OsProxyError> {
    let mut row = MIB_IPFORWARD_ROW2::default();
    unsafe { InitializeIpForwardEntry(&mut row) };
    row.InterfaceLuid = interface_luid(&route.interface_alias)?;
    row.DestinationPrefix.Prefix = sockaddr_inet(route.destination.addr());
    row.DestinationPrefix.PrefixLength = route.destination.prefix_len();
    row.NextHop = sockaddr_inet(
        route
            .gateway
            .unwrap_or_else(|| unspecified(route.destination.addr())),
    );
    row.Metric = route.metric;
    let status = unsafe { CreateIpForwardEntry2(&row) };
    check_win32(status, RouteOperation::Apply, "CreateIpForwardEntry2")
}

fn delete_forward_entry(route: &PlannedWindowsRoute) -> Result<(), OsProxyError> {
    let mut row = MIB_IPFORWARD_ROW2::default();
    unsafe { InitializeIpForwardEntry(&mut row) };
    row.InterfaceLuid = interface_luid(&route.interface_alias)?;
    row.DestinationPrefix.Prefix = sockaddr_inet(route.destination.addr());
    row.DestinationPrefix.PrefixLength = route.destination.prefix_len();
    row.NextHop = sockaddr_inet(
        route
            .gateway
            .unwrap_or_else(|| unspecified(route.destination.addr())),
    );
    let status = unsafe { DeleteIpForwardEntry2(&row) };
    check_win32(status, RouteOperation::Restore, "DeleteIpForwardEntry2")
}

fn tun_interface_guid(alias: &str) -> Result<GUID, OsProxyError> {
    let luid = interface_luid(alias)?;
    let mut guid = GUID::default();
    let status = unsafe { ConvertInterfaceLuidToGuid(&luid, &mut guid) };
    check_win32(status, RouteOperation::Dns, "ConvertInterfaceLuidToGuid")?;
    Ok(guid)
}

fn get_tun_dns_settings(alias: &str) -> Result<Vec<IpAddr>, OsProxyError> {
    let guid = tun_interface_guid(alias)?;
    let mut settings = DNS_INTERFACE_SETTINGS {
        Version: DNS_INTERFACE_SETTINGS_VERSION1,
        ..Default::default()
    };
    let status = unsafe { GetInterfaceDnsSettings(guid, &mut settings) };
    if matches!(status, ERROR_NOT_FOUND | ERROR_FILE_NOT_FOUND) {
        return Ok(Vec::new());
    }
    check_win32(status, RouteOperation::Dns, "GetInterfaceDnsSettings")?;
    // The returned string is valid until FreeInterfaceDnsSettings releases it.
    let nameservers = unsafe {
        let nameservers = if settings.NameServer.is_null() {
            Ok(String::new())
        } else {
            settings.NameServer.to_string()
        };
        FreeInterfaceDnsSettings(&mut settings);
        nameservers
    }
    .map_err(|error| OsProxyError::route(RouteOperation::Dns, error.to_string()))?;

    nameservers
        .split([',', ' ', '\t'])
        .filter(|server| !server.is_empty())
        .map(|server| {
            server.parse().map_err(|error: std::net::AddrParseError| {
                OsProxyError::route(RouteOperation::Dns, error.to_string())
            })
        })
        .collect()
}

fn set_tun_dns_settings(alias: &str, servers: &[IpAddr]) -> Result<(), OsProxyError> {
    let guid = tun_interface_guid(alias)?;
    let joined = servers
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let mut wide: Vec<u16> = joined.encode_utf16().collect();
    wide.push(0);

    let settings = DNS_INTERFACE_SETTINGS {
        Version: DNS_INTERFACE_SETTINGS_VERSION1,
        Flags: u64::from(DNS_SETTING_NAMESERVER),
        NameServer: if servers.is_empty() {
            PWSTR::null()
        } else {
            PWSTR(wide.as_mut_ptr())
        },
        ..Default::default()
    };

    let status = unsafe { SetInterfaceDnsSettings(guid, &settings) };
    check_win32(status, RouteOperation::Dns, "SetInterfaceDnsSettings")
}

/// Whether an adapter with this alias exists; any status the decision cannot classify
/// counts as "not up yet" and is logged.
pub fn interface_alias_exists(alias: &str) -> bool {
    let wide = alias_to_wide(alias);
    let mut luid = NET_LUID_LH::default();
    let status = unsafe { ConvertInterfaceAliasToLuid(PCWSTR(wide.as_ptr()), &mut luid) };
    match classify_alias_lookup(status.0) {
        AliasLookup::Exists => true,
        AliasLookup::Missing => false,
        AliasLookup::Failed(code) => {
            tracing::warn!(
                code,
                "ConvertInterfaceAliasToLuid failed; treating tun as absent"
            );
            false
        }
    }
}

pub(super) fn interface_luid(alias: &str) -> Result<NET_LUID_LH, OsProxyError> {
    let wide = alias_to_wide(alias);
    let mut luid = NET_LUID_LH::default();
    let status = unsafe { ConvertInterfaceAliasToLuid(PCWSTR(wide.as_ptr()), &mut luid) };
    // An unknown alias is reported as ERROR_INVALID_PARAMETER by this API.
    if status == ERROR_INVALID_PARAMETER {
        return Err(OsProxyError::route_kind(
            RouteOperation::Parse,
            RouteErrorKind::NotFound,
            format!("ConvertInterfaceAliasToLuid: no interface named {alias:?}"),
        ));
    }
    check_win32(status, RouteOperation::Parse, "ConvertInterfaceAliasToLuid")?;
    Ok(luid)
}

fn luid_alias(luid: &NET_LUID_LH) -> Result<String, OsProxyError> {
    let mut alias = vec![0u16; IF_ALIAS_CHARS];
    let status = unsafe { ConvertInterfaceLuidToAlias(luid, &mut alias) };
    check_win32(status, RouteOperation::Parse, "ConvertInterfaceLuidToAlias")?;
    let end = alias
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(alias.len());
    String::from_utf16(&alias[..end]).map_err(|error| {
        OsProxyError::route(
            RouteOperation::Parse,
            format!("interface alias is not utf-16: {error}"),
        )
    })
}

pub(super) fn sockaddr_inet(ip: IpAddr) -> SOCKADDR_INET {
    match ip {
        IpAddr::V4(addr) => SOCKADDR_INET {
            Ipv4: SOCKADDR_IN {
                sin_family: AF_INET,
                sin_port: 0,
                sin_addr: IN_ADDR {
                    S_un: windows::Win32::Networking::WinSock::IN_ADDR_0 {
                        S_addr: u32::from(addr).to_be(),
                    },
                },
                sin_zero: [0; 8],
            },
        },
        IpAddr::V6(addr) => SOCKADDR_INET {
            Ipv6: SOCKADDR_IN6 {
                sin6_family: AF_INET6,
                sin6_port: 0,
                sin6_flowinfo: 0,
                sin6_addr: IN6_ADDR {
                    u: windows::Win32::Networking::WinSock::IN6_ADDR_0 {
                        Byte: addr.octets(),
                    },
                },
                Anonymous: windows::Win32::Networking::WinSock::SOCKADDR_IN6_0 { sin6_scope_id: 0 },
            },
        },
    }
}

/// Next hop / gateway view: the unspecified address means "on-link" → `None`.
fn inet_ip(addr: &SOCKADDR_INET) -> Option<IpAddr> {
    inet_addr_raw(addr).filter(|ip| !ip.is_unspecified())
}

/// Address as stored, including the unspecified address (a valid destination prefix).
pub(super) fn inet_addr_raw(addr: &SOCKADDR_INET) -> Option<IpAddr> {
    unsafe {
        match addr.si_family {
            AF_INET => {
                let octets = addr.Ipv4.sin_addr.S_un.S_addr.to_be().to_be_bytes();
                Some(IpAddr::V4(Ipv4Addr::new(
                    octets[0], octets[1], octets[2], octets[3],
                )))
            }
            AF_INET6 => Some(IpAddr::V6(Ipv6Addr::from(addr.Ipv6.sin6_addr.u.Byte))),
            _ => None,
        }
    }
}

fn unspecified(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(_) => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        IpAddr::V6(_) => IpAddr::V6(Ipv6Addr::UNSPECIFIED),
    }
}

pub(super) fn check_win32(
    status: WIN32_ERROR,
    operation: RouteOperation,
    api: &str,
) -> Result<(), OsProxyError> {
    if status.is_ok() {
        Ok(())
    } else if status == ERROR_OBJECT_ALREADY_EXISTS {
        Err(OsProxyError::route_kind(
            operation,
            RouteErrorKind::AlreadyExists,
            format!("{api} failed: {status:?}"),
        ))
    } else if status == ERROR_NOT_FOUND || status == ERROR_FILE_NOT_FOUND {
        Err(OsProxyError::route_kind(
            operation,
            RouteErrorKind::NotFound,
            format!("{api} failed: {status:?}"),
        ))
    } else {
        Err(OsProxyError::route(
            operation,
            format!("{api} failed: {status:?}"),
        ))
    }
}
