use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Deserialize;

use crate::error::{OsProxyError, RouteErrorKind, RouteOperation};
use crate::route::{
    add_outcome_from_error, delete_outcome_from_error, parse_ip_addr_loose, planned_route_entries,
    select_physical_default, DefaultRouteCandidate, DnsSnapshot, ExistingRoute, OsCommand,
    PhysicalRoute, RouteApplyResult, RouteDeleteResult, RouteEntry, TunnelRouteAdapter,
    TunnelRoutePlan,
};

use super::command::CommandRunner;
use super::RealCommandRunner;

const IP: &str = "ip";
const RESOLVECTL: &str = "resolvectl";
// A host-only documentation address gives resolved a routable TUN scope.
const RESOLVECTL_TUN_ADDRESS: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 254);

pub use crate::route::TunnelDnsBackend as LinuxDnsBackend;

pub struct LinuxTunnelRouteAdapter {
    runner: Arc<dyn CommandRunner>,
    resolv_conf_path: PathBuf,
    dns_backend: LinuxDnsBackend,
    /// Production: resolv.conf must canonicalize under /etc|/run and be root-owned.
    enforce_system_paths: bool,
}

impl LinuxTunnelRouteAdapter {
    pub fn new() -> Self {
        Self::with_runner(Arc::new(RealCommandRunner))
    }

    pub fn with_runner(runner: Arc<dyn CommandRunner>) -> Self {
        Self {
            runner,
            resolv_conf_path: PathBuf::from("/etc/resolv.conf"),
            dns_backend: LinuxDnsBackend::Auto,
            enforce_system_paths: true,
        }
    }

    /// Explicit DNS backend (production keeps `Auto`; the e2e harness pins `ResolvConf`
    /// so the host's systemd-resolved is never touched).
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn with_backend(mut self, dns_backend: LinuxDnsBackend) -> Self {
        self.dns_backend = dns_backend;
        self
    }

    #[cfg(test)]
    pub fn with_dns_backend(
        runner: Arc<dyn CommandRunner>,
        resolv_conf_path: PathBuf,
        dns_backend: LinuxDnsBackend,
    ) -> Self {
        Self {
            runner,
            resolv_conf_path,
            dns_backend,
            enforce_system_paths: false,
        }
    }

    fn run(&self, command: &OsCommand) -> Result<String, OsProxyError> {
        self.runner.run(&command.program, &command.argv())
    }

    fn run_dns(&self, command: &OsCommand) -> Result<(), OsProxyError> {
        match self.run(command) {
            Ok(_) => Ok(()),
            Err(error) => match add_outcome_from_error(&error) {
                Ok(RouteApplyResult::Preexisting | RouteApplyResult::Added) => Ok(()),
                Err(error) => Err(error),
            },
        }
    }

    fn resolve_dns_backend(&self) -> LinuxDnsBackend {
        match self.dns_backend {
            LinuxDnsBackend::Auto if self.run(&OsCommand::new(RESOLVECTL, ["status"])).is_ok() => {
                LinuxDnsBackend::Resolvectl
            }
            LinuxDnsBackend::Auto => LinuxDnsBackend::ResolvConf,
            other => other,
        }
    }

    fn global_ipv4_addresses(&self) -> Result<Vec<IpInterfaceAddresses>, OsProxyError> {
        let output = self.run(&OsCommand::new(
            IP,
            ["-j", "-4", "address", "show", "scope", "global"],
        ))?;
        serde_json::from_str(&output)
            .map_err(|error| dns_error(format!("cannot parse interface addresses: {error}")))
    }

    fn plan_resolved_address(&self, tun: &str) -> Result<Option<Ipv4Addr>, OsProxyError> {
        let interfaces = self.global_ipv4_addresses()?;
        if interfaces
            .iter()
            .any(|interface| interface.ifname == tun && !interface.addr_info.is_empty())
        {
            return Ok(None);
        }
        if interfaces.iter().any(|interface| {
            interface
                .addr_info
                .iter()
                .any(|address| address.local == RESOLVECTL_TUN_ADDRESS)
        }) {
            return Err(dns_error(format!(
                "the TUN DNS address {RESOLVECTL_TUN_ADDRESS} is already in use"
            )));
        }
        Ok(Some(RESOLVECTL_TUN_ADDRESS))
    }

