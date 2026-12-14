mod apply;
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux", test))]
mod classify;
mod plan;
#[cfg(test)]
mod tests;

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

pub use self::apply::{
    apply_plan, apply_tunnel_routes, clear_tunnel_snapshot, load_tunnel_snapshot, restore_plan,
    restore_tunnel_snapshot_file, save_tunnel_snapshot,
};

use ipnet::IpNet;
use serde::{Deserialize, Serialize};

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux", test))]
pub(crate) use self::classify::{add_outcome_from_error, delete_outcome_from_error};
#[cfg(target_os = "macos")]
pub(crate) use self::classify::{stderr_already_exists, stderr_not_found};
use self::plan::iface_eq;
pub use self::plan::{
    host_prefix, is_physical_candidate, parse_ip_addr_loose, physical_gateway_for,
    planned_route_entries, select_physical_default, split_default_v4, split_default_v6,
    unix_time_ms, validate_interface_name,
};

use crate::error::OsProxyError;

pub const TUNNEL_SNAPSHOT_VERSION: u32 = 2;
pub const TUNNEL_SNAPSHOT_FILENAME: &str = "tunnel-snapshot.json";

fn snapshot_version() -> u32 {
    TUNNEL_SNAPSHOT_VERSION
}

fn default_snapshot_state() -> TunnelSnapshotState {
    TunnelSnapshotState::Applied
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TunnelSnapshotState {
    Applying,
    #[default]
    Applied,
}

/// Crash-consistency marker of one planned mutation. `Pending` is persisted BEFORE the
/// OS mutation; `Done` after it succeeded (or was found preexisting).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RouteStep {
    Pending,
    #[default]
    Done,
}

/// A route currently installed in the OS for a destination, as seen by `query_route`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExistingRoute {
    pub gateway: Option<IpAddr>,
    pub interface: Option<String>,
    pub blackhole: bool,
}

