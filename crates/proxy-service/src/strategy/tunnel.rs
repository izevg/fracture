//! Mode `tunnel`: xray `tun` inbound plus OS routes/DNS applied through
//! [`proxy_os::TunnelRouteAdapter`]. Fracture only creates routes after the tun
//! device exists and only restores what its snapshot recorded.

use std::net::{IpAddr, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::{Duration, Instant};

use ipnet::IpNet;
use proxy_core::state::status::{TunnelDnsDegraded, TunnelStatus};
use proxy_core::{ConnectionMode, IpcErrorKind, ProxyError, XrayInboundProfile};
use proxy_os::route::{parse_ip_addr_loose, validate_interface_name};
use proxy_os::{DnsSnapshot, PhysicalRoute, TunnelRouteAdapter, TunnelRoutePlan};

use crate::error::tunnel_os_error;
use crate::ops::connection;

use super::{
    ConnectError, ConnectProgress, ConnectionStrategy, PhysicalChange, ReconcileError, Reconciled,
    StrategyEnv, XrayRuntime,
};

/// How long the tun device may take to appear after xray is Ready on its mixed inbound.
pub const TUN_UP_BUDGET: Duration = Duration::from_secs(10);

/// Whether a network interface exists.
pub trait InterfaceProbe: Send + Sync {
    fn exists(&self, name: &str) -> bool;
}

pub struct OsInterfaceProbe;

impl InterfaceProbe for OsInterfaceProbe {
    #[cfg(unix)]
    fn exists(&self, name: &str) -> bool {
        let Ok(name) = std::ffi::CString::new(name) else {
            return false;
        };
        // SAFETY: `name` is a valid NUL-terminated string for the call's duration.
        unsafe { libc::if_nametoindex(name.as_ptr()) != 0 }
    }

    /// IP Helper alias lookup: no process spawn, no localized `netsh` text, so it is
    /// cheap enough for the per-tick connect poll.
    #[cfg(windows)]
    fn exists(&self, name: &str) -> bool {
        proxy_os::interface_alias_exists(name)
    }

    #[cfg(not(any(unix, windows)))]
    fn exists(&self, _name: &str) -> bool {
        false
    }
}

/// Resolves proxy server IP addresses from subscription links.
pub type ServerIpResolver = Arc<dyn Fn(&[String]) -> Vec<IpAddr> + Send + Sync>;

/// One connect attempt's worth of facts, kept until the session ends.
struct Session {
    id: u64,
    plan: TunnelRoutePlan,
    links: Vec<String>,
    needs_server_ip_refresh: bool,
    mtu: u16,
    physical: PhysicalRoute,
    status: TunnelStatus,
}

#[cfg(windows)]
fn interface_eq(left: &str, right: &str) -> bool {
    left.eq_ignore_ascii_case(right)
}

#[cfg(not(windows))]
fn interface_eq(left: &str, right: &str) -> bool {
    left == right
}

fn physical_route_changed(previous: &PhysicalRoute, current: &PhysicalRoute, ipv6: bool) -> bool {
    !interface_eq(&previous.interface, &current.interface)
        || previous.gateway_v4 != current.gateway_v4
        || (ipv6 && previous.gateway_v6 != current.gateway_v6)
}

pub struct Tunnel {
    adapter: Arc<dyn TunnelRouteAdapter>,
    probe: Arc<dyn InterfaceProbe>,
    resolver: ServerIpResolver,
    /// Serializes route/DNS mutation (actor vs exit guard).
    gate: Mutex<()>,
    shutting_down: AtomicBool,
    next_session_id: AtomicU64,
    session: Mutex<Option<Session>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn invalid(code: &'static str, message: impl Into<String>) -> ProxyError {
    ProxyError::new(IpcErrorKind::InvalidInput, code, message)
}

impl Tunnel {
    pub fn new(adapter: Arc<dyn TunnelRouteAdapter>, probe: Arc<dyn InterfaceProbe>) -> Self {
        Self::with_resolver(adapter, probe, Arc::new(resolve_server_ips))
    }

    pub fn with_resolver(
        adapter: Arc<dyn TunnelRouteAdapter>,
        probe: Arc<dyn InterfaceProbe>,
        resolver: ServerIpResolver,
    ) -> Self {
        Self {
            adapter,
            probe,
            resolver,
            gate: Mutex::new(()),
            shutting_down: AtomicBool::new(false),
            next_session_id: AtomicU64::new(1),
            session: Mutex::new(None),
        }
    }

    /// Gate held by the returned guard; `None` when a stuck OS call outlived `wait`.
    fn lock_gate(&self, wait: Option<Duration>) -> Option<MutexGuard<'_, ()>> {
        let Some(wait) = wait else {
            return Some(lock(&self.gate));
        };
        let deadline = Instant::now() + wait;
        loop {
            match self.gate.try_lock() {
                Ok(guard) => return Some(guard),
                Err(TryLockError::Poisoned(poisoned)) => return Some(poisoned.into_inner()),
                Err(TryLockError::WouldBlock) => {}
            }
            if Instant::now() >= deadline {
                tracing::error!(?wait, "tunnel gate still held; restoring without it");
                return None;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn choose_interface(&self, env: &StrategyEnv) -> Result<String, ProxyError> {
        if let Some(name) = env.tunnel.interface_name.as_deref() {
            validate_interface_name(name).map_err(|error| {
                invalid(
                    "tunnel.invalid_interface",
                    format!("Invalid tunnel interface: {error}"),
                )
            })?;
            if cfg!(target_os = "macos") && !is_utun_name(name) {
                return Err(invalid(
                    "tunnel.invalid_interface",
                    "On macOS the tunnel interface must be named utunN",
                ));
            }
            return Ok(name.to_owned());
        }
        if cfg!(target_os = "macos") {
            return (10..=255)
                .map(|index| format!("utun{index}"))
                .find(|name| !self.probe.exists(name))
                .ok_or_else(|| {
                    ProxyError::new(
                        IpcErrorKind::OsAdapter,
                        "tunnel.no_free_interface",
                        "No free utun interface is available",
                    )
                });
        }
        Ok(if cfg!(windows) {
            proxy_core::consts::service::TUN_INTERFACE_WINDOWS
        } else {
            proxy_core::consts::service::TUN_INTERFACE_LINUX
        }
        .to_owned())
    }

    fn build_plan(
        &self,
        env: &StrategyEnv,
        tun: String,
        links: &[String],
    ) -> Result<TunnelRoutePlan, ProxyError> {
        let server_ips = (self.resolver)(links);
        if server_ips.is_empty() {
            return Err(invalid(
                "tunnel.no_server_address",
                "Could not resolve any proxy server address; check the subscription and DNS",
            ));
        }
        let dns_servers = env
            .tunnel
            .dns_servers
            .iter()
            .map(|value| {
                parse_ip_addr_loose(value).map_err(|_| {
                    invalid(
                        "tunnel.invalid_dns",
                        format!("Invalid tunnel DNS server: {value}"),
                    )
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let bypass_cidrs = env
            .tunnel
            .bypass_cidrs
            .iter()
            .map(|value| {
                value.parse::<IpNet>().map_err(|_| {
                    invalid(
                        "tunnel.invalid_bypass",
                        format!("Invalid tunnel bypass CIDR: {value}"),
                    )
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(TunnelRoutePlan {
            tun_interface: tun,
            server_ips,
            dns_servers,
            ipv6: env.tunnel.ipv6,
            bypass_cidrs,
            managed_services: env.managed_services.clone(),
        })
    }

    fn commit_refreshed_server_ips(
        &self,
        session_id: u64,
        plan: &mut TunnelRoutePlan,
        refreshed_ips: Option<Vec<IpAddr>>,
    ) -> Result<(), ConnectError> {
        let mut guard = lock(&self.session);
        let Some(session) = guard.as_mut() else {
            return Err(ConnectError::Failed(ProxyError::new(
                IpcErrorKind::Internal,
                "tunnel.not_prepared",
                "Tunnel connect without prepare",
            )));
        };
        if session.id != session_id {
            return Err(ConnectError::Cancelled);
        }
        if let Some(fresh_ips) = refreshed_ips {
            if fresh_ips.is_empty() {
                tracing::warn!(
                    "rebind DNS resolution returned no server IPs; keeping previous server_ips"
                );
            } else {
                plan.server_ips = fresh_ips;
                session.plan.server_ips = plan.server_ips.clone();
            }
            session.needs_server_ip_refresh = false;
        }
        Ok(())
    }

    fn verify_uplink_unchanged(
        &self,
        expected: Option<&str>,
        snapshot: &proxy_os::TunnelRouteSnapshot,
        snapshot_path: &std::path::Path,
    ) -> Result<(), ConnectError> {
        let Some(expected) = expected else {
            return Ok(());
        };
        if physical_interface_eq(expected, &snapshot.physical.interface) {
            return Ok(());
        }
        tracing::warn!(
            prepared = %expected,
            applied = %snapshot.physical.interface,
            "physical uplink interface changed between prepare and connect; rolling back"
        );
        let rollback_error =
            proxy_os::restore_tunnel_snapshot_file(self.adapter.as_ref(), snapshot_path).err();
        if let Some(error) = &rollback_error {
            tracing::error!(
                error = %error,
                "failed to roll back tunnel routes after uplink drift"
            );
        }
        *lock(&self.session) = None;
        let drift_message = format!(
            "Physical uplink changed from {expected} to {} during tunnel connect; retry to rebind",
            snapshot.physical.interface
        );
        let error = match rollback_error {
            Some(rollback_error) => ProxyError::with_debug(
                IpcErrorKind::OsAdapter,
                "tunnel.uplink_changed",
                drift_message.clone(),
                format!("{drift_message}; rollback failed: {rollback_error}"),
            ),
            None => ProxyError::new(
                IpcErrorKind::OsAdapter,
                "tunnel.uplink_changed",
                drift_message,
            ),
        };
        Err(ConnectError::Failed(error))
    }
}

#[cfg(windows)]
fn physical_interface_eq(left: &str, right: &str) -> bool {
    left.eq_ignore_ascii_case(right)
}

#[cfg(not(windows))]
fn physical_interface_eq(left: &str, right: &str) -> bool {
    left == right
}

/// Why DNS queries may still leave via the physical resolver, if they may.
fn dns_degraded_reason(plan: &TunnelRoutePlan, dns_overridden: bool) -> Option<TunnelDnsDegraded> {
    if dns_overridden {
        return None;
    }
    let reason = if plan.dns_servers.is_empty() {
        TunnelDnsDegraded::NoDnsServers
    } else {
        TunnelDnsDegraded::NoManagedService
    };
    tracing::warn!(?reason, "tunnel DNS degraded; system DNS is unchanged");
    Some(reason)
}

fn is_utun_name(name: &str) -> bool {
    name.strip_prefix("utun")
        .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_digit()))
}

/// `host` and `port` of a proxy link (`scheme://[user@]host[:port][/?#...]`).
pub(crate) fn link_host_port(link: &str) -> Option<(String, u16)> {
    let rest = link.split_once("://")?.1;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host_port = authority
        .rsplit_once('@')
        .map_or(authority, |(_, tail)| tail);
    let (host, port) = if let Some(bracketed) = host_port.strip_prefix('[') {
        let (host, tail) = bracketed.split_once(']')?;
        (host, tail.strip_prefix(':'))
    } else {
        match host_port.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (host_port, None),
        }
    };
    if host.is_empty() {
        return None;
    }
    let port = match port {
        Some(port) => port.parse().ok()?,
        None => 443,
    };
    Some((host.to_owned(), port))
}

/// Unique addresses of every proxy server in `links`. Unresolvable hosts are skipped.
pub(crate) fn resolve_server_ips(links: &[String]) -> Vec<IpAddr> {
    let mut ips = Vec::new();
    for (host, port) in links.iter().filter_map(|link| link_host_port(link)) {
        let resolved: Vec<IpAddr> = match host.parse::<IpAddr>() {
            Ok(ip) => vec![ip],
            Err(_) => match (host.as_str(), port).to_socket_addrs() {
                Ok(addrs) => addrs.map(|addr| addr.ip()).collect(),
                Err(error) => {
                    tracing::warn!(%host, %error, "proxy server did not resolve");
                    continue;
                }
            },
        };
        for ip in resolved {
            if !ips.contains(&ip) {
                ips.push(ip);
            }
        }
    }
    ips
}

impl ConnectionStrategy for Tunnel {
    fn mode(&self) -> ConnectionMode {
        ConnectionMode::Tunnel
    }

    fn prepare(&self, env: &StrategyEnv, links: &[String]) -> Result<XrayRuntime, ProxyError> {
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err(ProxyError::new(
                IpcErrorKind::Internal,
                "engine.cancelled",
                "Tunnel connect cancelled by shutdown",
            ));
        }
        let tun = self.choose_interface(env)?;
        let plan = self.build_plan(env, tun.clone(), links)?;
        let physical = self
            .adapter
            .physical_default(None)
            .map_err(tunnel_os_error)?;
        let runtime = XrayRuntime {
            profile: XrayInboundProfile::DesktopTun {
                name: tun.clone(),
                mtu: env.tunnel.mtu,
                ipv6: env.tunnel.ipv6,
            },
            bind_interface: Some(physical.interface.clone()),
            connect_overlay: None,
        };
        let session_id = self.next_session_id.fetch_add(1, Ordering::SeqCst);
        *lock(&self.session) = Some(Session {
            id: session_id,
            plan,
            links: links.to_vec(),
            needs_server_ip_refresh: false,
            mtu: env.tunnel.mtu,
            physical: physical.clone(),
            status: TunnelStatus {
                interface: Some(tun),
                routes_applied: false,
                dns_overridden: false,
                physical_interface: Some(physical.interface),
                last_error: None,
                dns_degraded: None,
            },
        });
        Ok(runtime)
    }

    fn connect(&self, env: &StrategyEnv) -> Result<ConnectProgress, ConnectError> {
        let Some((session_id, mut plan, expected_physical, refresh_links)) =
            lock(&self.session).as_ref().map(|session| {
                (
                    session.id,
                    session.plan.clone(),
                    session.status.physical_interface.clone(),
                    session
                        .needs_server_ip_refresh
                        .then(|| session.links.clone()),
                )
            })
        else {
            return Err(ConnectError::Failed(ProxyError::new(
                IpcErrorKind::Internal,
                "tunnel.not_prepared",
                "Tunnel connect without prepare",
            )));
        };
        if !self.probe.exists(&plan.tun_interface) {
            return Ok(ConnectProgress::WaitingForInterface);
        }
        // Resolve outside both `self.session` and `self.gate` so shutdown is never
        // blocked by synchronous DNS lookups.
        let refreshed_ips = refresh_links.map(|links| (self.resolver)(&links));

        let _gate = self.lock_gate(None);
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err(ConnectError::Cancelled);
        }
        self.commit_refreshed_server_ips(session_id, &mut plan, refreshed_ips)?;
        let snapshot_path = env.tunnel_snapshot_path();
        let applied = proxy_os::apply_tunnel_routes(self.adapter.as_ref(), &plan, &snapshot_path);
        let snapshot = match applied {
            Ok(snapshot) => snapshot,
            Err(error) => {
                if let Some(session) = lock(&self.session).as_mut() {
                    session.status.last_error = Some(error.to_string());
                }
                return Err(ConnectError::Failed(tunnel_os_error(error)));
            }
        };
        self.verify_uplink_unchanged(expected_physical.as_deref(), &snapshot, &snapshot_path)?;
        if let Some(session) = lock(&self.session).as_mut() {
            session.status.routes_applied = true;
            session.status.dns_overridden =
                !plan.dns_servers.is_empty() && !matches!(snapshot.dns, DnsSnapshot::Empty);
            session.physical = snapshot.physical.clone();
            session.status.physical_interface = Some(snapshot.physical.interface.clone());
            // Routes are up but DNS is not ours: connected-but-degraded, never silent.
            session.status.last_error = None;
            session.status.dns_degraded = dns_degraded_reason(&plan, session.status.dns_overridden);
        }
        if self.shutting_down.load(Ordering::SeqCst) {
            // Shutdown began while the OS call was in flight: undo it from the snapshot.
            let _ = proxy_os::restore_tunnel_snapshot_file(self.adapter.as_ref(), &snapshot_path);
            return Err(ConnectError::Cancelled);
        }
        Ok(ConnectProgress::Ready)
    }

    fn disconnect(&self, env: &StrategyEnv, wait: Option<Duration>) -> Result<(), ProxyError> {
        let _gate = self.lock_gate(wait);
        let result = proxy_os::restore_tunnel_snapshot_file(
            self.adapter.as_ref(),
            &env.tunnel_snapshot_path(),
        );
        let mut session = lock(&self.session);
        match result {
            Ok(()) => {
                if let Some(session) = session.as_mut() {
                    session.status.routes_applied = false;
                    session.status.dns_overridden = false;
                }
                Ok(())
            }
            Err(error) => {
                if let Some(session) = session.as_mut() {
                    session.status.last_error = Some(error.to_string());
                }
                Err(tunnel_os_error(error))
            }
        }
    }

    fn reconcile_on_startup(&self, env: &StrategyEnv) -> Result<Reconciled, ReconcileError> {
        let path = env.tunnel_snapshot_path();
        if !path.exists() {
            return Ok(Reconciled::Clean);
        }
        match self.disconnect(env, None) {
            Ok(()) => {
                connection::clear_startup_restore_attempts(&path);
                Ok(Reconciled::Restored)
            }
            Err(error) => Err(ReconcileError {
                quarantined: connection::note_startup_restore_failure(&path),
                error,
            }),
        }
    }

    fn status(&self) -> Option<TunnelStatus> {
        lock(&self.session)
            .as_ref()
            .map(|session| session.status.clone())
    }

    fn physical_change(&self) -> Option<PhysicalChange> {
        let (tun_interface, mtu, ipv6, previous) = {
            let guard = lock(&self.session);
            let session = guard.as_ref()?;
            if !session.status.routes_applied {
                return None;
            }
            (
                session.plan.tun_interface.clone(),
                session.mtu,
                session.plan.ipv6,
                session.physical.clone(),
            )
        };
        let current = match self.adapter.physical_default(Some(tun_interface.as_str())) {
            Ok(route) => route,
            Err(error) => {
                // A momentary gap while switching networks; the next poll decides.
                tracing::debug!(%error, "physical default route unavailable");
                return None;
            }
        };
        if !physical_route_changed(&previous, &current, ipv6) {
            return None;
        }
        tracing::info!(
            from_interface = %previous.interface,
            from_gw_v4 = ?previous.gateway_v4,
            from_gw_v6 = ?previous.gateway_v6,
            to_interface = %current.interface,
            to_gw_v4 = ?current.gateway_v4,
            to_gw_v6 = ?current.gateway_v6,
            "physical default route changed"
        );
        let bind_interface = current.interface.clone();
        Some(PhysicalChange {
            physical: current,
            runtime: XrayRuntime {
                profile: XrayInboundProfile::DesktopTun {
                    name: tun_interface,
                    mtu,
                    ipv6,
                },
                bind_interface: Some(bind_interface),
                connect_overlay: None,
            },
        })
    }

    fn commit_physical(&self, physical: &PhysicalRoute) {
        if let Some(session) = lock(&self.session).as_mut() {
            session.physical = physical.clone();
            session.status.physical_interface = Some(physical.interface.clone());
            session.needs_server_ip_refresh = true;
        }
    }

    fn end_session(&self) {
        *lock(&self.session) = None;
    }

    fn begin_shutdown(&self) {
        self.shutting_down.store(true, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_host_port_forms() {
        assert_eq!(
            link_host_port("vless://uuid@example.com:8443?type=tcp#x"),
            Some(("example.com".into(), 8443))
        );
        assert_eq!(
            link_host_port("vless://uuid@[2001:db8::1]:443?a=b"),
            Some(("2001:db8::1".into(), 443))
        );
        assert_eq!(
            link_host_port("vless://uuid@1.2.3.4"),
            Some(("1.2.3.4".into(), 443))
        );
        assert_eq!(link_host_port("not a link"), None);
        assert_eq!(link_host_port("vless://uuid@:443"), None);
    }

    #[test]
    fn dns_degraded_reason_only_when_not_overridden() {
        let mut plan = TunnelRoutePlan {
            tun_interface: "utun10".into(),
            server_ips: vec![],
            dns_servers: vec!["1.1.1.1".parse().unwrap()],
            ipv6: false,
            bypass_cidrs: vec![],
            managed_services: vec![],
        };
        assert!(dns_degraded_reason(&plan, true).is_none());
        assert_eq!(
            dns_degraded_reason(&plan, false),
            Some(TunnelDnsDegraded::NoManagedService)
        );
        plan.dns_servers.clear();
        assert_eq!(
            dns_degraded_reason(&plan, false),
            Some(TunnelDnsDegraded::NoDnsServers)
        );
    }

    #[test]
    fn utun_names() {
        assert!(is_utun_name("utun10"));
        assert!(!is_utun_name("utun"));
        assert!(!is_utun_name("fracture0"));
    }

    struct PhysicalOnly;

    impl TunnelRouteAdapter for PhysicalOnly {
        fn physical_default(
            &self,
            _exclude: Option<&str>,
        ) -> Result<proxy_os::PhysicalRoute, proxy_os::OsProxyError> {
            Ok(proxy_os::PhysicalRoute {
                interface: "phys0".into(),
                gateway_v4: Some("192.168.1.1".parse().unwrap()),
                gateway_v6: None,
            })
        }

        fn add_route(
            &self,
            _entry: &proxy_os::RouteEntry,
        ) -> Result<proxy_os::route::RouteApplyResult, proxy_os::OsProxyError> {
            unreachable!("prepare must not mutate routes")
        }

        fn delete_route(
            &self,
            _entry: &proxy_os::RouteEntry,
        ) -> Result<proxy_os::route::RouteDeleteResult, proxy_os::OsProxyError> {
            unreachable!("prepare must not mutate routes")
        }

        fn restore_dns(&self, _dns: &DnsSnapshot) -> Result<(), proxy_os::OsProxyError> {
            unreachable!("prepare must not mutate DNS")
        }
    }

    struct NothingExists;

    impl InterfaceProbe for NothingExists {
        fn exists(&self, _name: &str) -> bool {
            false
        }
    }

    /// L2/W3: without a configured name, `prepare` yields a tun inbound on the shared
    /// per-OS name and binds every outbound to the physical interface (no live VM needed).
    #[test]
    fn prepare_builds_desktop_tun_bound_to_physical_interface() {
        let tunnel = Tunnel::new(Arc::new(PhysicalOnly), Arc::new(NothingExists));
        let env = StrategyEnv::new(&proxy_core::AppConfig::default(), std::env::temp_dir());
        let runtime = tunnel
            .prepare(&env, &["vless://a@192.0.2.1:443".to_string()])
            .expect("prepare");
        let expected = if cfg!(target_os = "macos") {
            "utun10"
        } else if cfg!(windows) {
            proxy_core::consts::service::TUN_INTERFACE_WINDOWS
        } else {
            proxy_core::consts::service::TUN_INTERFACE_LINUX
        };
        match &runtime.profile {
            XrayInboundProfile::DesktopTun { name, .. } => assert_eq!(name, expected),
            other => panic!("expected DesktopTun, got {other:?}"),
        }
        assert!(runtime.is_tunnel());
        assert_eq!(runtime.bind_interface.as_deref(), Some("phys0"));
    }

    #[test]
    fn resolve_dedups_ip_literals() {
        let links = vec![
            "vless://a@192.0.2.1:443".to_string(),
            "vless://b@192.0.2.1:8443".to_string(),
            "vless://c@[2001:db8::1]:443".to_string(),
        ];

        let resolved = resolve_server_ips(&links);

        assert_eq!(
            resolved,
            ["192.0.2.1", "2001:db8::1"].map(|address| address.parse::<IpAddr>().unwrap())
        );
    }

    struct SwitchablePhysical {
        route: Mutex<PhysicalRoute>,
    }

    impl TunnelRouteAdapter for SwitchablePhysical {
        fn physical_default(
            &self,
            _exclude: Option<&str>,
        ) -> Result<PhysicalRoute, proxy_os::OsProxyError> {
            Ok(self.route.lock().unwrap().clone())
        }

        fn add_route(
            &self,
            _entry: &proxy_os::RouteEntry,
        ) -> Result<proxy_os::route::RouteApplyResult, proxy_os::OsProxyError> {
            Ok(proxy_os::route::RouteApplyResult::Added)
        }

        fn delete_route(
            &self,
            _entry: &proxy_os::RouteEntry,
        ) -> Result<proxy_os::route::RouteDeleteResult, proxy_os::OsProxyError> {
            Ok(proxy_os::route::RouteDeleteResult::Deleted)
        }

        fn restore_dns(&self, _dns: &DnsSnapshot) -> Result<(), proxy_os::OsProxyError> {
            Ok(())
        }
    }

    struct AlwaysExists;

    impl InterfaceProbe for AlwaysExists {
        fn exists(&self, _name: &str) -> bool {
            true
        }
    }

    fn connected_tunnel(
        initial: PhysicalRoute,
        ipv6: bool,
    ) -> (Tunnel, Arc<SwitchablePhysical>, tempfile::TempDir) {
        let adapter = Arc::new(SwitchablePhysical {
            route: Mutex::new(initial),
        });
        let tunnel = Tunnel::new(adapter.clone(), Arc::new(AlwaysExists));
        let dir = tempfile::tempdir().expect("tempdir");
        let mut config = proxy_core::AppConfig::default();
        config.tunnel.ipv6 = ipv6;
        config.tunnel.interface_name = Some("utun10".into());
        let env = StrategyEnv::new(&config, dir.path().to_path_buf());

        tunnel
            .prepare(&env, &["vless://a@192.0.2.1:443".to_string()])
            .expect("prepare");
        let _ = tunnel.connect(&env).expect("connect");
        (tunnel, adapter, dir)
    }

    #[cfg(not(windows))]
    #[test]
    fn physical_change_treats_unix_interface_names_case_sensitively() {
        let initial = PhysicalRoute {
            interface: "eth0".into(),
            gateway_v4: Some("192.168.1.1".parse().unwrap()),
            gateway_v6: None,
        };
        let (tunnel, adapter, _dir) = connected_tunnel(initial, false);
        let moved = PhysicalRoute {
            interface: "ETH0".into(),
            gateway_v4: Some("192.168.1.1".parse().unwrap()),
            gateway_v6: None,
        };
        *adapter.route.lock().unwrap() = moved.clone();

        let change = tunnel.physical_change();

        assert_eq!(change.map(|c| c.physical), Some(moved));
    }

    #[test]
    fn physical_change_is_none_when_interface_and_gateways_are_unchanged() {
        let initial = PhysicalRoute {
            interface: "en0".into(),
            gateway_v4: Some("192.168.1.1".parse().unwrap()),
            gateway_v6: Some("fe80::1".parse().unwrap()),
        };
        let (tunnel, _adapter, _dir) = connected_tunnel(initial, true);

        let change = tunnel.physical_change();

        assert_eq!(change, None);
    }

    #[test]
    fn physical_change_detects_same_interface_ipv4_gateway_change() {
        let initial = PhysicalRoute {
            interface: "en0".into(),
            gateway_v4: Some("192.168.1.1".parse().unwrap()),
            gateway_v6: None,
        };
        let (tunnel, adapter, _dir) = connected_tunnel(initial, false);
        let moved = PhysicalRoute {
            interface: "en0".into(),
            gateway_v4: Some("172.20.10.1".parse().unwrap()),
            gateway_v6: None,
        };
        *adapter.route.lock().unwrap() = moved.clone();

        let change = tunnel.physical_change();

        assert_eq!(change.map(|c| c.physical), Some(moved));
    }

    #[test]
    fn physical_change_detects_same_interface_ipv6_gateway_change_when_ipv6_enabled() {
        let initial = PhysicalRoute {
            interface: "en0".into(),
            gateway_v4: Some("192.168.1.1".parse().unwrap()),
            gateway_v6: Some("fe80::1".parse().unwrap()),
        };
        let (tunnel, adapter, _dir) = connected_tunnel(initial, true);
        let moved = PhysicalRoute {
            interface: "en0".into(),
            gateway_v4: Some("192.168.1.1".parse().unwrap()),
            gateway_v6: Some("fe80::2".parse().unwrap()),
        };
        *adapter.route.lock().unwrap() = moved.clone();

        let change = tunnel.physical_change();

        assert_eq!(change.map(|c| c.physical), Some(moved));
    }

    #[test]
    fn physical_change_ignores_ipv6_gateway_change_when_ipv6_disabled() {
        let initial = PhysicalRoute {
            interface: "en0".into(),
            gateway_v4: Some("192.168.1.1".parse().unwrap()),
            gateway_v6: Some("fe80::1".parse().unwrap()),
        };
        let (tunnel, adapter, _dir) = connected_tunnel(initial, false);
        *adapter.route.lock().unwrap() = PhysicalRoute {
            interface: "en0".into(),
            gateway_v4: Some("192.168.1.1".parse().unwrap()),
            gateway_v6: Some("fe80::2".parse().unwrap()),
        };

        let change = tunnel.physical_change();

        assert_eq!(change, None);
    }
}