    fn capture_dns(&self, plan: &TunnelRoutePlan) -> Result<DnsSnapshot, OsProxyError> {
        if plan.dns_servers.is_empty() {
            return Ok(DnsSnapshot::Empty);
        }
        match self.resolve_dns_backend() {
            LinuxDnsBackend::Auto => unreachable!("resolved above"),
            LinuxDnsBackend::Resolvectl => Ok(DnsSnapshot::LinuxResolvectl {
                tun_interface: plan.tun_interface.clone(),
                provisioned_address: self.plan_resolved_address(&plan.tun_interface)?,
            }),
            LinuxDnsBackend::ResolvConf => Ok(DnsSnapshot::LinuxResolvConf {
                path: self.resolv_conf_path.display().to_string(),
                original: read_resolv_conf(&self.resolv_conf_path, self.enforce_system_paths)?,
            }),
        }
    }

    fn apply_dns(
        &self,
        plan: &TunnelRoutePlan,
        snapshot: &DnsSnapshot,
    ) -> Result<(), OsProxyError> {
        if plan.dns_servers.is_empty() {
            return Ok(());
        }
        match snapshot {
            DnsSnapshot::LinuxResolvectl {
                tun_interface,
                provisioned_address,
            } => {
                if let Some(address) = provisioned_address {
                    self.run(&OsCommand::new(
                        IP,
                        [
                            "address",
                            "add",
                            &format!("{address}/32"),
                            "dev",
                            tun_interface,
                            "noprefixroute",
                        ],
                    ))?;
                }
                for command in
                    plan_linux_resolvectl_apply_commands(tun_interface, &plan.dns_servers)
                {
                    self.run_dns(&command)?;
                }
                Ok(())
            }
            DnsSnapshot::LinuxResolvConf { .. } => write_resolv_conf(
                &self.resolv_conf_path,
                &plan.dns_servers,
                self.enforce_system_paths,
            ),
            DnsSnapshot::Empty | DnsSnapshot::Macos { .. } | DnsSnapshot::Windows { .. } => Ok(()),
        }
    }

    fn restore_captured_dns(&self, dns: &DnsSnapshot) -> Result<(), OsProxyError> {
        match dns {
            DnsSnapshot::LinuxResolvectl {
                tun_interface,
                provisioned_address,
            } => {
                let revert_dns = match self.run(&OsCommand::new(
                    RESOLVECTL,
                    ["revert", tun_interface.as_str()],
                )) {
                    Ok(_) => Ok(()),
                    Err(error) => delete_outcome_from_error(&error).map(|_| ()),
                };
                if let Some(address) = provisioned_address {
                    let remove_address = self.remove_resolved_address(tun_interface, *address);
                    revert_dns.and(remove_address)
                } else {
                    revert_dns
                }
            }
            DnsSnapshot::LinuxResolvConf { original, .. } => write_resolv_conf_restored(
                &self.resolv_conf_path,
                original,
                self.enforce_system_paths,
            ),
            DnsSnapshot::Empty | DnsSnapshot::Macos { .. } | DnsSnapshot::Windows { .. } => Ok(()),
        }
    }

    fn remove_resolved_address(&self, tun: &str, address: Ipv4Addr) -> Result<(), OsProxyError> {
        let present = self.global_ipv4_addresses()?.iter().any(|interface| {
            interface.ifname == tun && interface.addr_info.iter().any(|info| info.local == address)
        });
        if !present {
            return Ok(());
        }
        match self.run(&OsCommand::new(
            IP,
            ["address", "delete", &format!("{address}/32"), "dev", tun],
        )) {
            Ok(_) => Ok(()),
            Err(error) => delete_outcome_from_error(&error).map(|_| ()),
        }
    }
}

#[derive(Deserialize)]
struct IpInterfaceAddresses {
    ifname: String,
    addr_info: Vec<IpInterfaceAddress>,
}

#[derive(Deserialize)]
struct IpInterfaceAddress {
    local: Ipv4Addr,
}

