//! Crash-consistency / conflict semantics of the route transaction, against an in-memory
//! "OS" that implements `query_route` like the real platform adapters.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use ipnet::IpNet;
use proxy_os::route::{
    apply_plan, apply_tunnel_routes, host_prefix, load_tunnel_snapshot, physical_gateway_for,
    restore_plan, ExistingRoute, RouteApplyResult, RouteDeleteResult, RouteStep,
};
use proxy_os::{
    restore_tunnel_snapshot_file, DnsSnapshot, OsProxyError, PhysicalRoute, RouteEntry,
    TunnelRouteAdapter, TunnelRoutePlan, TunnelRouteSnapshot, TunnelSnapshotState,
    TUNNEL_SNAPSHOT_VERSION,
};

const GW: Ipv4Addr = Ipv4Addr::new(192, 168, 1, 1);

#[derive(Default)]
struct Os {
    routes: Mutex<HashMap<IpNet, ExistingRoute>>,
    adds: AtomicUsize,
    fail_add_at: Option<usize>,
    fail_delete: Mutex<HashSet<IpNet>>,
    /// After the n-th successful add, break the snapshot directory so the next save fails.
    sabotage: Option<(usize, PathBuf)>,
    queried: AtomicUsize,
}

impl Os {
    fn live(&self) -> HashSet<IpNet> {
        self.routes.lock().unwrap().keys().copied().collect()
    }

    fn put(&self, dest: &str, gateway: Option<IpAddr>, interface: &str) {
        self.routes.lock().unwrap().insert(
            dest.parse().unwrap(),
            ExistingRoute {
                gateway,
                interface: Some(interface.into()),
                blackhole: false,
            },
        );
    }
}

impl TunnelRouteAdapter for Os {
    fn physical_default(&self, exclude: Option<&str>) -> Result<PhysicalRoute, OsProxyError> {
        assert_eq!(exclude, Some("utun10"));
        Ok(PhysicalRoute {
            interface: "en0".into(),
            gateway_v4: Some(GW),
            gateway_v6: None,
        })
    }

    fn query_route(&self, entry: &RouteEntry) -> Result<Option<ExistingRoute>, OsProxyError> {
        self.queried.fetch_add(1, Ordering::SeqCst);
        Ok(self.routes.lock().unwrap().get(&entry.destination).cloned())
    }

    fn add_route(&self, entry: &RouteEntry) -> Result<RouteApplyResult, OsProxyError> {
        let index = self.adds.fetch_add(1, Ordering::SeqCst);
        if self.fail_add_at == Some(index) {
            return Err(OsProxyError::OperationFailed("injected add failure".into()));
        }
        let mut routes = self.routes.lock().unwrap();
        if routes.contains_key(&entry.destination) {
            return Ok(RouteApplyResult::Preexisting);
        }
        routes.insert(
            entry.destination,
            ExistingRoute {
                gateway: entry.gateway,
                interface: entry.interface.clone(),
                blackhole: entry.blackhole,
            },
        );
        if let Some((n, dir)) = &self.sabotage {
            if *n == index {
                let _ = fs::remove_dir_all(dir);
                fs::write(dir, b"not a dir").unwrap();
            }
        }
        Ok(RouteApplyResult::Added)
    }

    fn delete_route(&self, entry: &RouteEntry) -> Result<RouteDeleteResult, OsProxyError> {
        if self
            .fail_delete
            .lock()
            .unwrap()
            .contains(&entry.destination)
        {
            return Err(OsProxyError::OperationFailed(
                "injected delete failure".into(),
            ));
        }
        Ok(
            if self
                .routes
                .lock()
                .unwrap()
                .remove(&entry.destination)
                .is_some()
            {
                RouteDeleteResult::Deleted
            } else {
                RouteDeleteResult::AlreadyGone
            },
        )
    }
}

fn plan(server: [u8; 4]) -> TunnelRoutePlan {
    TunnelRoutePlan {
        tun_interface: "utun10".into(),
        server_ips: vec![IpAddr::V4(Ipv4Addr::from(server))],
        dns_servers: vec![],
        ipv6: false,
        bypass_cidrs: vec![],
        managed_services: vec![],
    }
}

