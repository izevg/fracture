use std::collections::{HashMap, HashSet, VecDeque};
use std::net::Ipv4Addr;
use std::sync::Mutex;

use super::*;
use crate::macos::command::CommandRunner;
use crate::route::{TunnelRouteSnapshot, TunnelSnapshotState, TUNNEL_SNAPSHOT_VERSION};

const DEFAULT_V4: &str = "\
   route to: default
destination: default
       mask: default
    gateway: 192.168.1.1
  interface: en0
";

const DEFAULT_V6_SCOPED: &str = "\
   route to: default
destination: default
       mask: default
    gateway: fe80::1%en0
  interface: en0
";

const NETSTAT_V4_TUN_FIRST: &str = "\
Routing tables

Internet:
Destination        Gateway            Flags               Netif Expire
default            192.168.1.1        UGSc                utun10
default            192.168.1.1        UGSc                   en0
";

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
    calls: Mutex<Vec<OsCommand>>,
    routes: Mutex<HashSet<Vec<String>>>,
    dns: Mutex<HashMap<String, Vec<String>>>,
}

impl StatefulRunner {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
            routes: Mutex::new(HashSet::new()),
            dns: Mutex::new(HashMap::new()),
        })
    }

    fn state(&self) -> (HashSet<Vec<String>>, HashMap<String, Vec<String>>) {
        (
            self.routes.lock().unwrap().clone(),
            self.dns.lock().unwrap().clone(),
        )
    }
}

impl CommandRunner for StatefulRunner {
    fn run(&self, program: &str, args: &[&str]) -> Result<String, OsProxyError> {
        let owned: Vec<String> = args.iter().map(|arg| (*arg).to_string()).collect();
        self.calls
            .lock()
            .unwrap()
            .push(OsCommand::new(program, owned.clone()));

        if program == ROUTE && args.get(1).copied() == Some("get") {
            return Ok(DEFAULT_V4.into());
        }
        if program == ROUTE && args.get(1).copied() == Some("add") {
            let key = route_destination_key(&owned);
            let mut routes = self.routes.lock().unwrap();
            if !routes.insert(vec![key]) {
                return Err(OsProxyError::command(
                    program,
                    crate::error::CommandFailureKind::Exited(1),
                    "exited",
                    "File exists",
                ));
            }
            return Ok(String::new());
        }
        if program == ROUTE && args.get(1).copied() == Some("delete") {
            let key = route_destination_key(&owned);
            let mut routes = self.routes.lock().unwrap();
            if !routes.remove(&vec![key]) {
                return Err(OsProxyError::command(
                    program,
                    crate::error::CommandFailureKind::Exited(1),
                    "exited",
                    "not in table",
                ));
            }
            return Ok(String::new());
        }
        if program == NETWORKSETUP && args.first().copied() == Some("-getdnsservers") {
            let service = args.get(1).copied().unwrap_or_default();
            let dns = self.dns.lock().unwrap();
            return match dns.get(service) {
                Some(servers) if !servers.is_empty() => Ok(servers.join("\n")),
                _ => Ok("There aren't any DNS Servers set on Wi-Fi.\n".into()),
            };
        }
        if program == NETWORKSETUP && args.first().copied() == Some("-setdnsservers") {
            let service = args.get(1).copied().unwrap_or_default().to_string();
            let servers = args
                .iter()
                .skip(2)
                .filter(|arg| !arg.eq_ignore_ascii_case("Empty"))
                .map(|arg| (*arg).to_string())
                .collect();
            self.dns.lock().unwrap().insert(service, servers);
            return Ok(String::new());
        }
        Ok(String::new())
    }
}

fn route_destination_key(args: &[String]) -> String {
    args.windows(2)
        .find(|pair| pair[0] == "-host" || pair[0] == "-net")
        .map(|pair| pair[1].clone())
        .unwrap_or_default()
}

fn sample_plan() -> TunnelRoutePlan {
    TunnelRoutePlan {
        tun_interface: "utun10".into(),
        server_ips: vec![IpAddr::V4(Ipv4Addr::new(203, 0, 113, 5))],
        dns_servers: vec![
            IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)),
            IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8)),
        ],
        ipv6: true,
        bypass_cidrs: vec!["10.0.0.0/8".parse().unwrap()],
        managed_services: vec!["Wi-Fi".into()],
    }
}

fn sample_physical() -> PhysicalRoute {
    PhysicalRoute {
        interface: "en0".into(),
        gateway_v4: Some(Ipv4Addr::new(192, 168, 1, 1)),
        gateway_v6: None,
    }
}

