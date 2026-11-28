use super::*;
use crate::error::RouteOperation;
use proxy_core::consts::service::TUN_INTERFACE_WINDOWS;

#[test]
fn dns_backend_flag_parses() {
    assert_eq!("auto".parse(), Ok(TunnelDnsBackend::Auto));
    assert_eq!("resolv-conf".parse(), Ok(TunnelDnsBackend::ResolvConf));
    assert_eq!("resolvectl".parse(), Ok(TunnelDnsBackend::Resolvectl));
    assert!("nope".parse::<TunnelDnsBackend>().is_err());
    assert!("".parse::<TunnelDnsBackend>().is_err());
}
use std::collections::HashSet;
use std::fs;
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

fn sample_snapshot() -> TunnelRouteSnapshot {
    TunnelRouteSnapshot {
        version: TUNNEL_SNAPSHOT_VERSION,
        physical: PhysicalRoute {
            interface: "en0".into(),
            gateway_v4: Some(Ipv4Addr::new(192, 168, 1, 1)),
            gateway_v6: None,
        },
        added_routes: planned_route_entries(
            &TunnelRoutePlan {
                tun_interface: "utun10".into(),
                server_ips: vec![IpAddr::V4(Ipv4Addr::new(203, 0, 113, 5))],
                dns_servers: vec![IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1))],
                ipv6: true,
                bypass_cidrs: vec!["10.0.0.0/8".parse().unwrap()],
                managed_services: vec!["Wi-Fi".into()],
            },
            &PhysicalRoute {
                interface: "en0".into(),
                gateway_v4: Some(Ipv4Addr::new(192, 168, 1, 1)),
                gateway_v6: None,
            },
        ),
        dns: DnsSnapshot::Macos {
            services: vec![MacosDnsServiceSnapshot {
                name: "Wi-Fi".into(),
                servers: vec![],
            }],
        },
        created_at_ms: 1_700_000_000_000,
        state: TunnelSnapshotState::Applied,
        plan: None,
    }
}

fn sample_plan() -> TunnelRoutePlan {
    TunnelRoutePlan {
        tun_interface: "utun10".into(),
        server_ips: vec![IpAddr::V4(Ipv4Addr::new(203, 0, 113, 5))],
        dns_servers: vec![],
        ipv6: false,
        bypass_cidrs: vec![],
        managed_services: vec![],
    }
}

#[test]
fn parse_ip_addr_strips_macos_scope() {
    let parsed = parse_ip_addr_loose("fe80::1%en0").unwrap();
    assert_eq!(parsed, "fe80::1".parse::<IpAddr>().unwrap());
}

#[test]
fn select_physical_skips_tun_and_picks_lowest_metric() {
    let chosen = select_physical_default(
        &[
            DefaultRouteCandidate {
                interface: TUN_INTERFACE_WINDOWS.into(),
                gateway: None,
                metric: 1,
            },
            DefaultRouteCandidate {
                interface: "Ethernet".into(),
                gateway: Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1))),
                metric: 25,
            },
            DefaultRouteCandidate {
                interface: "Wi-Fi".into(),
                gateway: Some(IpAddr::V4(Ipv4Addr::new(192, 168, 0, 1))),
                metric: 40,
            },
        ],
        Some(TUN_INTERFACE_WINDOWS),
    )
    .unwrap();
    assert_eq!(chosen.interface, "Ethernet");
    assert_eq!(chosen.metric, 25);
}

#[test]
fn metric_tie_resolves_to_first_candidate_lowest_index_order() {
    let candidates = ["Ethernet", "Wi-Fi"].map(|name| DefaultRouteCandidate {
        interface: name.into(),
        gateway: None,
        metric: 30,
    });
    assert_eq!(
        select_physical_default(&candidates, None)
            .unwrap()
            .interface,
        "Ethernet"
    );
}

#[test]
fn ipv6_disabled_plans_blackhole_defaults() {
    let entries = planned_route_entries(
        &sample_plan(),
        &PhysicalRoute {
            interface: "en0".into(),
            gateway_v4: Some(Ipv4Addr::new(192, 168, 1, 1)),
            gateway_v6: Some("fe80::1".parse().unwrap()),
        },
    );
    let v6: Vec<_> = entries
        .iter()
        .filter(|entry| entry.destination.addr().is_ipv6())
        .collect();
    assert_eq!(v6.len(), 2);
    assert!(v6.iter().all(|entry| entry.blackhole));
    assert!(v6.iter().all(|entry| entry.interface.is_none()));
}