fn tmp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "fracture-route-tx-{tag}-{}-{}",
        std::process::id(),
        proxy_os::route::unix_time_ms()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn entry(dest: &str, gateway: Option<IpAddr>, step: RouteStep, preexisting: bool) -> RouteEntry {
    RouteEntry {
        destination: dest.parse().unwrap(),
        gateway,
        interface: Some("en0".into()),
        metric: None,
        preexisting,
        blackhole: false,
        step,
    }
}

fn snapshot(entries: Vec<RouteEntry>, state: TunnelSnapshotState) -> TunnelRouteSnapshot {
    TunnelRouteSnapshot {
        version: TUNNEL_SNAPSHOT_VERSION,
        physical: PhysicalRoute {
            interface: "en0".into(),
            gateway_v4: Some(GW),
            gateway_v6: None,
        },
        added_routes: entries,
        dns: DnsSnapshot::Empty,
        created_at_ms: 1,
        state,
        plan: None,
    }
}

#[test]
fn crash_after_pending_step_restores_only_matching_non_preexisting_routes() {
    let os = Os::default();
    let gw = Some(IpAddr::V4(GW));
    // A: done, ours. B: pending, live and identical to what we would add. C: pending but the
    // live route belongs to someone else. D: pending, never created. E: preexisting.
    os.put("10.1.0.0/16", gw, "en0");
    os.put("10.2.0.0/16", gw, "en0");
    os.put("10.3.0.0/16", Some("10.9.9.9".parse().unwrap()), "wg0");
    os.put("10.5.0.0/16", gw, "en0");
    let snap = snapshot(
        vec![
            entry("10.1.0.0/16", gw, RouteStep::Done, false),
            entry("10.2.0.0/16", gw, RouteStep::Pending, false),
            entry("10.3.0.0/16", gw, RouteStep::Pending, false),
            entry("10.4.0.0/16", gw, RouteStep::Pending, false),
            entry("10.5.0.0/16", gw, RouteStep::Done, true),
        ],
        TunnelSnapshotState::Applying,
    );
    restore_plan(&os, &snap).unwrap();
    let live = os.live();
    assert_eq!(
        live,
        ["10.3.0.0/16", "10.5.0.0/16"]
            .iter()
            .map(|d| d.parse().unwrap())
            .collect()
    );
}