#[test]
fn parse_route_get_default() {
    let (gateway, interface) = parse_route_get(DEFAULT_V4).unwrap();
    assert_eq!(gateway, Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1))));
    assert_eq!(interface.as_deref(), Some("en0"));
}

#[test]
fn parse_route_get_strips_ipv6_scope() {
    let (gateway, interface) = parse_route_get(DEFAULT_V6_SCOPED).unwrap();
    assert_eq!(gateway, Some("fe80::1".parse::<IpAddr>().unwrap()));
    assert_eq!(interface.as_deref(), Some("en0"));
}

#[test]
fn parse_netstat_skips_tun_default() {
    let candidates = parse_netstat_defaults(NETSTAT_V4_TUN_FIRST);
    let chosen = select_physical_default(&candidates, Some("utun10")).unwrap();
    assert_eq!(chosen.interface, "en0");
}

#[test]
fn apply_argv_golden_ipv6_disabled_rejects() {
    let mut plan = sample_plan();
    plan.ipv6 = false;
    let argv: Vec<Vec<String>> = plan_macos_apply_commands(&plan, &sample_physical())
        .into_iter()
        .map(|cmd| cmd.args)
        .collect();
    for dest in ["::/1", "8000::/1"] {
        let args = argv
            .iter()
            .find(|args| args.contains(&dest.to_string()))
            .unwrap_or_else(|| panic!("no argv for {dest}"));
        assert_eq!(
            args,
            &["-n", "add", "-inet6", "-net", dest, "::1", "-reject"]
        );
    }
}

#[test]
fn link_local_v6_gateway_keeps_scope_in_argv() {
    let entry = RouteEntry {
        destination: "2001:db8::5/128".parse().unwrap(),
        gateway: Some("fe80::1".parse().unwrap()),
        interface: Some("en0".into()),
        metric: None,
        preexisting: false,
        blackhole: false,
        step: crate::route::RouteStep::Pending,
    };
    assert_eq!(
        macos_add_entry(&entry).args,
        ["-n", "add", "-inet6", "-host", "2001:db8::5", "fe80::1%en0"]
    );
    let global = RouteEntry {
        gateway: Some("2001:db8::1".parse().unwrap()),
        ..entry
    };
    assert!(macos_add_entry(&global)
        .args
        .contains(&"2001:db8::1".to_string()));
}

#[test]
fn route_get_exact_requires_same_prefix() {
    let hit = "   route to: 0.0.0.0\ndestination: 0.0.0.0\n       mask: 128.0.0.0\n    gateway: 10.0.0.1\n  interface: utun9\n      flags: <UP,GATEWAY,DONE,STATIC>\n";
    let wanted: ipnet::IpNet = "0.0.0.0/1".parse().unwrap();
    let found = parse_route_get_exact(hit, wanted).unwrap();
    assert_eq!(found.interface.as_deref(), Some("utun9"));
    assert_eq!(found.gateway, Some("10.0.0.1".parse().unwrap()));
    // A broader default route is not an exact match for /1.
    let default =
        "destination: default\n       mask: default\n    gateway: 10.0.0.1\n  interface: en0\n";
    assert!(parse_route_get_exact(default, wanted).is_none());
    // Host route prints no mask.
    let host = "destination: 203.0.113.5\n    gateway: 10.0.0.1\n  interface: en0\n";
    assert!(parse_route_get_exact(host, "203.0.113.5/32".parse().unwrap()).is_some());
    let reject = "destination: ::\n       mask: 8000::\n    gateway: ::1\n  interface: lo0\n      flags: <UP,GATEWAY,REJECT,DONE,STATIC>\n";
    assert!(
        parse_route_get_exact(reject, "::/1".parse().unwrap())
            .unwrap()
            .blackhole
    );
}

#[test]
fn apply_argv_golden() {
    let plan = sample_plan();
    let physical = sample_physical();
    let commands = plan_macos_apply_commands(&plan, &physical);
    let argv: Vec<Vec<String>> = commands.into_iter().map(|cmd| cmd.args).collect();
    assert_eq!(
        argv,
        vec![
            vec![
                "-n".to_string(),
                "add".to_string(),
                "-host".to_string(),
                "203.0.113.5".to_string(),
                "192.168.1.1".to_string(),
            ],
            vec![
                "-n".to_string(),
                "add".to_string(),
                "-net".to_string(),
                "10.0.0.0/8".to_string(),
                "192.168.1.1".to_string(),
            ],
            vec![
                "-n".to_string(),
                "add".to_string(),
                "-net".to_string(),
                "0.0.0.0/1".to_string(),
                "-interface".to_string(),
                "utun10".to_string(),
            ],
            vec![
                "-n".to_string(),
                "add".to_string(),
                "-net".to_string(),
                "128.0.0.0/1".to_string(),
                "-interface".to_string(),
                "utun10".to_string(),
            ],
            vec![
                "-n".to_string(),
                "add".to_string(),
                "-inet6".to_string(),
                "-net".to_string(),
                "::/1".to_string(),
                "-interface".to_string(),
                "utun10".to_string(),
            ],
            vec![
                "-n".to_string(),
                "add".to_string(),
                "-inet6".to_string(),
                "-net".to_string(),
                "8000::/1".to_string(),
                "-interface".to_string(),
                "utun10".to_string(),
            ],
        ]
    );

    let dns = plan_macos_dns_apply_commands(&plan);
    assert_eq!(
        dns[0].args,
        vec![
            "-setdnsservers".to_string(),
            "Wi-Fi".to_string(),
            "1.1.1.1".to_string(),
            "8.8.8.8".to_string(),
        ]
    );
}