impl Default for LinuxTunnelRouteAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl TunnelRouteAdapter for LinuxTunnelRouteAdapter {
    fn physical_default(
        &self,
        exclude_interface: Option<&str>,
    ) -> Result<PhysicalRoute, OsProxyError> {
        let v4 = self
            .run(&OsCommand::new(IP, ["-j", "route", "show", "default"]))
            .map_err(|error| {
                OsProxyError::route(RouteOperation::PhysicalDefault, error.to_string())
            })?;
        let chosen =
            select_physical_default(&parse_ip_route_candidates(&v4, false)?, exclude_interface)
                .ok_or_else(|| {
                    OsProxyError::route(
                        RouteOperation::PhysicalDefault,
                        "ip route show default had no non-tun device",
                    )
                })?;

        let gateway_v6 = self
            .run(&OsCommand::new(
                IP,
                ["-j", "-6", "route", "show", "default"],
            ))
            .ok()
            .and_then(|output| parse_ip_route_candidates(&output, true).ok())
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

    fn capture_dns(&self, plan: &TunnelRoutePlan) -> Result<DnsSnapshot, OsProxyError> {
        LinuxTunnelRouteAdapter::capture_dns(self, plan)
    }

    fn query_route(&self, entry: &RouteEntry) -> Result<Option<ExistingRoute>, OsProxyError> {
        let output = self.run(&linux_show_exact(entry))?;
        parse_ip_route_exact(&output)
    }

    fn add_route(&self, entry: &RouteEntry) -> Result<RouteApplyResult, OsProxyError> {
        match self.run(&linux_add_entry(entry)) {
            Ok(_) => Ok(RouteApplyResult::Added),
            Err(error) => add_outcome_from_error(&error),
        }
    }

    fn delete_route(&self, entry: &RouteEntry) -> Result<RouteDeleteResult, OsProxyError> {
        match self.run(&linux_delete_entry(entry)) {
            Ok(_) => Ok(RouteDeleteResult::Deleted),
            Err(error) => delete_outcome_from_error(&error),
        }
    }

    fn apply_dns(
        &self,
        plan: &TunnelRoutePlan,
        dns: &DnsSnapshot,
    ) -> Result<DnsSnapshot, OsProxyError> {
        LinuxTunnelRouteAdapter::apply_dns(self, plan, dns)?;
        Ok(dns.clone())
    }

    fn restore_dns(&self, dns: &DnsSnapshot) -> Result<(), OsProxyError> {
        self.restore_captured_dns(dns)
    }
}

#[derive(Debug, Deserialize)]
struct IpRouteJson {
    #[serde(default)]
    gateway: Option<String>,
    #[serde(default)]
    dev: Option<String>,
    #[serde(default)]
    metric: Option<u32>,
    #[serde(default, rename = "type")]
    kind: Option<String>,
}

#[cfg(test)]
pub fn parse_ip_route_json(
    output: &str,
    ipv6: bool,
) -> Result<(Option<IpAddr>, Option<String>), OsProxyError> {
    let chosen = parse_ip_route_candidates(output, ipv6)?.into_iter().next();
    Ok(match chosen {
        Some(row) => (row.gateway, Some(row.interface)),
        None => (None, None),
    })
}

fn linux_show_exact(entry: &RouteEntry) -> OsCommand {
    let mut args = vec!["-j".to_string()];
    if entry.destination.addr().is_ipv6() {
        args.push("-6".to_string());
    }
    args.extend(["route", "show", "exact"].map(String::from));
    args.push(entry.destination.to_string());
    OsCommand::new(IP, args)
}

/// First row of `ip -j route show exact <dest>`; empty output / `[]` means no such route.
pub fn parse_ip_route_exact(output: &str) -> Result<Option<ExistingRoute>, OsProxyError> {
    if output.trim().is_empty() {
        return Ok(None);
    }
    let rows: Vec<IpRouteJson> = serde_json::from_str(output).map_err(|error| {
        OsProxyError::route_kind(
            RouteOperation::Parse,
            RouteErrorKind::Parse,
            format!("ip -j route show exact: {error}"),
        )
    })?;
    let Some(row) = rows.into_iter().next() else {
        return Ok(None);
    };
    let gateway = row
        .gateway
        .as_deref()
        .map(parse_ip_addr_loose)
        .transpose()?;
    Ok(Some(ExistingRoute {
        gateway,
        interface: row.dev,
        blackhole: matches!(
            row.kind.as_deref(),
            Some("blackhole" | "unreachable" | "prohibit")
        ),
    }))
}

pub fn parse_ip_route_candidates(
    output: &str,
    ipv6: bool,
) -> Result<Vec<DefaultRouteCandidate>, OsProxyError> {
    let rows: Vec<IpRouteJson> = serde_json::from_str(output).map_err(|error| {
        OsProxyError::route_kind(
            RouteOperation::Parse,
            RouteErrorKind::Parse,
            format!("ip -j route show default: {error}"),
        )
    })?;
    let mut candidates = Vec::new();
    for row in rows {
        let gateway = match row.gateway.as_deref() {
            Some(value) => {
                let parsed = parse_ip_addr_loose(value)?;
                if ipv6 && parsed.is_ipv4() {
                    None
                } else {
                    Some(parsed)
                }
            }
            None => None,
        };
        if let Some(dev) = row.dev {
            candidates.push(DefaultRouteCandidate {
                interface: dev,
                gateway,
                metric: row.metric.unwrap_or(0),
            });
        }
    }
    Ok(candidates)
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn plan_linux_apply_commands(
    plan: &TunnelRoutePlan,
    physical: &PhysicalRoute,
) -> Vec<OsCommand> {
    planned_route_entries(plan, physical)
        .iter()
        .map(linux_add_entry)
        .collect()
}

#[allow(dead_code)]
pub fn plan_linux_restore_commands(entries: &[RouteEntry]) -> Vec<OsCommand> {
    entries.iter().rev().map(linux_delete_entry).collect()
}

pub fn plan_linux_resolvectl_apply_commands(
    tun_interface: &str,
    dns_servers: &[IpAddr],
) -> Vec<OsCommand> {
    let mut dns_args = vec!["dns".to_string(), tun_interface.to_string()];
    dns_args.extend(dns_servers.iter().map(ToString::to_string));
    vec![
        OsCommand::new(RESOLVECTL, dns_args),
        OsCommand::new(RESOLVECTL, ["domain", tun_interface, "~."]),
        OsCommand::new(RESOLVECTL, ["default-route", tun_interface, "true"]),
    ]
}

fn linux_add_entry(entry: &RouteEntry) -> OsCommand {
    let ipv6 = entry.destination.addr().is_ipv6();
    let mut args = Vec::new();
    if ipv6 {
        args.push("-6".to_string());
    }
    args.extend(["route".to_string(), "add".to_string()]);
    if entry.blackhole {
        args.push("blackhole".to_string());
        args.push(entry.destination.to_string());
        return OsCommand::new(IP, args);
    }
    args.push(entry.destination.to_string());
    if let Some(gateway) = entry.gateway {
        args.push("via".to_string());
        args.push(gateway.to_string());
    }
    if let Some(interface) = &entry.interface {
        args.push("dev".to_string());
        args.push(interface.clone());
    }
    OsCommand::new(IP, args)
}

fn linux_delete_entry(entry: &RouteEntry) -> OsCommand {
    let ipv6 = entry.destination.addr().is_ipv6();
    let mut args = Vec::new();
    if ipv6 {
        args.push("-6".to_string());
    }
    args.extend(["route".to_string(), "delete".to_string()]);
    if entry.blackhole {
        args.push("blackhole".to_string());
        args.push(entry.destination.to_string());
        return OsCommand::new(IP, args);
    }
    args.push(entry.destination.to_string());
    if let Some(gateway) = entry.gateway {
        args.push("via".to_string());
        args.push(gateway.to_string());
    }
    if let Some(interface) = &entry.interface {
        args.push("dev".to_string());
        args.push(interface.clone());
    }
    OsCommand::new(IP, args)
}

fn read_resolv_conf(path: &Path, enforce: bool) -> Result<String, OsProxyError> {
    let target = resolve_resolv_target(path, enforce)?;
    match std::fs::read_to_string(target) {
        Ok(contents) => Ok(contents),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(OsProxyError::route(
            RouteOperation::Dns,
            format!("failed to read {}: {error}", path.display()),
        )),
    }
}

fn write_resolv_conf(path: &Path, servers: &[IpAddr], enforce: bool) -> Result<(), OsProxyError> {
    let mut body = String::from("# fracture tunnel dns\n");
    for server in servers {
        body.push_str("nameserver ");
        body.push_str(&server.to_string());
        body.push('\n');
    }
    write_resolv_bytes(path, body.as_bytes(), enforce)
}

fn write_resolv_conf_restored(
    path: &Path,
    original: &str,
    enforce: bool,
) -> Result<(), OsProxyError> {
    write_resolv_bytes(path, original.as_bytes(), enforce)
}

fn dns_error(detail: String) -> OsProxyError {
    OsProxyError::route(RouteOperation::Dns, detail)
}

/// Canonical write target. When `enforce`, the canonical path must live under /etc or
/// /run and (the file, or its directory when the file is missing) must be root-owned.
fn resolve_resolv_target(path: &Path, enforce: bool) -> Result<PathBuf, OsProxyError> {
    let target = match std::fs::canonicalize(path) {
        Ok(target) => target,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if path.is_symlink() {
                return Err(dns_error(format!(
                    "resolver symlink {} has no target",
                    path.display()
                )));
            }
            let parent = path
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .ok_or_else(|| dns_error(format!("{} has no parent", path.display())))?;
            let name = path
                .file_name()
                .ok_or_else(|| dns_error(format!("{} has no file name", path.display())))?;
            std::fs::canonicalize(parent)
                .map_err(|error| {
                    dns_error(format!("cannot resolve {}: {error}", parent.display()))
                })?
                .join(name)
        }
        Err(error) => {
            return Err(dns_error(format!(
                "cannot resolve {}: {error}",
                path.display()
            )));
        }
    };
    if !enforce {
        return Ok(target);
    }
    if !(target.starts_with("/etc") || target.starts_with("/run")) {
        return Err(dns_error(format!(
            "refusing resolv.conf target {} (outside /run|/etc)",
            target.display()
        )));
    }
    let owner_probe = if target.exists() {
        target.clone()
    } else {
        target
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| target.clone())
    };
    require_root_owned(&owner_probe)?;
    Ok(target)
}

