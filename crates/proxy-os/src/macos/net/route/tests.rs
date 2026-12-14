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

const NETWORK_SERVICE_ORDER: &str = "\
An asterisk (*) denotes that a network service is disabled.
(1) USB 10/100/1000 LAN
(Hardware Port: USB 10/100/1000 LAN, Device: en5)

(2) Wi-Fi
(Hardware Port: Wi-Fi, Device: en0)

(*) Disabled Ethernet
(Hardware Port: Ethernet, Device: en6)

(3) Corporate VPN
(Hardware Port: L2TP, Device: )
";

struct StatefulRunner {
    calls: Mutex<Vec<OsCommand>>,
    routes: Mutex<HashMap<String, String>>,
    dns: Mutex<HashMap<String, Vec<String>>>,
    default_v4: String,
    default_interface: String,
    service_order: String,
}

impl StatefulRunner {
    fn new() -> Arc<Self> {
        Self::with_default(DEFAULT_V4, NETWORK_SERVICE_ORDER)
    }

    fn with_default(default_v4: &str, service_order: &str) -> Arc<Self> {
        let (_, iface) = parse_route_get(default_v4).expect("valid default_v4 fixture");
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
            routes: Mutex::new(HashMap::new()),
            dns: Mutex::new(HashMap::new()),
            default_v4: default_v4.into(),
            default_interface: iface.unwrap_or_else(|| "en0".into()),
            service_order: service_order.into(),
        })
    }

    fn state(&self) -> (HashSet<Vec<String>>, HashMap<String, Vec<String>>) {
        let keys = self
            .routes
            .lock()
            .unwrap()
            .keys()
            .map(|key| vec![key.clone()])
            .collect();
        (keys, self.dns.lock().unwrap().clone())
    }
    fn handle_route(&self, program: &str, owned: &[String]) -> Result<String, OsProxyError> {
        let subcmd = owned.get(1).map(String::as_str);
        match subcmd {
            Some("get") => self.handle_route_get(owned),
            Some("add") => self.handle_route_add(program, owned),
            Some("delete") => self.handle_route_delete(program, owned),
            _ => Ok(String::new()),
        }
    }

    fn handle_route_get(&self, owned: &[String]) -> Result<String, OsProxyError> {
        if owned.last().map(String::as_str) == Some("default") {
            if owned.iter().any(|arg| arg == "-inet6") {
                return Err(OsProxyError::OperationFailed("no inet6 default".into()));
            }
            return Ok(self.default_v4.clone());
        }
        let key = route_destination_key(owned);
        let routes = self.routes.lock().unwrap();
        Ok(routes
            .get(&key)
            .cloned()
            .unwrap_or_else(|| self.default_v4.clone()))
    }

    fn handle_route_add(&self, program: &str, owned: &[String]) -> Result<String, OsProxyError> {
        let key = route_destination_key(owned);
        let mut routes = self.routes.lock().unwrap();
        if routes.contains_key(&key) {
            return Err(OsProxyError::command(
                program,
                crate::error::CommandFailureKind::Exited(1),
                "exited",
                "File exists",
            ));
        }
        routes.insert(
            key,
            format_route_get_for_add(owned, &self.default_interface),
        );
        Ok(String::new())
    }

    fn handle_route_delete(&self, program: &str, owned: &[String]) -> Result<String, OsProxyError> {
        let key = route_destination_key(owned);
        let mut routes = self.routes.lock().unwrap();
        if routes.remove(&key).is_none() {
            return Err(OsProxyError::command(
                program,
                crate::error::CommandFailureKind::Exited(1),
                "exited",
                "not in table",
            ));
        }
        Ok(String::new())
    }

    fn handle_networksetup(&self, args: &[&str]) -> Result<String, OsProxyError> {
        match args.first().copied() {
            Some("-listnetworkserviceorder") => Ok(self.service_order.clone()),
            Some("-getdnsservers") => {
                let service = args.get(1).copied().unwrap_or_default();
                let dns = self.dns.lock().unwrap();
                match dns.get(service) {
                    Some(servers) if !servers.is_empty() => Ok(servers.join("\n")),
                    _ => Ok(format!("There aren't any DNS Servers set on {service}.\n")),
                }
            }
            Some("-setdnsservers") => {
                let service = args.get(1).copied().unwrap_or_default().to_string();
                let servers = args
                    .iter()
                    .skip(2)
                    .filter(|arg| !arg.eq_ignore_ascii_case("Empty"))
                    .map(|arg| (*arg).to_string())
                    .collect();
                self.dns.lock().unwrap().insert(service, servers);
                Ok(String::new())
            }
            _ => Ok(String::new()),
        }
    }
}