#[test]
fn apply_and_restore_with_fake_runner() {
    let runner = MockRunner::new(vec![
        Ok(DEFAULT_V4.into()),
        Err(OsProxyError::OperationFailed("no inet6 default".into())),
        Ok("There aren't any DNS Servers set on Wi-Fi.\n".into()),
        Ok(String::new()),
        Ok(String::new()),
        Ok(String::new()),
        Ok(String::new()),
        Ok(String::new()),
        Ok(String::new()),
        Ok(String::new()),
    ]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());
    let snap = adapter.apply(&sample_plan()).unwrap();
    assert_eq!(snap.physical.interface, "en0");
    assert!(matches!(snap.dns, DnsSnapshot::Macos { .. }));

    let calls = runner.calls();
    assert_eq!(
        calls
            .iter()
            .find(|cmd| cmd.args.first().map(String::as_str) == Some("-setdnsservers"))
            .map(|cmd| cmd.args.clone())
            .unwrap(),
        vec![
            "-setdnsservers".to_string(),
            "Wi-Fi".to_string(),
            "1.1.1.1".to_string(),
            "8.8.8.8".to_string(),
        ]
    );
}

#[test]
fn apply_twice_is_idempotent_state_machine() {
    let runner = StatefulRunner::new();
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());
    let plan = sample_plan();

    let first_snap = adapter.apply(&plan).unwrap();
    let after_first = runner.state();
    adapter.apply(&plan).unwrap();
    let after_second = runner.state();
    assert_eq!(after_first, after_second);

    adapter.restore(&first_snap).unwrap();
    let (routes, dns) = runner.state();
    assert!(routes.is_empty());
    assert_eq!(dns.get("Wi-Fi").map(Vec::as_slice), Some(&[][..]));
}

#[test]
fn restore_empty_snapshot_is_noop() {
    let runner = MockRunner::new(vec![]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());
    adapter
        .restore(&TunnelRouteSnapshot {
            version: TUNNEL_SNAPSHOT_VERSION,
            physical: sample_physical(),
            added_routes: vec![],
            dns: DnsSnapshot::Empty,
            created_at_ms: 0,
            state: TunnelSnapshotState::Applied,
            plan: None,
        })
        .unwrap();
    assert!(runner.calls().is_empty());
}

#[test]
fn restore_dns_continues_past_failure_and_skips_gone_service() {
    let runner = MockRunner::new(vec![
        Err(OsProxyError::OperationFailed("boom".into())),
        Ok("Gone is not a recognized network service.".into()),
        Ok(String::new()),
    ]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());
    let svc = |name: &str| MacosDnsServiceSnapshot {
        name: name.into(),
        servers: vec![],
    };
    let result = adapter.restore_dns(&DnsSnapshot::Macos {
        services: vec![svc("A"), svc("Gone"), svc("B")],
    });
    assert!(result.is_err());
    assert_eq!(runner.calls().len(), 3, "every service attempted");
}

#[test]
fn capture_skips_gone_service_and_apply_touches_only_captured() {
    let runner = MockRunner::new(vec![
        Ok("Ghost is not a recognized network service.".into()),
        Ok("There aren't any DNS Servers set on Wi-Fi.\n".into()),
        Ok(String::new()),
    ]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());
    let mut plan = sample_plan();
    plan.managed_services = vec!["Ghost".into(), "Wi-Fi".into()];
    let captured = adapter.capture_dns(&plan).unwrap();
    let DnsSnapshot::Macos { services } = &captured else {
        panic!("expected macos snapshot");
    };
    assert_eq!(services.len(), 1);
    adapter.apply_dns(&plan, &captured).unwrap();
    let sets: Vec<_> = runner
        .calls()
        .into_iter()
        .filter(|cmd| cmd.args.first().map(String::as_str) == Some("-setdnsservers"))
        .collect();
    assert_eq!(sets.len(), 1);
    assert_eq!(sets[0].args[1], "Wi-Fi");
}