impl ExistingRoute {
    pub fn describe(&self) -> String {
        if self.blackhole {
            return "blackhole".to_string();
        }
        format!(
            "via {} dev {}",
            self.gateway
                .map_or_else(|| "-".to_string(), |gateway| gateway.to_string()),
            self.interface.as_deref().unwrap_or("-")
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteApplyResult {
    Added,
    Preexisting,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteDeleteResult {
    Deleted,
    AlreadyGone,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct TunnelRoutePlan {
    pub tun_interface: String,
    #[serde(default)]
    pub server_ips: Vec<IpAddr>,
    #[serde(default)]
    pub dns_servers: Vec<IpAddr>,
    #[serde(default)]
    pub ipv6: bool,
    #[serde(default)]
    pub bypass_cidrs: Vec<IpNet>,
    #[serde(default)]
    pub managed_services: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PhysicalRoute {
    pub interface: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gateway_v4: Option<Ipv4Addr>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gateway_v6: Option<Ipv6Addr>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefaultRouteCandidate {
    pub interface: String,
    pub gateway: Option<IpAddr>,
    pub metric: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RouteEntry {
    pub destination: IpNet,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gateway: Option<IpAddr>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interface: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metric: Option<u32>,
    #[serde(default)]
    pub preexisting: bool,
    #[serde(default)]
    pub blackhole: bool,
    #[serde(default)]
    pub step: RouteStep,
}

impl RouteEntry {
    /// True when `existing` is the route we would have installed (same gateway and
    /// interface where this entry specifies them; blackhole-ness must agree).
    pub fn matches_existing(&self, existing: &ExistingRoute) -> bool {
        if self.blackhole != existing.blackhole {
            return false;
        }
        if self.blackhole {
            return true;
        }
        let gateway_ok = self
            .gateway
            .is_none_or(|gateway| existing.gateway == Some(gateway));
        let interface_ok = self.interface.as_deref().is_none_or(|interface| {
            existing
                .interface
                .as_deref()
                .is_some_and(|other| iface_eq(interface, other))
        });
        gateway_ok && interface_ok
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct MacosDnsServiceSnapshot {
    pub name: String,
    #[serde(default)]
    pub servers: Vec<IpAddr>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DnsSnapshot {
    #[default]
    Empty,
    Macos {
        services: Vec<MacosDnsServiceSnapshot>,
    },
    Windows {
        tun_interface: String,
        #[serde(default)]
        servers: Vec<IpAddr>,
        #[serde(default)]
        used_netsh: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        provisioned_addresses: Vec<IpAddr>,
        #[serde(default)]
        leave_dns_unchanged: bool,
    },
    LinuxResolvectl {
        tun_interface: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        provisioned_address: Option<std::net::Ipv4Addr>,
    },
    LinuxResolvConf {
        path: String,
        original: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct TunnelRouteSnapshot {
    #[serde(default = "snapshot_version")]
    pub version: u32,
    pub physical: PhysicalRoute,
    #[serde(default)]
    pub added_routes: Vec<RouteEntry>,
    #[serde(default)]
    pub dns: DnsSnapshot,
    #[serde(default)]
    pub created_at_ms: u64,
    #[serde(default = "default_snapshot_state")]
    pub state: TunnelSnapshotState,
    /// The plan this snapshot was applied for; used to detect a changed plan on reapply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<TunnelRoutePlan>,
}

impl TunnelRouteSnapshot {
    pub fn is_empty(&self) -> bool {
        self.added_routes.iter().all(|entry| entry.preexisting)
            && matches!(self.dns, DnsSnapshot::Empty)
    }
}

pub trait TunnelRouteAdapter: Send + Sync {
    fn physical_default(
        &self,
        exclude_interface: Option<&str>,
    ) -> Result<PhysicalRoute, OsProxyError>;

    fn validate_physical_interface(&self, interface: &str) -> Result<(), OsProxyError> {
        validate_interface_name(interface)
    }

    fn capture_dns(&self, plan: &TunnelRoutePlan) -> Result<DnsSnapshot, OsProxyError> {
        let _ = plan;
        Ok(DnsSnapshot::Empty)
    }

    fn capture_dns_for_physical(
        &self,
        plan: &TunnelRoutePlan,
        physical: &PhysicalRoute,
    ) -> Result<DnsSnapshot, OsProxyError> {
        let _ = physical;
        self.capture_dns(plan)
    }

    /// True when `query_route` inspects the OS routing table rather than using the
    /// default no-op stub.
    fn supports_route_query(&self) -> bool {
        false
    }

    /// Looks up the installed route for `entry.destination` (exact prefix match).
    /// `Ok(None)` means "no such route" (or an adapter that cannot query).
    fn query_route(&self, entry: &RouteEntry) -> Result<Option<ExistingRoute>, OsProxyError> {
        let _ = entry;
        Ok(None)
    }

    fn add_route(&self, entry: &RouteEntry) -> Result<RouteApplyResult, OsProxyError> {
        let _ = entry;
        Err(OsProxyError::UnsupportedPlatform)
    }

    fn delete_route(&self, entry: &RouteEntry) -> Result<RouteDeleteResult, OsProxyError> {
        let _ = entry;
        Ok(RouteDeleteResult::AlreadyGone)
    }

    fn apply_dns(
        &self,
        plan: &TunnelRoutePlan,
        dns: &DnsSnapshot,
    ) -> Result<DnsSnapshot, OsProxyError> {
        let _ = plan;
        Ok(dns.clone())
    }

    fn restore_dns(&self, dns: &DnsSnapshot) -> Result<(), OsProxyError> {
        let _ = dns;
        Ok(())
    }

    fn apply(&self, plan: &TunnelRoutePlan) -> Result<TunnelRouteSnapshot, OsProxyError> {
        crate::route::apply::apply_plan(self, plan, None)
    }

    fn restore(&self, snap: &TunnelRouteSnapshot) -> Result<(), OsProxyError> {
        crate::route::apply::restore_plan(self, snap)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OsCommand {
    pub program: String,
    pub args: Vec<String>,
}

impl OsCommand {
    pub fn new(
        program: impl Into<String>,
        args: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            program: program.into(),
            args: args.into_iter().map(Into::into).collect(),
        }
    }

    pub fn argv(&self) -> Vec<&str> {
        self.args.iter().map(String::as_str).collect()
    }
}

#[derive(Debug, Default)]
#[allow(dead_code)]
pub(crate) struct UnsupportedTunnelRouteAdapter;

impl TunnelRouteAdapter for UnsupportedTunnelRouteAdapter {
    fn physical_default(
        &self,
        _exclude_interface: Option<&str>,
    ) -> Result<PhysicalRoute, OsProxyError> {
        Err(OsProxyError::UnsupportedPlatform)
    }

    fn apply(&self, _plan: &TunnelRoutePlan) -> Result<TunnelRouteSnapshot, OsProxyError> {
        Err(OsProxyError::UnsupportedPlatform)
    }

    fn restore(&self, _snap: &TunnelRouteSnapshot) -> Result<(), OsProxyError> {
        Ok(())
    }
}

/// Linux DNS programming backend. Ignored on macOS/Windows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TunnelDnsBackend {
    /// resolvectl when it answers `--version`, otherwise `/etc/resolv.conf`.
    #[default]
    Auto,
    Resolvectl,
    ResolvConf,
}

impl std::str::FromStr for TunnelDnsBackend {
    type Err = String;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw {
            "auto" => Ok(Self::Auto),
            "resolvectl" => Ok(Self::Resolvectl),
            "resolv-conf" => Ok(Self::ResolvConf),
            other => Err(format!(
                "invalid dns backend {other} (expected resolv-conf|resolvectl|auto)"
            )),
        }
    }
}

/// Builds the platform tunnel route adapter. The DNS backend is chosen by the
/// caller (the service resolves it once at startup); this crate reads no env.
pub fn create_tunnel_route_adapter(dns_backend: TunnelDnsBackend) -> Box<dyn TunnelRouteAdapter> {
    create_platform_tunnel_route_adapter(dns_backend)
}

#[cfg(target_os = "macos")]
fn create_platform_tunnel_route_adapter(
    _dns_backend: TunnelDnsBackend,
) -> Box<dyn TunnelRouteAdapter> {
    Box::new(crate::macos::MacOsTunnelRouteAdapter::new())
}

#[cfg(target_os = "windows")]
fn create_platform_tunnel_route_adapter(
    _dns_backend: TunnelDnsBackend,
) -> Box<dyn TunnelRouteAdapter> {
    Box::new(crate::windows::WindowsTunnelRouteAdapter::new())
}

#[cfg(target_os = "linux")]
fn create_platform_tunnel_route_adapter(
    dns_backend: TunnelDnsBackend,
) -> Box<dyn TunnelRouteAdapter> {
    Box::new(crate::linux::LinuxTunnelRouteAdapter::new().with_backend(dns_backend))
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
fn create_platform_tunnel_route_adapter(
    _dns_backend: TunnelDnsBackend,
) -> Box<dyn TunnelRouteAdapter> {
    Box::new(UnsupportedTunnelRouteAdapter)
}

pub fn default_tunnel_snapshot_path() -> std::path::PathBuf {
    proxy_ipc::paths::product::default_tunnel_snapshot_path()
}