impl CommandRunner for StatefulRunner {
    fn run(&self, program: &str, args: &[&str]) -> Result<String, OsProxyError> {
        let owned: Vec<String> = args.iter().map(|arg| (*arg).to_string()).collect();
        self.calls
            .lock()
            .unwrap()
            .push(OsCommand::new(program, owned.clone()));
        match program {
            ROUTE => self.handle_route(program, &owned),
            NETWORKSETUP => self.handle_networksetup(args),
            _ => Ok(String::new()),
        }
    }
}

fn format_route_get_for_add(args: &[String], physical_iface: &str) -> String {
    let dest_raw = route_destination_key(args);
    let is_host = args.iter().any(|arg| arg == "-host");
    let is_reject = args.iter().any(|arg| arg == "-reject");
    let (destination, mask_line) = if is_host {
        (dest_raw, String::new())
    } else {
        let net: ipnet::IpNet = dest_raw.parse().expect("valid net in add args");
        (
            net.addr().to_string(),
            format!("       mask: {}\n", net.netmask()),
        )
    };
    let (gateway, interface) = if let Some(pos) = args.iter().position(|arg| arg == "-interface") {
        (String::new(), format!("  interface: {}\n", args[pos + 1]))
    } else {
        let gw = args
            .iter()
            .rev()
            .find(|arg| *arg != "-reject")
            .cloned()
            .unwrap_or_default();
        let iface = if is_reject { "lo0" } else { physical_iface };
        (
            format!("    gateway: {gw}\n"),
            format!("  interface: {iface}\n"),
        )
    };
    let flags = if is_reject {
        "      flags: <UP,GATEWAY,REJECT,DONE,STATIC>\n"
    } else {
        "      flags: <UP,GATEWAY,DONE,STATIC>\n"
    };
    format!("destination: {destination}\n{mask_line}{gateway}{interface}{flags}")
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
    let runner = StatefulRunner::new();
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());
    let snap = adapter.apply(&sample_plan()).unwrap();
    assert_eq!(snap.physical.interface, "en0");
    assert!(matches!(snap.dns, DnsSnapshot::Macos { .. }));

    let calls = runner.calls.lock().unwrap().clone();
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

fn sample_host_entry() -> RouteEntry {
    RouteEntry {
        destination: "203.0.113.5/32".parse().unwrap(),
        gateway: Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1))),
        interface: Some("en0".into()),
        metric: None,
        preexisting: false,
        blackhole: false,
        step: crate::route::RouteStep::Pending,
    }
}

#[test]
fn add_route_fails_when_exit_zero_leaves_route_absent() {
    let runner = MockRunner::new(vec![Ok(String::new()), Ok(DEFAULT_V4.into())]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());

    let error = adapter.add_route(&sample_host_entry()).unwrap_err();

    assert!(matches!(
        error,
        OsProxyError::Route {
            operation: RouteOperation::Apply,
            ..
        }
    ));
    assert_eq!(
        runner.calls(),
        vec![
            OsCommand::new(ROUTE, ["-n", "add", "-host", "203.0.113.5", "192.168.1.1"]),
            OsCommand::new(ROUTE, ["-n", "get", "-host", "203.0.113.5"]),
        ]
    );
}

#[test]
fn add_route_fails_when_exit_zero_finds_conflicting_route() {
    let conflicting = "destination: 203.0.113.5\n    gateway: 10.9.9.1\n  interface: en1\n";
    let runner = MockRunner::new(vec![Ok(String::new()), Ok(conflicting.into())]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());

    let error = adapter.add_route(&sample_host_entry()).unwrap_err();

    assert!(matches!(
        error,
        OsProxyError::Route {
            operation: RouteOperation::Apply,
            ..
        }
    ));
    assert!(error.to_string().contains("10.9.9.1"), "{error}");
    assert_eq!(
        runner.calls(),
        vec![
            OsCommand::new(ROUTE, ["-n", "add", "-host", "203.0.113.5", "192.168.1.1"]),
            OsCommand::new(ROUTE, ["-n", "get", "-host", "203.0.113.5"]),
        ]
    );
}

#[test]
fn add_route_succeeds_when_exit_zero_is_confirmed_by_query() {
    let installed = "destination: 203.0.113.5\n    gateway: 192.168.1.1\n  interface: en0\n";
    let runner = MockRunner::new(vec![Ok(String::new()), Ok(installed.into())]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());

    let outcome = adapter.add_route(&sample_host_entry()).unwrap();

    assert_eq!(outcome, RouteApplyResult::Added);
    assert_eq!(
        runner.calls(),
        vec![
            OsCommand::new(ROUTE, ["-n", "add", "-host", "203.0.113.5", "192.168.1.1"]),
            OsCommand::new(ROUTE, ["-n", "get", "-host", "203.0.113.5"]),
        ]
    );
}