#[test]
fn tunnel_snapshot_roundtrip_json() {
    let snapshot = sample_snapshot();
    let json = serde_json::to_string_pretty(&snapshot).unwrap();
    let decoded: TunnelRouteSnapshot = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded, snapshot);
    assert!(json.contains("\"kind\": \"macos\""));
    assert!(json.contains("0.0.0.0/1"));
    assert!(json.contains("::/1"));
    assert!(json.contains("\"state\": \"applied\""));
    assert!(json.contains("\"preexisting\": false"));
}

#[test]
fn reads_windows_dns_snapshots_created_before_wintun_address_provisioning() {
    let json = r#"{"kind":"windows","tun_interface":"FractureTun","used_netsh":true}"#;

    let snapshot: DnsSnapshot = serde_json::from_str(json).unwrap();

    assert_eq!(
        snapshot,
        DnsSnapshot::Windows {
            tun_interface: "FractureTun".into(),
            servers: Vec::new(),
            used_netsh: true,
            provisioned_addresses: Vec::new(),
            leave_dns_unchanged: false,
        }
    );
}

#[test]
fn persist_helpers_roundtrip_and_missing_is_none() {
    let dir = std::env::temp_dir().join(format!("fracture-tunnel-snap-{}", unix_time_ms()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(TUNNEL_SNAPSHOT_FILENAME);
    assert!(load_tunnel_snapshot(&path).unwrap().is_none());

    let snapshot = sample_snapshot();
    save_tunnel_snapshot(&path, &snapshot).unwrap();
    assert_eq!(load_tunnel_snapshot(&path).unwrap(), Some(snapshot));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    clear_tunnel_snapshot(&path).unwrap();
    assert!(load_tunnel_snapshot(&path).unwrap().is_none());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn restore_without_snapshot_leaves_existing_routes_alone() {
    let existing = "192.0.2.0/24".parse().unwrap();
    let adapter = FakeMutatingAdapter::with_preexisting([existing]);
    let missing = std::env::temp_dir().join(format!(
        "fracture-missing-tunnel-snapshot-{}-{}.json",
        std::process::id(),
        unix_time_ms()
    ));

    restore_tunnel_snapshot_file(&adapter, &missing).expect("missing snapshot is a no-op");

    assert_eq!(adapter.live_routes(), HashSet::from([existing]));
    assert!(!missing.exists());
}

#[test]
fn apply_twice_restores_then_reapplies_without_duplicates() {
    let dir = std::env::temp_dir().join(format!("fracture-tunnel-apply-{}", unix_time_ms()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(TUNNEL_SNAPSHOT_FILENAME);
    let adapter = FakeMutatingAdapter::new(None);
    let plan = sample_plan();

    let first = apply_tunnel_routes(&adapter, &plan, &path).unwrap();
    let live_after_first = adapter.live_routes();
    let second = apply_tunnel_routes(&adapter, &plan, &path).unwrap();
    // Same live set, and the second snapshot still OWNS every route (nothing became
    // "preexisting" just because the first apply had already installed it).
    assert_eq!(adapter.live_routes(), live_after_first);
    assert_eq!(first.added_routes.len(), second.added_routes.len());
    assert!(second.added_routes.iter().all(|entry| !entry.preexisting));
    restore_tunnel_snapshot_file(&adapter, &path).unwrap();
    assert!(adapter.live_routes().is_empty());
    assert!(!path.exists());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn fail_at_step_rolls_back_prior_adds() {
    let adapter = FakeMutatingAdapter::new(Some(2));
    let error = adapter.apply(&sample_plan()).unwrap_err();
    assert!(error.to_string().contains("injected"));
    assert!(adapter.live_routes().is_empty());
}

#[test]
fn preexisting_route_is_not_deleted_on_restore() {
    let dest = host_prefix(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 5)));
    let adapter = FakeMutatingAdapter::with_preexisting([dest]);
    let snap = adapter.apply(&sample_plan()).unwrap();
    let server = snap
        .added_routes
        .iter()
        .find(|entry| entry.destination == dest)
        .unwrap();
    assert!(server.preexisting);
    adapter.restore(&snap).unwrap();
    assert!(adapter.live_routes().contains(&dest));
    assert_eq!(adapter.live_routes().len(), 1);
}

#[test]
fn crash_snapshot_in_applying_is_fully_restored() {
    let dest = host_prefix(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 5)));
    let adapter = FakeMutatingAdapter::default();
    adapter.force_present(dest);
    let snap = TunnelRouteSnapshot {
        version: TUNNEL_SNAPSHOT_VERSION,
        physical: PhysicalRoute {
            interface: "en0".into(),
            gateway_v4: Some(Ipv4Addr::new(192, 168, 1, 1)),
            gateway_v6: None,
        },
        added_routes: vec![RouteEntry {
            destination: dest,
            gateway: Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1))),
            interface: Some("en0".into()),
            metric: None,
            preexisting: false,
            blackhole: false,
            step: RouteStep::Done,
        }],
        dns: DnsSnapshot::Empty,
        created_at_ms: 1,
        state: TunnelSnapshotState::Applying,
        plan: None,
    };
    adapter.restore(&snap).unwrap();
    assert!(adapter.live_routes().is_empty());
}