#[test]
fn capture_is_empty_without_dns_servers() {
    let runner = MockRunner::new(vec![]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());
    let mut plan = sample_plan();
    plan.managed_services = vec!["Wi-Fi".into()];
    plan.dns_servers = vec![];
    assert!(matches!(
        adapter.capture_dns(&plan).unwrap(),
        DnsSnapshot::Empty
    ));
    assert!(runner.calls().is_empty());
}

#[test]
fn capture_is_empty_when_all_services_gone() {
    let runner = MockRunner::new(vec![
        Ok("Ghost is not a recognized network service.".into()),
        Ok("Phantom is not a recognized network service.".into()),
    ]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner);
    let mut plan = sample_plan();
    plan.managed_services = vec!["Ghost".into(), "Phantom".into()];
    assert!(matches!(
        adapter.capture_dns(&plan).unwrap(),
        DnsSnapshot::Empty
    ));
}

/// Canon proxy-no-net window C: IPsec VPN unscoped default, en0 interface-scoped,
/// bridge100 a scoped reject route of a VM bridge.
const NETSTAT_V4_IPSEC_BRIDGE: &str = "\
Routing tables

Internet:
Destination        Gateway            Flags               Netif Expire
default            10.8.0.1           UGScg             ipsec0
default            192.168.1.1        UGScIg              en0
default            link#22            UCSIg           bridge100      !
";

#[test]
fn physical_default_prefers_unscoped_vpn_never_bridge() {
    let candidates = parse_netstat_defaults(NETSTAT_V4_IPSEC_BRIDGE);
    assert!(candidates.iter().all(|c| c.interface != "bridge100"));
    let chosen = select_physical_default(&candidates, Some("utun10")).unwrap();
    assert_eq!(chosen.interface, "ipsec0");
}

#[test]
fn physical_default_falls_back_to_en0_without_vpn() {
    let candidates = parse_netstat_defaults(
        "default 192.168.1.1 UGScIg en0\ndefault link#22 UCSIg bridge100 !\n",
    );
    let chosen = select_physical_default(&candidates, None).unwrap();
    assert_eq!(chosen.interface, "en0");
}

#[test]
fn ipv6_default_uses_the_selected_uplinks_scoped_gateway() {
    let runner = MockRunner::new(vec![
        Ok(DEFAULT_V4.into()),
        Ok("gateway: fe80::8%utun8\ninterface: utun8\n".into()),
        Ok("default fe80::8%utun8 UGScg utun8\ndefault fe80::1%en0 UGScIg en0\n".into()),
    ]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner);

    let physical = adapter.physical_default(Some("utun10")).unwrap();

    assert_eq!(physical.interface, "en0");
    assert_eq!(physical.gateway_v6, Some("fe80::1".parse().unwrap()));
}

#[test]
fn ipv6_default_on_another_interface_leaves_the_selected_vpn_gateway_empty() {
    let runner = MockRunner::new(vec![
        Ok("destination: default\ninterface: ipsec0\n".into()),
        Ok("gateway: fe80::8%utun8\ninterface: utun8\n".into()),
        Ok("default fe80::8%utun8 UGScg utun8\ndefault fe80::1%en0 UGScIg en0\n".into()),
    ]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner);

    let physical = adapter.physical_default(Some("utun10")).unwrap();

    assert_eq!(physical.interface, "ipsec0");
    assert_eq!(physical.gateway_v6, None);
}

#[test]
fn ipv6_default_on_the_selected_vpn_is_preserved() {
    let runner = MockRunner::new(vec![
        Ok("destination: default\ninterface: ipsec0\n".into()),
        Ok("gateway: fe80::1%ipsec0\ninterface: ipsec0\n".into()),
    ]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner);

    let physical = adapter.physical_default(Some("utun10")).unwrap();

    assert_eq!(physical.interface, "ipsec0");
    assert_eq!(physical.gateway_v6, Some("fe80::1".parse().unwrap()));
}

#[test]
fn non_physical_families_are_rejected_even_without_flags() {
    use crate::route::is_physical_candidate;
    for name in ["bridge100", "awdl0", "llw0", "anpi1", "ap1", "lo0"] {
        assert!(!is_physical_candidate(name), "{name}");
    }
    for name in ["en0", "ipsec0", "utun4", "Ethernet 2", "eth0", "wlan0"] {
        assert!(is_physical_candidate(name), "{name}");
    }
}