#[cfg(unix)]
fn require_root_owned(path: &Path) -> Result<(), OsProxyError> {
    use std::os::unix::fs::MetadataExt;
    let metadata = std::fs::metadata(path)
        .map_err(|error| dns_error(format!("cannot stat {}: {error}", path.display())))?;
    if metadata.uid() == 0 {
        Ok(())
    } else {
        Err(dns_error(format!(
            "refusing resolv.conf target {} (not root-owned, uid {})",
            path.display(),
            metadata.uid()
        )))
    }
}

#[cfg(not(unix))]
fn require_root_owned(_path: &Path) -> Result<(), OsProxyError> {
    Ok(())
}

/// Atomic replace on the canonical target: tmp file in the same directory + rename.
fn write_resolv_bytes(path: &Path, bytes: &[u8], enforce: bool) -> Result<(), OsProxyError> {
    use std::io::Write;

    let target = resolve_resolv_target(path, enforce)?;
    let dir = target
        .parent()
        .ok_or_else(|| dns_error(format!("{} has no parent", target.display())))?;
    let write_err =
        |error: std::io::Error| dns_error(format!("failed to write {}: {error}", target.display()));

    let mut tmp = tempfile::Builder::new()
        .prefix(".fracture-resolv.")
        .tempfile_in(dir)
        .map_err(write_err)?;
    tmp.write_all(bytes).map_err(write_err)?;
    tmp.as_file().sync_all().map_err(write_err)?;
    match std::fs::metadata(&target) {
        Ok(metadata) => tmp
            .as_file()
            .set_permissions(metadata.permissions())
            .map_err(write_err)?,
        Err(_) => set_default_resolv_mode(tmp.path()).map_err(write_err)?,
    }
    match tmp.persist(&target) {
        Ok(_) => Ok(()),
        // A mount point cannot be replaced by rename. The temporary file
        // remains owned by the persist error and is removed when dropped.
        Err(failure) if failure.error.raw_os_error() == Some(LINUX_EBUSY) => {
            write_in_place(&target, bytes).map_err(write_err)
        }
        Err(failure) => Err(write_err(failure.error)),
    }
}