#[test]
fn interface_name_validation() {
    for ok in ["utun10", TUN_INTERFACE_WINDOWS, "tun0.1", "wg_a-b"] {
        validate_interface_name(ok).unwrap();
    }
    for bad in ["", "-rf", "a b", "a;b", "a/b", &"x".repeat(33)] {
        assert!(
            matches!(
                validate_interface_name(bad),
                Err(OsProxyError::InvalidInput(_))
            ),
            "{bad:?}"
        );
    }
}

#[derive(Default)]
struct FakeMutatingAdapter {
    fail_at: Option<usize>,
    adds: AtomicUsize,
    routes: Mutex<HashSet<IpNet>>,
    preexisting: HashSet<IpNet>,
}

impl FakeMutatingAdapter {
    fn new(fail_at: Option<usize>) -> Self {
        Self {
            fail_at,
            ..Self::default()
        }
    }

    fn with_preexisting(dests: impl IntoIterator<Item = IpNet>) -> Self {
        let preexisting: HashSet<_> = dests.into_iter().collect();
        Self {
            routes: Mutex::new(preexisting.clone()),
            preexisting,
            ..Self::default()
        }
    }

    fn force_present(&self, dest: IpNet) {
        self.routes.lock().unwrap().insert(dest);
    }

    fn live_routes(&self) -> HashSet<IpNet> {
        self.routes.lock().unwrap().clone()
    }
}

impl TunnelRouteAdapter for FakeMutatingAdapter {
    fn physical_default(
        &self,
        exclude_interface: Option<&str>,
    ) -> Result<PhysicalRoute, OsProxyError> {
        assert_eq!(exclude_interface, Some("utun10"));
        let chosen = select_physical_default(
            &[
                DefaultRouteCandidate {
                    interface: "utun10".into(),
                    gateway: None,
                    metric: 0,
                },
                DefaultRouteCandidate {
                    interface: "en0".into(),
                    gateway: Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1))),
                    metric: 10,
                },
            ],
            exclude_interface,
        )
        .unwrap();
        Ok(PhysicalRoute {
            interface: chosen.interface,
            gateway_v4: Some(Ipv4Addr::new(192, 168, 1, 1)),
            gateway_v6: None,
        })
    }

    fn add_route(&self, entry: &RouteEntry) -> Result<RouteApplyResult, OsProxyError> {
        let index = self.adds.fetch_add(1, Ordering::SeqCst);
        if self.fail_at == Some(index) {
            return Err(OsProxyError::route(RouteOperation::Apply, "injected"));
        }
        let mut routes = self.routes.lock().unwrap();
        if !routes.insert(entry.destination) || self.preexisting.contains(&entry.destination) {
            return Ok(RouteApplyResult::Preexisting);
        }
        Ok(RouteApplyResult::Added)
    }

    fn delete_route(&self, entry: &RouteEntry) -> Result<RouteDeleteResult, OsProxyError> {
        let mut routes = self.routes.lock().unwrap();
        if routes.remove(&entry.destination) {
            Ok(RouteDeleteResult::Deleted)
        } else {
            Ok(RouteDeleteResult::AlreadyGone)
        }
    }
}