#[test]
fn delete_route_fails_when_exit_zero_leaves_matching_route_present() {
    let still_present = "destination: 203.0.113.5\n    gateway: 192.168.1.1\n  interface: en0\n";
    let runner = MockRunner::new(vec![Ok(String::new()), Ok(still_present.into())]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());

    let error = adapter.delete_route(&sample_host_entry()).unwrap_err();

    assert!(matches!(
        error,
        OsProxyError::Route {
            operation: RouteOperation::Restore,
            ..
        }
    ));
    assert_eq!(
        runner.calls(),
        vec![
            OsCommand::new(ROUTE, ["-n", "delete", "-host", "203.0.113.5"]),
            OsCommand::new(ROUTE, ["-n", "get", "-host", "203.0.113.5"]),
        ]
    );
}

#[test]
fn delete_route_succeeds_when_exit_zero_removes_route() {
    let runner = MockRunner::new(vec![Ok(String::new()), Ok(DEFAULT_V4.into())]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());

    let outcome = adapter.delete_route(&sample_host_entry()).unwrap();

    assert_eq!(outcome, RouteDeleteResult::Deleted);
    assert_eq!(
        runner.calls(),
        vec![
            OsCommand::new(ROUTE, ["-n", "delete", "-host", "203.0.113.5"]),
            OsCommand::new(ROUTE, ["-n", "get", "-host", "203.0.113.5"]),
        ]
    );
}

#[test]
fn parse_network_service_maps_active_ethernet_device() {
    let service = parse_network_service_for_device(NETWORK_SERVICE_ORDER, "en5");

    assert_eq!(service.as_deref(), Some("USB 10/100/1000 LAN"));
}

#[test]
fn parse_network_service_skips_disabled_entry() {
    let service = parse_network_service_for_device(NETWORK_SERVICE_ORDER, "en6");

    assert_eq!(service, None);
}

#[test]
fn parse_network_service_ignores_empty_device_and_unmatched_interface() {
    assert_eq!(
        parse_network_service_for_device(NETWORK_SERVICE_ORDER, ""),
        None
    );
    assert_eq!(
        parse_network_service_for_device(NETWORK_SERVICE_ORDER, "en9"),
        None
    );
}

#[test]
fn apply_plan_overrides_and_restores_active_ethernet_dns_service() {
    let default_en5 = "\
   route to: default
destination: default
       mask: default
    gateway: 192.168.1.1
  interface: en5
";
    let runner = StatefulRunner::with_default(default_en5, NETWORK_SERVICE_ORDER);
    runner
        .dns
        .lock()
        .unwrap()
        .insert("USB 10/100/1000 LAN".into(), vec!["9.9.9.9".into()]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());
    let mut plan = sample_plan();
    plan.managed_services = vec!["Wi-Fi".into()];

    let snap = adapter.apply(&plan).unwrap();

    let DnsSnapshot::Macos { services } = &snap.dns else {
        panic!("expected macos dns snapshot");
    };
    assert_eq!(services[0].name, "USB 10/100/1000 LAN");
    assert_eq!(
        runner.dns.lock().unwrap().get("USB 10/100/1000 LAN"),
        Some(&vec!["1.1.1.1".to_string(), "8.8.8.8".to_string()])
    );

    adapter.restore(&snap).unwrap();

    assert_eq!(
        runner.dns.lock().unwrap().get("USB 10/100/1000 LAN"),
        Some(&vec!["9.9.9.9".to_string()])
    );
}

#[test]
fn apply_plan_leaves_dns_empty_when_active_uplink_has_no_network_service() {
    let default_en9 = "\
   route to: default
destination: default
       mask: default
    gateway: 192.168.1.1
  interface: en9
";
    let runner = StatefulRunner::with_default(default_en9, NETWORK_SERVICE_ORDER);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());
    let mut plan = sample_plan();
    plan.managed_services = vec!["Wi-Fi".into()];

    let snap = adapter.apply(&plan).unwrap();

    assert_eq!(snap.dns, DnsSnapshot::Empty);
    let calls = runner.calls.lock().unwrap().clone();
    assert!(!calls.iter().any(|cmd| {
        cmd.program == NETWORKSETUP
            && matches!(
                cmd.args.first().map(String::as_str),
                Some("-getdnsservers" | "-setdnsservers")
            )
    }));
}