#[test]
fn apply_persists_applying_with_pending_before_first_mutation() {
    let dir = tmp_dir("pending");
    let path = dir.join("snap.json");
    let os = Os {
        fail_add_at: Some(0),
        ..Os::default()
    };
    // Add fails on the very first mutation: nothing live, snapshot cleaned up.
    let error = apply_plan(&os, &plan([203, 0, 113, 5]), Some(&path)).unwrap_err();
    assert!(error.to_string().contains("injected add failure"));
    assert!(os.live().is_empty());
    assert!(load_tunnel_snapshot(&path).unwrap().is_none());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn save_failure_after_mutation_rolls_the_mutation_back() {
    let dir = tmp_dir("savefail");
    let path = dir.join("snap").join("snap.json");
    let os = Os {
        sabotage: Some((0, dir.join("snap"))),
        ..Os::default()
    };
    let error = apply_plan(&os, &plan([203, 0, 113, 5]), Some(&path)).unwrap_err();
    assert!(
        matches!(error, OsProxyError::Route { .. }),
        "persist error expected, got {error:?}"
    );
    assert!(os.live().is_empty(), "mutation must be rolled back");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn existing_route_with_other_target_is_a_conflict_and_rolls_back() {
    let os = Os::default();
    os.put("0.0.0.0/1", Some("10.8.0.1".parse().unwrap()), "utun9");
    let error = apply_plan(&os, &plan([203, 0, 113, 5]), None).unwrap_err();
    match error {
        OsProxyError::RouteConflict {
            destination,
            existing,
        } => {
            assert_eq!(destination, "0.0.0.0/1");
            assert!(existing.contains("utun9"), "{existing}");
        }
        other => panic!("expected RouteConflict, got {other:?}"),
    }
    // Only the foreign route remains; our server host route was rolled back.
    assert_eq!(os.live().len(), 1);
}

#[test]
fn identical_existing_route_is_accepted_as_preexisting_and_kept() {
    let os = Os::default();
    let p = plan([203, 0, 113, 5]);
    let physical = os.physical_default(Some("utun10")).unwrap();
    let host: IpNet = "203.0.113.5/32".parse().unwrap();
    os.put(
        "203.0.113.5/32",
        physical_gateway_for(host.addr(), &physical),
        "en0",
    );
    let snap = apply_plan(&os, &p, None).unwrap();
    let server = snap
        .added_routes
        .iter()
        .find(|e| e.destination == host)
        .unwrap();
    assert!(server.preexisting);
    assert_eq!(server.step, RouteStep::Done);
    restore_plan(&os, &snap).unwrap();
    assert!(os.live().contains(&host));
}

#[test]
fn server_at_physical_gateway_reuses_the_on_link_host_route() {
    let os = Os::default();
    let destination = host_prefix(GW.into());
    os.put(&destination.to_string(), None, "en0");
    let plan = plan(GW.octets());

    let snapshot = apply_plan(&os, &plan, None).unwrap();
    restore_plan(&os, &snapshot).unwrap();

    let server = snapshot
        .added_routes
        .iter()
        .find(|entry| entry.destination == destination)
        .unwrap();
    assert!(server.preexisting);
    assert_eq!(server.gateway, None);
    assert_eq!(os.live(), HashSet::from([destination]));
}

#[test]
fn reapply_with_changed_server_restores_old_snapshot_first() {
    let dir = tmp_dir("reapply");
    let path = dir.join("snap.json");
    let os = Os::default();
    apply_tunnel_routes(&os, &plan([203, 0, 113, 5]), &path).unwrap();
    assert!(os.live().contains(&"203.0.113.5/32".parse().unwrap()));

    let second = apply_tunnel_routes(&os, &plan([198, 51, 100, 7]), &path).unwrap();
    let live = os.live();
    assert!(!live.contains(&"203.0.113.5/32".parse().unwrap()));
    assert!(live.contains(&"198.51.100.7/32".parse().unwrap()));
    assert_eq!(second.plan, Some(plan([198, 51, 100, 7])));
    assert_eq!(
        load_tunnel_snapshot(&path).unwrap().unwrap().plan,
        Some(plan([198, 51, 100, 7]))
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn failed_restore_rewrites_snapshot_with_only_leftovers_and_does_not_brick_apply() {
    let dir = tmp_dir("leftover");
    let path = dir.join("snap.json");
    let os = Os::default();
    apply_tunnel_routes(&os, &plan([203, 0, 113, 5]), &path).unwrap();
    let stuck: IpNet = "203.0.113.5/32".parse().unwrap();
    os.fail_delete.lock().unwrap().insert(stuck);

    let error = restore_tunnel_snapshot_file(&os, &path).unwrap_err();
    let leftover = error.leftover().expect("typed leftover");
    assert_eq!(leftover.len(), 1);
    assert_eq!(leftover[0].destination, stuck);
    let rewritten = load_tunnel_snapshot(&path).unwrap().unwrap();
    assert_eq!(rewritten.added_routes.len(), 1);
    assert_eq!(rewritten.added_routes[0].destination, stuck);

    // The block clears: the next apply (new plan) first retries just the leftover, then applies.
    os.fail_delete.lock().unwrap().clear();
    apply_tunnel_routes(&os, &plan([198, 51, 100, 7]), &path).unwrap();
    assert!(!os.live().contains(&stuck));
    assert!(os.live().contains(&"198.51.100.7/32".parse().unwrap()));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn apply_failure_with_failed_rollback_returns_leftover() {
    let dir = tmp_dir("rollback");
    let path = dir.join("snap.json");
    let os = Os {
        fail_add_at: Some(1),
        ..Os::default()
    };
    let stuck: IpNet = "203.0.113.5/32".parse().unwrap();
    os.fail_delete.lock().unwrap().insert(stuck);

    let error = apply_plan(&os, &plan([203, 0, 113, 5]), Some(&path)).unwrap_err();
    let leftover = error
        .leftover()
        .expect("rollback error must carry leftover");
    assert_eq!(leftover.len(), 1);
    assert_eq!(leftover[0].destination, stuck);
    let persisted = load_tunnel_snapshot(&path).unwrap().unwrap();
    assert_eq!(persisted.added_routes.len(), 1);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn invalid_interface_names_are_rejected_before_any_os_call() {
    let os = Os::default();
    let mut bad = plan([203, 0, 113, 5]);
    bad.tun_interface = "-evil".into();
    let error = apply_plan(&os, &bad, None).unwrap_err();
    assert!(matches!(error, OsProxyError::InvalidInput(_)));
    assert_eq!(os.queried.load(Ordering::SeqCst), 0);
    assert!(os.live().is_empty());
}