/// errno EBUSY on Linux (this module only runs there).
const LINUX_EBUSY: i32 = 16;

fn write_in_place(target: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;

    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(target)?;
    file.write_all(bytes)?;
    file.sync_all()
}

#[cfg(unix)]
fn set_default_resolv_mode(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644))
}

#[cfg(not(unix))]
fn set_default_resolv_mode(_path: &Path) -> std::io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::{HashSet, VecDeque};
    use std::net::Ipv4Addr;
    use std::sync::Mutex;

    use super::*;
    use crate::route::unix_time_ms;

    #[cfg(unix)]
    #[test]
    fn write_in_place_replaces_content_and_keeps_inode() {
        use std::os::unix::fs::MetadataExt;

        let path =
            std::env::temp_dir().join(format!("fracture-inplace-{}.conf", std::process::id()));
        std::fs::write(&path, "nameserver 9.9.9.9\nsearch example\n").unwrap();
        let inode = std::fs::metadata(&path).unwrap().ino();
        write_in_place(&path, b"nameserver 1.1.1.1\n").unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "nameserver 1.1.1.1\n"
        );
        assert_eq!(std::fs::metadata(&path).unwrap().ino(), inode);
        std::fs::remove_file(&path).unwrap();
    }

    const DEFAULT_JSON: &str = r#"[{"dst":"default","gateway":"192.168.1.1","dev":"eth0"}]"#;

    struct MockRunner {
        calls: Mutex<Vec<OsCommand>>,
        responses: Mutex<VecDeque<Result<String, OsProxyError>>>,
    }

    impl MockRunner {
        fn new(responses: Vec<Result<String, OsProxyError>>) -> Arc<Self> {
            Arc::new(Self {
                calls: Mutex::new(Vec::new()),
                responses: Mutex::new(responses.into()),
            })
        }

        fn calls(&self) -> Vec<OsCommand> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl CommandRunner for MockRunner {
        fn run(&self, program: &str, args: &[&str]) -> Result<String, OsProxyError> {
            self.calls
                .lock()
                .unwrap()
                .push(OsCommand::new(program, args.iter().copied()));
            self.responses
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| Ok(String::new()))
        }
    }

    struct StatefulRunner {
        routes: Mutex<HashSet<String>>,
        resolvectl: Mutex<Vec<String>>,
    }

    impl StatefulRunner {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                routes: Mutex::new(HashSet::new()),
                resolvectl: Mutex::new(Vec::new()),
            })
        }
    }

    impl CommandRunner for StatefulRunner {
        fn run(&self, program: &str, args: &[&str]) -> Result<String, OsProxyError> {
            if program == IP && args.windows(3).any(|w| w == ["route", "show", "default"]) {
                return Ok(DEFAULT_JSON.into());
            }
            if program == IP && args == ["-j", "-4", "address", "show", "scope", "global"] {
                return Ok("[]".into());
            }
            if program == IP && args.contains(&"add") {
                let dest = args
                    .iter()
                    .skip_while(|arg| **arg != "add" && **arg != "blackhole")
                    .nth(1)
                    .unwrap_or(&"");
                self.routes.lock().unwrap().insert((*dest).to_string());
                return Ok(String::new());
            }
            if program == IP && args.contains(&"delete") {
                let dest = args
                    .iter()
                    .skip_while(|arg| **arg != "delete")
                    .nth(1)
                    .unwrap_or(&"");
                self.routes.lock().unwrap().remove(*dest);
                return Ok(String::new());
            }
            if program == RESOLVECTL {
                self.resolvectl.lock().unwrap().push(args.join(" "));
                return Ok("systemd-resolved 255".into());
            }
            Ok(String::new())
        }
    }

    fn sample_plan() -> TunnelRoutePlan {
        TunnelRoutePlan {
            tun_interface: "tun0".into(),
            server_ips: vec![IpAddr::V4(Ipv4Addr::new(203, 0, 113, 5))],
            dns_servers: vec![IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1))],
            ipv6: true,
            bypass_cidrs: vec!["10.0.0.0/8".parse().unwrap()],
            managed_services: vec![],
        }
    }

    fn sample_physical() -> PhysicalRoute {
        PhysicalRoute {
            interface: "eth0".into(),
            gateway_v4: Some(Ipv4Addr::new(192, 168, 1, 1)),
            gateway_v6: None,
        }
    }

    #[test]
    fn parse_ip_json_default() {
        let (gateway, dev) = parse_ip_route_json(DEFAULT_JSON, false).unwrap();
        assert_eq!(gateway, Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1))));
        assert_eq!(dev.as_deref(), Some("eth0"));
    }

    #[test]
    fn parse_ip_json_skips_tun_lowest_metric() {
        let json = r#"[{"dst":"default","gateway":"10.0.0.1","dev":"tun0","metric":50},{"dst":"default","gateway":"192.168.1.1","dev":"eth0","metric":100}]"#;
        let chosen = select_physical_default(
            &parse_ip_route_candidates(json, false).unwrap(),
            Some("tun0"),
        )
        .unwrap();
        assert_eq!(chosen.interface, "eth0");
        assert_eq!(
            chosen.gateway,
            Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1)))
        );
    }

    #[test]
    fn apply_argv_golden() {
        let argv: Vec<Vec<String>> = plan_linux_apply_commands(&sample_plan(), &sample_physical())
            .into_iter()
            .map(|cmd| cmd.args)
            .collect();
        assert_eq!(
            argv,
            vec![
                vec![
                    "route".to_string(),
                    "add".to_string(),
                    "203.0.113.5/32".to_string(),
                    "via".to_string(),
                    "192.168.1.1".to_string(),
                    "dev".to_string(),
                    "eth0".to_string(),
                ],
                vec![
                    "route".to_string(),
                    "add".to_string(),
                    "10.0.0.0/8".to_string(),
                    "via".to_string(),
                    "192.168.1.1".to_string(),
                    "dev".to_string(),
                    "eth0".to_string(),
                ],
                vec![
                    "route".to_string(),
                    "add".to_string(),
                    "0.0.0.0/1".to_string(),
                    "dev".to_string(),
                    "tun0".to_string(),
                ],
                vec![
                    "route".to_string(),
                    "add".to_string(),
                    "128.0.0.0/1".to_string(),
                    "dev".to_string(),
                    "tun0".to_string(),
                ],
                vec![
                    "-6".to_string(),
                    "route".to_string(),
                    "add".to_string(),
                    "::/1".to_string(),
                    "dev".to_string(),
                    "tun0".to_string(),
                ],
                vec![
                    "-6".to_string(),
                    "route".to_string(),
                    "add".to_string(),
                    "8000::/1".to_string(),
                    "dev".to_string(),
                    "tun0".to_string(),
                ],
            ]
        );

        let dns =
            plan_linux_resolvectl_apply_commands("tun0", &[IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1))]);
        assert_eq!(
            dns.into_iter().map(|cmd| cmd.args).collect::<Vec<_>>(),
            vec![
                vec!["dns".to_string(), "tun0".to_string(), "1.1.1.1".to_string()],
                vec!["domain".to_string(), "tun0".to_string(), "~.".to_string()],
                vec![
                    "default-route".to_string(),
                    "tun0".to_string(),
                    "true".to_string(),
                ],
            ]
        );
    }

    #[test]
    fn apply_resolvectl_and_restore() {
        let runner = MockRunner::new(vec![
            Ok(DEFAULT_JSON.into()),
            Err(OsProxyError::OperationFailed("no v6".into())),
            Ok("[]".into()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
        ]);
        let adapter = LinuxTunnelRouteAdapter::with_dns_backend(
            runner.clone(),
            PathBuf::from("/tmp/does-not-matter"),
            LinuxDnsBackend::Resolvectl,
        );
        let snap = adapter.apply(&sample_plan()).unwrap();
        assert!(matches!(snap.dns, DnsSnapshot::LinuxResolvectl { .. }));
        let calls = runner.calls();
        assert!(calls
            .iter()
            .any(|cmd| { cmd.program == RESOLVECTL && cmd.args == ["dns", "tun0", "1.1.1.1"] }));
    }

    #[test]
    fn resolved_dns_adds_a_tun_address_before_configuring_the_link_and_removes_it_on_restore() {
        let runner = MockRunner::new(vec![
            Ok("[]".into()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(r#"[{"ifname":"tun0","addr_info":[{"local":"192.0.2.254"}]}]"#.into()),
        ]);
        let adapter = LinuxTunnelRouteAdapter::with_runner(runner.clone())
            .with_backend(LinuxDnsBackend::Resolvectl);
        let plan = sample_plan();

        let snapshot = adapter.capture_dns(&plan).unwrap();
        adapter.apply_dns(&plan, &snapshot).unwrap();
        adapter.restore_captured_dns(&snapshot).unwrap();

        let calls = runner.calls();
        assert_eq!(
            calls[1].args,
            [
                "address",
                "add",
                "192.0.2.254/32",
                "dev",
                "tun0",
                "noprefixroute"
            ]
        );
        assert_eq!(calls[2].args, ["dns", "tun0", "1.1.1.1"]);
        assert_eq!(calls[5].args, ["revert", "tun0"]);
        assert_eq!(
            calls[7].args,
            ["address", "delete", "192.0.2.254/32", "dev", "tun0"]
        );
    }

    #[test]
    fn resolved_dns_keeps_an_existing_tun_address() {
        let runner = MockRunner::new(vec![Ok(
            r#"[{"ifname":"tun0","addr_info":[{"local":"10.8.0.2"}]}]"#.into(),
        )]);
        let adapter =
            LinuxTunnelRouteAdapter::with_runner(runner).with_backend(LinuxDnsBackend::Resolvectl);

        let snapshot = adapter.capture_dns(&sample_plan()).unwrap();

        assert_eq!(
            snapshot,
            serde_json::from_str(r#"{"kind":"linux_resolvectl","tun_interface":"tun0"}"#).unwrap()
        );
    }

    #[test]
    fn apply_twice_resolvectl_state_machine() {
        let runner = StatefulRunner::new();
        let adapter = LinuxTunnelRouteAdapter::with_dns_backend(
            runner.clone(),
            PathBuf::from("/tmp/unused-resolv"),
            LinuxDnsBackend::Resolvectl,
        );
        let plan = sample_plan();
        adapter.apply(&plan).unwrap();
        let first = runner.routes.lock().unwrap().clone();
        adapter.apply(&plan).unwrap();
        let second = runner.routes.lock().unwrap().clone();
        assert_eq!(first, second);
        assert!(first.contains("0.0.0.0/1"));
        assert!(first.contains("203.0.113.5/32"));
    }

    #[test]
    fn auto_probes_the_resolved_service_before_using_resolv_conf() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("resolv.conf");
        let original = "nameserver 9.9.9.9\n";
        std::fs::write(&path, original).unwrap();
        let runner = MockRunner::new(vec![Err(OsProxyError::OperationFailed(
            "system bus unavailable".into(),
        ))]);
        let adapter = LinuxTunnelRouteAdapter::with_dns_backend(
            runner.clone(),
            path.clone(),
            LinuxDnsBackend::Auto,
        );

        let snapshot = adapter.capture_dns(&sample_plan()).unwrap();

        assert_eq!(
            snapshot,
            DnsSnapshot::LinuxResolvConf {
                path: path.display().to_string(),
                original: original.to_string(),
            }
        );
        assert_eq!(runner.calls(), [OsCommand::new(RESOLVECTL, ["status"])]);
    }

    #[cfg(unix)]
    #[test]
    fn resolv_conf_capture_rejects_a_missing_symlink_target() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("missing.conf");
        let path = dir.path().join("resolv.conf");
        std::os::unix::fs::symlink(&target, &path).unwrap();
        let adapter = LinuxTunnelRouteAdapter::with_dns_backend(
            MockRunner::new(vec![]),
            path,
            LinuxDnsBackend::ResolvConf,
        );

        let result = adapter.capture_dns(&sample_plan());

        assert!(matches!(result, Err(OsProxyError::Route { .. })));
    }

    #[cfg(unix)]
    #[test]
    fn resolv_conf_restore_preserves_the_symlink_if_its_target_disappears() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("stub-resolv.conf");
        let path = dir.path().join("resolv.conf");
        std::os::unix::fs::symlink(&target, &path).unwrap();

        let result = write_resolv_conf_restored(&path, "nameserver 9.9.9.9\n", false);

        assert!(matches!(result, Err(OsProxyError::Route { .. })));
        assert_eq!(std::fs::read_link(&path).unwrap(), target);
    }

    #[test]
    fn resolv_conf_backup_and_restore() {
        let dir = std::env::temp_dir().join(format!("fracture-resolv-{}", unix_time_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("resolv.conf");
        std::fs::write(&path, "nameserver 9.9.9.9\n").unwrap();

        let runner = MockRunner::new(vec![
            Ok(DEFAULT_JSON.into()),
            Err(OsProxyError::OperationFailed("no v6".into())),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
        ]);
        let adapter = LinuxTunnelRouteAdapter::with_dns_backend(
            runner,
            path.clone(),
            LinuxDnsBackend::ResolvConf,
        );
        let snap = adapter.apply(&sample_plan()).unwrap();
        match &snap.dns {
            DnsSnapshot::LinuxResolvConf { original, .. } => {
                assert_eq!(original, "nameserver 9.9.9.9\n");
            }
            other => panic!("expected resolv.conf snapshot, got {other:?}"),
        }
        let applied = std::fs::read_to_string(&path).unwrap();
        assert!(applied.contains("nameserver 1.1.1.1"));

        adapter.restore(&snap).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "nameserver 9.9.9.9\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_ip_route_exact_handles_empty_and_blackhole() {
        assert!(parse_ip_route_exact("").unwrap().is_none());
        assert!(parse_ip_route_exact("[]").unwrap().is_none());
        let found =
            parse_ip_route_exact(r#"[{"dst":"0.0.0.0/1","gateway":"10.8.0.1","dev":"utun9"}]"#)
                .unwrap()
                .unwrap();
        assert_eq!(found.interface.as_deref(), Some("utun9"));
        assert!(!found.blackhole);
        let hole = parse_ip_route_exact(r#"[{"type":"blackhole","dst":"::/1"}]"#)
            .unwrap()
            .unwrap();
        assert!(hole.blackhole);
    }

    #[cfg(unix)]
    #[test]
    fn resolv_write_is_atomic_and_enforces_system_paths() {
        let dir = std::env::temp_dir().join(format!(
            "fracture-resolv-atomic-{}-{}",
            std::process::id(),
            unix_time_ms()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let real = dir.join("real-resolv.conf");
        std::fs::write(&real, "nameserver 9.9.9.9\n").unwrap();
        let link = dir.join("resolv.conf");
        std::os::unix::fs::symlink(&real, &link).unwrap();

        // Symlink is followed (canonicalized) and the real file is replaced in place.
        write_resolv_conf(&link, &["1.1.1.1".parse().unwrap()], false).unwrap();
        assert!(link.is_symlink());
        assert!(std::fs::read_to_string(&real).unwrap().contains("1.1.1.1"));
        assert!(std::fs::read_dir(&dir).unwrap().all(|e| !e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".tmp")));

        // Production policy refuses a canonical target outside /etc|/run.
        let error = write_resolv_conf(&link, &[], true).unwrap_err();
        assert!(error.to_string().contains("outside /run|/etc"), "{error}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
