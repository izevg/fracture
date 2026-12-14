use std::collections::VecDeque;
use std::net::Ipv4Addr;
use std::sync::Mutex;

use super::*;
use crate::error::{CommandFailureKind, RouteErrorKind};
use crate::macos::command::{CommandOutput, CommandRunner};
use crate::route::{
    apply_tunnel_routes, load_tunnel_snapshot, restore_tunnel_snapshot_file, save_tunnel_snapshot,
    RouteStep, TunnelRouteSnapshot, TunnelSnapshotState, TUNNEL_SNAPSHOT_VERSION,
};

const DEFAULT_V4: &str =
    "   route to: default\ndestination: default\n       mask: default\n    gateway: 192.168.1.1\n  interface: en0\n";
const DEFAULT_V4_EN5: &str =
    "   route to: default\ndestination: default\n       mask: default\n    gateway: 192.168.1.1\n  interface: en5\n";
const DEFAULT_V4_EN9: &str =
    "   route to: default\ndestination: default\n       mask: default\n    gateway: 192.168.1.1\n  interface: en9\n";
const DEFAULT_V6_SCOPED: &str =
    "   route to: default\ndestination: default\n       mask: default\n    gateway: fe80::1%en0\n  interface: en0\n";
const NOT_IN_TABLE_STDERR: &str = "route: writing to routing socket: not in table\n";

const NETSTAT_V4_TUN_FIRST: &str = "\
Routing tables

Internet:
Destination        Gateway            Flags               Netif Expire
default            192.168.1.1        UGSc                utun10
default            192.168.1.1        UGSc                   en0
";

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

const ROUTE_HOST_203_EN0: &str =
    "destination: 203.0.113.5\n    gateway: 192.168.1.1\n  interface: en0\n      flags: <UP,GATEWAY,HOST,DONE,STATIC>\n";
const ROUTE_HOST_203_EN5: &str =
    "destination: 203.0.113.5\n    gateway: 192.168.1.1\n  interface: en5\n      flags: <UP,GATEWAY,HOST,DONE,STATIC>\n";
const ROUTE_HOST_203_CONFLICT: &str =
    "destination: 203.0.113.5\n    gateway: 10.9.9.1\n  interface: en1\n      flags: <UP,GATEWAY,HOST,DONE,STATIC>\n";
const ROUTE_BYPASS_10_EN0: &str =
    "destination: 10.0.0.0\n       mask: 255.0.0.0\n    gateway: 192.168.1.1\n  interface: en0\n      flags: <UP,GATEWAY,DONE,STATIC>\n";
const ROUTE_V4_LOWER_UTUN10: &str =
    "destination: 0.0.0.0\n       mask: 128.0.0.0\n  interface: utun10\n      flags: <UP,DONE,STATIC>\n";
const ROUTE_V4_UPPER_UTUN10: &str =
    "destination: 128.0.0.0\n       mask: 128.0.0.0\n  interface: utun10\n      flags: <UP,DONE,STATIC>\n";
const ROUTE_V6_LOWER_UTUN10: &str =
    "destination: ::\n       mask: 8000::\n  interface: utun10\n      flags: <UP,DONE,STATIC>\n";
const ROUTE_V6_UPPER_UTUN10: &str =
    "destination: 8000::\n       mask: 8000::\n  interface: utun10\n      flags: <UP,DONE,STATIC>\n";
const ROUTE_V6_LOWER_REJECT: &str =
    "destination: ::\n       mask: 8000::\n    gateway: ::1\n  interface: lo0\n      flags: <UP,GATEWAY,REJECT,DONE,STATIC>\n";
const ROUTE_V6_UPPER_REJECT: &str =
    "destination: 8000::\n       mask: 8000::\n    gateway: ::1\n  interface: lo0\n      flags: <UP,GATEWAY,REJECT,DONE,STATIC>\n";

type ScriptStep = (OsCommand, Result<CommandOutput, OsProxyError>);

/// Strict ordered command-keyed fixture runner with zero branching: every command must
/// match the next expected `(OsCommand, Result)` pair, and mismatch or exhaustion panics
/// distinctively instead of returning an ordinary `OsProxyError`.
struct ScriptedRunner {
    calls: Mutex<Vec<OsCommand>>,
    steps: Mutex<VecDeque<ScriptStep>>,
}

impl ScriptedRunner {
    fn new(steps: Vec<ScriptStep>) -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
            steps: Mutex::new(steps.into()),
        })
    }

    fn calls(&self) -> Vec<OsCommand> {
        self.calls.lock().unwrap().clone()
    }

    fn remaining(&self) -> usize {
        self.steps.lock().unwrap().len()
    }
}

impl CommandRunner for ScriptedRunner {
    fn run(&self, program: &str, args: &[&str]) -> Result<String, OsProxyError> {
        self.run_with_stderr(program, args)
            .map(|output| output.stdout)
    }

    fn run_with_stderr(&self, program: &str, args: &[&str]) -> Result<CommandOutput, OsProxyError> {
        let actual = OsCommand::new(program, args.iter().copied());
        self.calls.lock().unwrap().push(actual.clone());
        let (expected, response) = self
            .steps
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| panic!("unexpected extra command: {actual:?}"));
        assert_eq!(actual, expected, "unexpected command");
        response
    }
}

fn ok_step(program: &str, args: &[&str], stdout: &str) -> ScriptStep {
    ok_streams(program, args, stdout, "")
}

fn ok_streams(program: &str, args: &[&str], stdout: &str, stderr: &str) -> ScriptStep {
    (
        OsCommand::new(program, args.iter().copied()),
        Ok(CommandOutput {
            stdout: stdout.into(),
            stderr: stderr.into(),
        }),
    )
}

fn err_step(program: &str, args: &[&str], error: OsProxyError) -> ScriptStep {
    (OsCommand::new(program, args.iter().copied()), Err(error))
}

fn step_commands(steps: &[ScriptStep]) -> Vec<OsCommand> {
    steps.iter().map(|(cmd, _)| cmd.clone()).collect()
}

fn route_exit_err(stderr: &str) -> OsProxyError {
    OsProxyError::command(ROUTE, CommandFailureKind::Exited(1), "exited", stderr)
}

fn no_v6_default_err() -> OsProxyError {
    OsProxyError::OperationFailed("no inet6 default".into())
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

fn minimal_v4_plan(managed_services: Vec<String>, dns_servers: Vec<IpAddr>) -> TunnelRoutePlan {
    TunnelRoutePlan {
        tun_interface: "utun10".into(),
        server_ips: vec![IpAddr::V4(Ipv4Addr::new(203, 0, 113, 5))],
        dns_servers,
        ipv6: false,
        bypass_cidrs: vec![],
        managed_services,
    }
}

fn sample_physical() -> PhysicalRoute {
    PhysicalRoute {
        interface: "en0".into(),
        gateway_v4: Some(Ipv4Addr::new(192, 168, 1, 1)),
        gateway_v6: None,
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
        step: RouteStep::Pending,
    }
}

fn sample_bypass_entry() -> RouteEntry {
    RouteEntry {
        destination: "10.0.0.0/8".parse().unwrap(),
        gateway: Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1))),
        interface: Some("en0".into()),
        metric: None,
        preexisting: false,
        blackhole: false,
        step: RouteStep::Done,
    }
}

fn snapshot_with_single_route(entry: RouteEntry) -> TunnelRouteSnapshot {
    TunnelRouteSnapshot {
        version: TUNNEL_SNAPSHOT_VERSION,
        physical: sample_physical(),
        added_routes: vec![entry],
        dns: DnsSnapshot::Empty,
        created_at_ms: 0,
        state: TunnelSnapshotState::Applied,
        plan: None,
    }
}

/// Real macOS `/sbin/route -n get -net <split>` exits 0 with empty stdout and
/// `"route: writing to routing socket: not in table\n"` on stderr when absent.
fn absent_split_get(args: &[&str]) -> ScriptStep {
    ok_streams(ROUTE, args, "", NOT_IN_TABLE_STDERR)
}

fn route_add_triplet(
    preflight: ScriptStep,
    add_args: &[&str],
    get_args: &[&str],
    installed: &str,
) -> [ScriptStep; 3] {
    [
        preflight,
        ok_step(ROUTE, add_args, ""),
        ok_step(ROUTE, get_args, installed),
    ]
}

fn route_delete_pair(del_args: &[&str], post_get: ScriptStep) -> [ScriptStep; 2] {
    [ok_step(ROUTE, del_args, ""), post_get]
}

fn host_add_steps(host_fixture: &str) -> [ScriptStep; 3] {
    route_add_triplet(
        ok_step(ROUTE, &["-n", "get", "-host", "203.0.113.5"], DEFAULT_V4),
        &["-n", "add", "-host", "203.0.113.5", "192.168.1.1"],
        &["-n", "get", "-host", "203.0.113.5"],
        host_fixture,
    )
}

fn host_delete_steps() -> [ScriptStep; 2] {
    route_delete_pair(
        &["-n", "delete", "-host", "203.0.113.5"],
        ok_step(ROUTE, &["-n", "get", "-host", "203.0.113.5"], DEFAULT_V4),
    )
}

fn v4_split_apply_steps() -> Vec<ScriptStep> {
    let mut steps = Vec::with_capacity(6);
    steps.extend(route_add_triplet(
        absent_split_get(&["-n", "get", "-net", "0.0.0.0/1"]),
        &["-n", "add", "-net", "0.0.0.0/1", "-interface", "utun10"],
        &["-n", "get", "-net", "0.0.0.0/1"],
        ROUTE_V4_LOWER_UTUN10,
    ));
    steps.extend(route_add_triplet(
        absent_split_get(&["-n", "get", "-net", "128.0.0.0/1"]),
        &["-n", "add", "-net", "128.0.0.0/1", "-interface", "utun10"],
        &["-n", "get", "-net", "128.0.0.0/1"],
        ROUTE_V4_UPPER_UTUN10,
    ));
    steps
}

fn v6_split_apply_steps(
    lower_add: &[&str],
    lower_get: &str,
    upper_add: &[&str],
    upper_get: &str,
) -> Vec<ScriptStep> {
    let mut steps = Vec::with_capacity(6);
    steps.extend(route_add_triplet(
        absent_split_get(&["-n", "get", "-inet6", "-net", "::/1"]),
        lower_add,
        &["-n", "get", "-inet6", "-net", "::/1"],
        lower_get,
    ));
    steps.extend(route_add_triplet(
        absent_split_get(&["-n", "get", "-inet6", "-net", "8000::/1"]),
        upper_add,
        &["-n", "get", "-inet6", "-net", "8000::/1"],
        upper_get,
    ));
    steps
}

fn split_restore_steps() -> Vec<ScriptStep> {
    let mut steps = Vec::with_capacity(8);
    steps.extend(route_delete_pair(
        &["-n", "delete", "-inet6", "-net", "8000::/1"],
        absent_split_get(&["-n", "get", "-inet6", "-net", "8000::/1"]),
    ));
    steps.extend(route_delete_pair(
        &["-n", "delete", "-inet6", "-net", "::/1"],
        absent_split_get(&["-n", "get", "-inet6", "-net", "::/1"]),
    ));
    steps.extend(route_delete_pair(
        &["-n", "delete", "-net", "128.0.0.0/1"],
        absent_split_get(&["-n", "get", "-net", "128.0.0.0/1"]),
    ));
    steps.extend(route_delete_pair(
        &["-n", "delete", "-net", "0.0.0.0/1"],
        absent_split_get(&["-n", "get", "-net", "0.0.0.0/1"]),
    ));
    steps
}

fn full_plan_apply_route_steps(host_fixture: &str) -> Vec<ScriptStep> {
    let mut steps = Vec::with_capacity(18);
    steps.extend(host_add_steps(host_fixture));
    steps.extend(route_add_triplet(
        ok_step(ROUTE, &["-n", "get", "-net", "10.0.0.0/8"], DEFAULT_V4),
        &["-n", "add", "-net", "10.0.0.0/8", "192.168.1.1"],
        &["-n", "get", "-net", "10.0.0.0/8"],
        ROUTE_BYPASS_10_EN0,
    ));
    steps.extend(v4_split_apply_steps());
    steps.extend(v6_split_apply_steps(
        &[
            "-n",
            "add",
            "-inet6",
            "-net",
            "::/1",
            "-interface",
            "utun10",
        ],
        ROUTE_V6_LOWER_UTUN10,
        &[
            "-n",
            "add",
            "-inet6",
            "-net",
            "8000::/1",
            "-interface",
            "utun10",
        ],
        ROUTE_V6_UPPER_UTUN10,
    ));
    steps
}

fn full_plan_restore_route_steps() -> Vec<ScriptStep> {
    let mut steps = split_restore_steps();
    steps.extend(route_delete_pair(
        &["-n", "delete", "-net", "10.0.0.0/8"],
        ok_step(ROUTE, &["-n", "get", "-net", "10.0.0.0/8"], DEFAULT_V4),
    ));
    steps.extend(host_delete_steps());
    steps
}

fn minimal_v4_apply_route_steps(host_fixture: &str) -> Vec<ScriptStep> {
    let mut steps = Vec::with_capacity(15);
    steps.extend(host_add_steps(host_fixture));
    steps.extend(v4_split_apply_steps());
    steps.extend(v6_split_apply_steps(
        &["-n", "add", "-inet6", "-net", "::/1", "::1", "-reject"],
        ROUTE_V6_LOWER_REJECT,
        &["-n", "add", "-inet6", "-net", "8000::/1", "::1", "-reject"],
        ROUTE_V6_UPPER_REJECT,
    ));
    steps
}

fn minimal_v4_restore_route_steps() -> Vec<ScriptStep> {
    let mut steps = split_restore_steps();
    steps.extend(host_delete_steps());
    steps
}

#[test]
fn real_command_runner_preserves_stdout_and_stderr_on_exit_zero() {
    let output = RealCommandRunner
        .run_with_stderr(
            "/bin/sh",
            &["-c", "printf 'out-line'; printf 'err-line' >&2"],
        )
        .unwrap();

    assert_eq!(output.stdout, "out-line");
    assert_eq!(output.stderr, "err-line");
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
    assert_eq!(
        argv[4],
        vec!["-n", "add", "-inet6", "-net", "::/1", "::1", "-reject"]
    );
    assert_eq!(
        argv[5],
        vec!["-n", "add", "-inet6", "-net", "8000::/1", "::1", "-reject"]
    );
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
        step: RouteStep::Pending,
    };
    let scoped = macos_add_entry(&entry).args;
    let global = macos_add_entry(&RouteEntry {
        gateway: Some("2001:db8::1".parse().unwrap()),
        ..entry
    })
    .args;

    assert_eq!(
        scoped,
        ["-n", "add", "-inet6", "-host", "2001:db8::5", "fe80::1%en0"]
    );
    assert_eq!(
        global,
        ["-n", "add", "-inet6", "-host", "2001:db8::5", "2001:db8::1"]
    );
}

#[test]
fn route_get_exact_matches_same_prefix() {
    let hit = "   route to: 0.0.0.0\ndestination: 0.0.0.0\n       mask: 128.0.0.0\n    gateway: 10.0.0.1\n  interface: utun9\n      flags: <UP,GATEWAY,DONE,STATIC>\n";
    let found = parse_route_get_exact(hit, "0.0.0.0/1".parse().unwrap())
        .unwrap()
        .unwrap();

    assert_eq!(found.interface.as_deref(), Some("utun9"));
    assert_eq!(found.gateway, Some("10.0.0.1".parse().unwrap()));
    assert!(!found.blackhole);
}

#[test]
fn route_get_exact_accepts_link_layer_gateway_for_interface_only_route() {
    let linked = "destination: 0.0.0.0\n       mask: 128.0.0.0\n    gateway: link#18\n  interface: utun10\n      flags: <UP,DONE,STATIC>\n";
    let found = parse_route_get_exact(linked, "0.0.0.0/1".parse().unwrap())
        .unwrap()
        .unwrap();

    assert_eq!(found.gateway, None);
    assert_eq!(found.interface.as_deref(), Some("utun10"));
    assert!(!found.blackhole);
}

#[test]
fn route_get_exact_accepts_direct_interface_routes_without_gateway_line() {
    let v4 = parse_route_get_exact(ROUTE_V4_LOWER_UTUN10, "0.0.0.0/1".parse().unwrap())
        .unwrap()
        .unwrap();
    let v6 = parse_route_get_exact(ROUTE_V6_LOWER_UTUN10, "::/1".parse().unwrap())
        .unwrap()
        .unwrap();

    assert_eq!(v4.gateway, None);
    assert_eq!(v4.interface.as_deref(), Some("utun10"));
    assert!(!v4.blackhole);
    assert_eq!(v6.gateway, None);
    assert_eq!(v6.interface.as_deref(), Some("utun10"));
    assert!(!v6.blackhole);
}

#[test]
fn route_get_exact_rejects_gateway_flag_without_gateway_line() {
    let truncated =
        "destination: 203.0.113.5\n  interface: en0\n      flags: <UP,GATEWAY,DONE,STATIC>\n";
    let error = parse_route_get_exact(truncated, "203.0.113.5/32".parse().unwrap()).unwrap_err();

    assert_eq!(error.route_error_kind(), Some(RouteErrorKind::Parse));
}

#[test]
fn route_get_exact_returns_none_for_covering_default() {
    let default =
        "destination: default\n       mask: default\n    gateway: 10.0.0.1\n  interface: en0\n";
    let result = parse_route_get_exact(default, "0.0.0.0/1".parse().unwrap()).unwrap();

    assert_eq!(result, None);
}

#[test]
fn route_get_exact_parses_host_route_without_mask() {
    let host = "destination: 203.0.113.5\n    gateway: 10.0.0.1\n  interface: en0\n      flags: <UP,GATEWAY,HOST,DONE,STATIC>\n";
    let found = parse_route_get_exact(host, "203.0.113.5/32".parse().unwrap())
        .unwrap()
        .unwrap();

    assert_eq!(found.gateway, Some("10.0.0.1".parse().unwrap()));
    assert_eq!(found.interface.as_deref(), Some("en0"));
}

#[test]
fn route_get_exact_rejects_malformed_flags_syntax() {
    let unclosed = parse_route_get_exact(
        "destination: 10.0.0.0\n       mask: 255.0.0.0\n  interface: en1\n      flags: <UP,GATE\n",
        "10.0.0.0/8".parse().unwrap(),
    )
    .unwrap_err();
    let empty = parse_route_get_exact(
        "destination: 10.0.0.0\n       mask: 255.0.0.0\n  interface: en1\n      flags: <>\n",
        "10.0.0.0/8".parse().unwrap(),
    )
    .unwrap_err();
    let unbracketed = parse_route_get_exact(
        "destination: 10.0.0.0\n       mask: 255.0.0.0\n  interface: en1\n      flags: UP,DONE\n",
        "10.0.0.0/8".parse().unwrap(),
    )
    .unwrap_err();

    assert_eq!(unclosed.route_error_kind(), Some(RouteErrorKind::Parse));
    assert_eq!(empty.route_error_kind(), Some(RouteErrorKind::Parse));
    assert_eq!(unbracketed.route_error_kind(), Some(RouteErrorKind::Parse));
}

#[test]
fn route_get_exact_parses_ipv6_reject_route() {
    let found = parse_route_get_exact(ROUTE_V6_LOWER_REJECT, "::/1".parse().unwrap())
        .unwrap()
        .unwrap();

    assert!(found.blackhole);
}

#[test]
fn route_get_exact_returns_parse_error_for_empty_output() {
    let error = parse_route_get_exact("", "203.0.113.5/32".parse().unwrap()).unwrap_err();

    assert_eq!(error.route_error_kind(), Some(RouteErrorKind::Parse));
}

#[test]
fn route_get_exact_returns_parse_error_for_malformed_destination() {
    let error = parse_route_get_exact(
        "destination: not-an-ip\n",
        "203.0.113.5/32".parse().unwrap(),
    )
    .unwrap_err();

    assert_eq!(error.route_error_kind(), Some(RouteErrorKind::Parse));
}

#[test]
fn route_get_exact_returns_parse_error_for_malformed_mask() {
    let error = parse_route_get_exact(
        "destination: 10.0.0.0\n       mask: bogus\n",
        "10.0.0.0/8".parse().unwrap(),
    )
    .unwrap_err();

    assert_eq!(error.route_error_kind(), Some(RouteErrorKind::Parse));
}

#[test]
fn route_get_exact_returns_parse_error_for_non_contiguous_mask() {
    let error = parse_route_get_exact(
        "destination: 10.0.0.0\n       mask: 255.0.255.0\n",
        "10.0.0.0/8".parse().unwrap(),
    )
    .unwrap_err();

    assert_eq!(error.route_error_kind(), Some(RouteErrorKind::Parse));
}

#[test]
fn route_get_exact_returns_parse_error_for_wrong_family_mask() {
    let error = parse_route_get_exact(
        "destination: 10.0.0.0\n       mask: ffff::\n  interface: en0\n",
        "10.0.0.0/8".parse().unwrap(),
    )
    .unwrap_err();

    assert_eq!(error.route_error_kind(), Some(RouteErrorKind::Parse));
}

#[test]
fn route_get_exact_returns_parse_error_for_malformed_gateway() {
    let error = parse_route_get_exact(
        "destination: 203.0.113.5\n    gateway: bogus-gw\n  interface: en0\n",
        "203.0.113.5/32".parse().unwrap(),
    )
    .unwrap_err();

    assert_eq!(error.route_error_kind(), Some(RouteErrorKind::Parse));
}

#[test]
fn route_get_exact_returns_parse_error_for_truncated_identity() {
    let error = parse_route_get_exact(
        "destination: 203.0.113.5\n",
        "203.0.113.5/32".parse().unwrap(),
    )
    .unwrap_err();

    assert_eq!(error.route_error_kind(), Some(RouteErrorKind::Parse));
}

#[test]
fn route_get_exact_streams_accepts_empty_stdout_with_not_in_table_stderr() {
    let v4 = parse_route_get_exact_streams("", NOT_IN_TABLE_STDERR, "0.0.0.0/1".parse().unwrap())
        .unwrap();
    let v6 =
        parse_route_get_exact_streams("", NOT_IN_TABLE_STDERR, "::/1".parse().unwrap()).unwrap();

    assert_eq!(v4, None);
    assert_eq!(v6, None);
}

#[test]
fn apply_argv_golden() {
    let plan = sample_plan();
    let physical = sample_physical();
    let commands = plan_macos_apply_commands(&plan, &physical);
    let argv: Vec<Vec<String>> = commands.into_iter().map(|cmd| cmd.args).collect();
    let dns = plan_macos_dns_apply_commands(&plan);

    assert_eq!(
        argv,
        vec![
            vec!["-n", "add", "-host", "203.0.113.5", "192.168.1.1"],
            vec!["-n", "add", "-net", "10.0.0.0/8", "192.168.1.1"],
            vec!["-n", "add", "-net", "0.0.0.0/1", "-interface", "utun10"],
            vec!["-n", "add", "-net", "128.0.0.0/1", "-interface", "utun10"],
            vec![
                "-n",
                "add",
                "-inet6",
                "-net",
                "::/1",
                "-interface",
                "utun10"
            ],
            vec![
                "-n",
                "add",
                "-inet6",
                "-net",
                "8000::/1",
                "-interface",
                "utun10"
            ],
        ]
    );
    assert_eq!(
        dns[0].args,
        vec!["-setdnsservers", "Wi-Fi", "1.1.1.1", "8.8.8.8"]
    );
}

#[test]
fn apply_and_file_restore_handle_two_stream_not_in_table_for_ipv4_and_ipv6() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("snapshot.json");
    let mut steps = vec![
        ok_step(ROUTE, &["-n", "get", "default"], DEFAULT_V4),
        err_step(
            ROUTE,
            &["-n", "get", "-inet6", "default"],
            no_v6_default_err(),
        ),
        ok_step(
            NETWORKSETUP,
            &["-listnetworkserviceorder"],
            NETWORK_SERVICE_ORDER,
        ),
        ok_step(
            NETWORKSETUP,
            &["-getdnsservers", "Wi-Fi"],
            "There aren't any DNS Servers set on Wi-Fi.\n",
        ),
    ];
    steps.extend(full_plan_apply_route_steps(ROUTE_HOST_203_EN0));
    steps.push(ok_step(
        NETWORKSETUP,
        &["-setdnsservers", "Wi-Fi", "1.1.1.1", "8.8.8.8"],
        "",
    ));
    steps.extend(full_plan_restore_route_steps());
    steps.push(ok_step(
        NETWORKSETUP,
        &["-setdnsservers", "Wi-Fi", "Empty"],
        "",
    ));
    let expected_calls = step_commands(&steps);

    let runner = ScriptedRunner::new(steps);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());

    let snap = apply_tunnel_routes(&adapter, &sample_plan(), &path).unwrap();
    let restore = restore_tunnel_snapshot_file(&adapter, &path);

    assert!(restore.is_ok(), "{restore:?}");
    assert!(!path.exists());
    assert_eq!(snap.physical.interface, "en0");
    assert_eq!(
        snap.dns,
        DnsSnapshot::Macos {
            services: vec![MacosDnsServiceSnapshot {
                name: "Wi-Fi".into(),
                servers: vec![],
            }],
        }
    );
    assert_eq!(runner.calls(), expected_calls);
    assert_eq!(runner.remaining(), 0);
}

#[test]
fn apply_and_restore_ipv4_only_with_ipv6_reject_routes() {
    let mut steps = vec![
        ok_step(ROUTE, &["-n", "get", "default"], DEFAULT_V4),
        err_step(
            ROUTE,
            &["-n", "get", "-inet6", "default"],
            no_v6_default_err(),
        ),
    ];
    steps.extend(minimal_v4_apply_route_steps(ROUTE_HOST_203_EN0));
    steps.extend(minimal_v4_restore_route_steps());
    let expected_calls = step_commands(&steps);

    let runner = ScriptedRunner::new(steps);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());
    let plan = minimal_v4_plan(vec![], vec![]);

    let snap = adapter.apply(&plan).unwrap();
    let restore = adapter.restore(&snap);

    assert!(restore.is_ok(), "{restore:?}");
    assert_eq!(snap.added_routes.len(), 5);
    assert!(snap.added_routes[3].blackhole);
    assert!(snap.added_routes[4].blackhole);
    assert_eq!(runner.calls(), expected_calls);
    assert_eq!(runner.remaining(), 0);
}

#[test]
fn apply_twice_marks_existing_routes_preexisting_and_restores_cleanly() {
    let mut steps = vec![
        ok_step(ROUTE, &["-n", "get", "default"], DEFAULT_V4),
        err_step(
            ROUTE,
            &["-n", "get", "-inet6", "default"],
            no_v6_default_err(),
        ),
        ok_step(
            NETWORKSETUP,
            &["-listnetworkserviceorder"],
            NETWORK_SERVICE_ORDER,
        ),
        ok_step(
            NETWORKSETUP,
            &["-getdnsservers", "Wi-Fi"],
            "There aren't any DNS Servers set on Wi-Fi.\n",
        ),
    ];
    steps.extend(full_plan_apply_route_steps(ROUTE_HOST_203_EN0));
    steps.push(ok_step(
        NETWORKSETUP,
        &["-setdnsservers", "Wi-Fi", "1.1.1.1", "8.8.8.8"],
        "",
    ));
    steps.extend(vec![
        ok_step(ROUTE, &["-n", "get", "default"], DEFAULT_V4),
        err_step(
            ROUTE,
            &["-n", "get", "-inet6", "default"],
            no_v6_default_err(),
        ),
        ok_step(
            NETWORKSETUP,
            &["-listnetworkserviceorder"],
            NETWORK_SERVICE_ORDER,
        ),
        ok_step(
            NETWORKSETUP,
            &["-getdnsservers", "Wi-Fi"],
            "1.1.1.1\n8.8.8.8\n",
        ),
        ok_step(
            ROUTE,
            &["-n", "get", "-host", "203.0.113.5"],
            ROUTE_HOST_203_EN0,
        ),
        ok_step(
            ROUTE,
            &["-n", "get", "-net", "10.0.0.0/8"],
            ROUTE_BYPASS_10_EN0,
        ),
        ok_step(
            ROUTE,
            &["-n", "get", "-net", "0.0.0.0/1"],
            ROUTE_V4_LOWER_UTUN10,
        ),
        ok_step(
            ROUTE,
            &["-n", "get", "-net", "128.0.0.0/1"],
            ROUTE_V4_UPPER_UTUN10,
        ),
        ok_step(
            ROUTE,
            &["-n", "get", "-inet6", "-net", "::/1"],
            ROUTE_V6_LOWER_UTUN10,
        ),
        ok_step(
            ROUTE,
            &["-n", "get", "-inet6", "-net", "8000::/1"],
            ROUTE_V6_UPPER_UTUN10,
        ),
        ok_step(
            NETWORKSETUP,
            &["-setdnsservers", "Wi-Fi", "1.1.1.1", "8.8.8.8"],
            "",
        ),
    ]);
    steps.extend(full_plan_restore_route_steps());
    steps.push(ok_step(
        NETWORKSETUP,
        &["-setdnsservers", "Wi-Fi", "Empty"],
        "",
    ));

    let runner = ScriptedRunner::new(steps);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());
    let plan = sample_plan();

    let first_snap = adapter.apply(&plan).unwrap();
    let second_snap = adapter.apply(&plan).unwrap();
    let restore = adapter.restore(&first_snap);

    assert!(restore.is_ok(), "{restore:?}");
    assert!(first_snap
        .added_routes
        .iter()
        .all(|entry| !entry.preexisting));
    assert!(second_snap
        .added_routes
        .iter()
        .all(|entry| entry.preexisting));
    assert_eq!(runner.remaining(), 0);
}

#[test]
fn restore_empty_snapshot_is_noop() {
    let runner = ScriptedRunner::new(vec![]);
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
    let steps = vec![
        err_step(
            NETWORKSETUP,
            &["-setdnsservers", "A", "Empty"],
            OsProxyError::OperationFailed("boom".into()),
        ),
        ok_step(
            NETWORKSETUP,
            &["-setdnsservers", "Gone", "Empty"],
            "Gone is not a recognized network service.",
        ),
        ok_step(NETWORKSETUP, &["-setdnsservers", "B", "Empty"], ""),
    ];
    let expected_calls = step_commands(&steps);
    let runner = ScriptedRunner::new(steps);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());
    let svc = |name: &str| MacosDnsServiceSnapshot {
        name: name.into(),
        servers: vec![],
    };

    let result = adapter.restore_dns(&DnsSnapshot::Macos {
        services: vec![svc("A"), svc("Gone"), svc("B")],
    });

    let error = result.unwrap_err();
    assert!(error.to_string().contains("boom"), "{error}");
    assert_eq!(runner.calls(), expected_calls);
    assert_eq!(runner.remaining(), 0);
}

#[test]
fn capture_skips_gone_service_and_apply_touches_only_captured() {
    let steps = vec![
        ok_step(
            NETWORKSETUP,
            &["-getdnsservers", "Ghost"],
            "Ghost is not a recognized network service.",
        ),
        ok_step(
            NETWORKSETUP,
            &["-getdnsservers", "Wi-Fi"],
            "There aren't any DNS Servers set on Wi-Fi.\n",
        ),
        ok_step(
            NETWORKSETUP,
            &["-setdnsservers", "Wi-Fi", "1.1.1.1", "8.8.8.8"],
            "",
        ),
    ];
    let expected_calls = step_commands(&steps);
    let runner = ScriptedRunner::new(steps);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());
    let mut plan = sample_plan();
    plan.managed_services = vec!["Ghost".into(), "Wi-Fi".into()];

    let captured = adapter.capture_dns(&plan).unwrap();
    let applied = adapter.apply_dns(&plan, &captured);

    assert!(applied.is_ok(), "{applied:?}");
    assert_eq!(
        captured,
        DnsSnapshot::Macos {
            services: vec![MacosDnsServiceSnapshot {
                name: "Wi-Fi".into(),
                servers: vec![],
            }],
        }
    );
    assert_eq!(runner.calls(), expected_calls);
    assert_eq!(runner.remaining(), 0);
}

#[test]
fn capture_is_empty_without_dns_servers() {
    let runner = ScriptedRunner::new(vec![]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());
    let mut plan = sample_plan();
    plan.managed_services = vec!["Wi-Fi".into()];
    plan.dns_servers = vec![];

    let captured = adapter.capture_dns(&plan).unwrap();

    assert_eq!(captured, DnsSnapshot::Empty);
    assert!(runner.calls().is_empty());
}

#[test]
fn capture_is_empty_when_all_services_gone() {
    let runner = ScriptedRunner::new(vec![
        ok_step(
            NETWORKSETUP,
            &["-getdnsservers", "Ghost"],
            "Ghost is not a recognized network service.",
        ),
        ok_step(
            NETWORKSETUP,
            &["-getdnsservers", "Phantom"],
            "Phantom is not a recognized network service.",
        ),
    ]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());
    let mut plan = sample_plan();
    plan.managed_services = vec!["Ghost".into(), "Phantom".into()];

    let captured = adapter.capture_dns(&plan).unwrap();

    assert_eq!(captured, DnsSnapshot::Empty);
    assert_eq!(runner.remaining(), 0);
}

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
    let chosen = select_physical_default(&candidates, Some("utun10")).unwrap();
    assert!(candidates.iter().all(|c| c.interface != "bridge100"));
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
    let runner = ScriptedRunner::new(vec![
        ok_step(ROUTE, &["-n", "get", "default"], DEFAULT_V4),
        ok_step(
            ROUTE,
            &["-n", "get", "-inet6", "default"],
            "gateway: fe80::8%utun8\ninterface: utun8\n",
        ),
        ok_step(
            NETSTAT,
            &["-rn", "-f", "inet6"],
            "default fe80::8%utun8 UGScg utun8\ndefault fe80::1%en0 UGScIg en0\n",
        ),
    ]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());

    let physical = adapter.physical_default(Some("utun10")).unwrap();

    assert_eq!(physical.interface, "en0");
    assert_eq!(physical.gateway_v6, Some("fe80::1".parse().unwrap()));
    assert_eq!(runner.remaining(), 0);
}

#[test]
fn ipv6_default_on_another_interface_leaves_the_selected_vpn_gateway_empty() {
    let runner = ScriptedRunner::new(vec![
        ok_step(
            ROUTE,
            &["-n", "get", "default"],
            "destination: default\ninterface: ipsec0\n",
        ),
        ok_step(
            ROUTE,
            &["-n", "get", "-inet6", "default"],
            "gateway: fe80::8%utun8\ninterface: utun8\n",
        ),
        ok_step(
            NETSTAT,
            &["-rn", "-f", "inet6"],
            "default fe80::8%utun8 UGScg utun8\ndefault fe80::1%en0 UGScIg en0\n",
        ),
    ]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());

    let physical = adapter.physical_default(Some("utun10")).unwrap();

    assert_eq!(physical.interface, "ipsec0");
    assert_eq!(physical.gateway_v6, None);
    assert_eq!(runner.remaining(), 0);
}

#[test]
fn ipv6_default_on_the_selected_vpn_is_preserved() {
    let runner = ScriptedRunner::new(vec![
        ok_step(
            ROUTE,
            &["-n", "get", "default"],
            "destination: default\ninterface: ipsec0\n",
        ),
        ok_step(
            ROUTE,
            &["-n", "get", "-inet6", "default"],
            "gateway: fe80::1%ipsec0\ninterface: ipsec0\n",
        ),
    ]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());

    let physical = adapter.physical_default(Some("utun10")).unwrap();

    assert_eq!(physical.interface, "ipsec0");
    assert_eq!(physical.gateway_v6, Some("fe80::1".parse().unwrap()));
    assert_eq!(runner.remaining(), 0);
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

#[test]
fn add_route_fails_when_exit_zero_leaves_route_absent() {
    let steps = vec![
        ok_step(
            ROUTE,
            &["-n", "add", "-host", "203.0.113.5", "192.168.1.1"],
            "",
        ),
        ok_step(ROUTE, &["-n", "get", "-host", "203.0.113.5"], DEFAULT_V4),
    ];
    let expected_calls = step_commands(&steps);
    let runner = ScriptedRunner::new(steps);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());

    let error = adapter.add_route(&sample_host_entry()).unwrap_err();

    assert!(matches!(
        error,
        OsProxyError::Route {
            operation: RouteOperation::Apply,
            ..
        }
    ));
    assert_eq!(runner.calls(), expected_calls);
    assert_eq!(runner.remaining(), 0);
}

#[test]
fn add_route_fails_when_exit_zero_finds_conflicting_route() {
    let steps = vec![
        ok_step(
            ROUTE,
            &["-n", "add", "-host", "203.0.113.5", "192.168.1.1"],
            "",
        ),
        ok_step(
            ROUTE,
            &["-n", "get", "-host", "203.0.113.5"],
            ROUTE_HOST_203_CONFLICT,
        ),
    ];
    let expected_calls = step_commands(&steps);
    let runner = ScriptedRunner::new(steps);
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
    assert_eq!(runner.calls(), expected_calls);
    assert_eq!(runner.remaining(), 0);
}

#[test]
fn add_route_succeeds_when_exit_zero_is_confirmed_by_query() {
    let runner = ScriptedRunner::new(vec![
        ok_step(
            ROUTE,
            &["-n", "add", "-host", "203.0.113.5", "192.168.1.1"],
            "",
        ),
        ok_step(
            ROUTE,
            &["-n", "get", "-host", "203.0.113.5"],
            ROUTE_HOST_203_EN0,
        ),
    ]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());

    let outcome = adapter.add_route(&sample_host_entry()).unwrap();

    assert_eq!(outcome, RouteApplyResult::Added);
    assert_eq!(runner.remaining(), 0);
}

#[test]
fn apply_and_restore_treats_exit_zero_stderr_file_exists_race_as_unowned_preexisting() {
    let mut steps = vec![
        ok_step(ROUTE, &["-n", "get", "default"], DEFAULT_V4),
        err_step(
            ROUTE,
            &["-n", "get", "-inet6", "default"],
            no_v6_default_err(),
        ),
        ok_step(ROUTE, &["-n", "get", "-host", "203.0.113.5"], DEFAULT_V4),
        ok_streams(
            ROUTE,
            &["-n", "add", "-host", "203.0.113.5", "192.168.1.1"],
            "",
            "route: writing to routing socket: File exists\n",
        ),
        // Single confirmation query in confirm_preexisting_entry.
        ok_step(
            ROUTE,
            &["-n", "get", "-host", "203.0.113.5"],
            ROUTE_HOST_203_EN0,
        ),
    ];
    steps.extend(v4_split_apply_steps());
    steps.extend(v6_split_apply_steps(
        &["-n", "add", "-inet6", "-net", "::/1", "::1", "-reject"],
        ROUTE_V6_LOWER_REJECT,
        &["-n", "add", "-inet6", "-net", "8000::/1", "::1", "-reject"],
        ROUTE_V6_UPPER_REJECT,
    ));
    // Restore deletes only the four owned split routes; 203.0.113.5 is NOT deleted.
    steps.extend(split_restore_steps());
    let expected_calls = step_commands(&steps);

    let runner = ScriptedRunner::new(steps);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());
    let plan = minimal_v4_plan(vec![], vec![]);

    let snap = adapter.apply(&plan).unwrap();
    let restore = adapter.restore(&snap);

    assert!(restore.is_ok(), "{restore:?}");
    assert!(snap.added_routes[0].preexisting);
    assert_eq!(runner.calls(), expected_calls);
    assert_eq!(runner.remaining(), 0);
}

#[test]
fn apply_eexist_with_absent_confirmation_unwinds_owned_routes_without_touching_competitor() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("snapshot.json");
    let mut steps = vec![
        ok_step(ROUTE, &["-n", "get", "default"], DEFAULT_V4),
        err_step(
            ROUTE,
            &["-n", "get", "-inet6", "default"],
            no_v6_default_err(),
        ),
    ];
    steps.extend(host_add_steps(ROUTE_HOST_203_EN0));
    steps.extend(vec![
        // Second route (0.0.0.0/1): absent on preflight, nonzero EEXIST on add, absent on confirm.
        absent_split_get(&["-n", "get", "-net", "0.0.0.0/1"]),
        err_step(
            ROUTE,
            &["-n", "add", "-net", "0.0.0.0/1", "-interface", "utun10"],
            route_exit_err("File exists"),
        ),
        absent_split_get(&["-n", "get", "-net", "0.0.0.0/1"]),
        // Rollback MUST NOT query or delete 0.0.0.0/1; it only unwinds owned 203.0.113.5.
    ]);
    steps.extend(host_delete_steps());
    let expected_calls = step_commands(&steps);

    let runner = ScriptedRunner::new(steps);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());
    let plan = minimal_v4_plan(vec![], vec![]);

    let error = apply_tunnel_routes(&adapter, &plan, &path).unwrap_err();

    assert!(matches!(
        error,
        OsProxyError::Route {
            operation: RouteOperation::Apply,
            ..
        }
    ));
    assert!(error.to_string().contains("0.0.0.0/1"), "{error}");
    assert!(!path.exists());
    assert_eq!(runner.calls(), expected_calls);
    assert_eq!(runner.remaining(), 0);
}

#[test]
fn apply_eexist_with_conflict_or_failed_confirmation_never_deletes_or_retains_competitor() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("snapshot.json");
    let mut steps = vec![
        ok_step(ROUTE, &["-n", "get", "default"], DEFAULT_V4),
        err_step(
            ROUTE,
            &["-n", "get", "-inet6", "default"],
            no_v6_default_err(),
        ),
    ];
    steps.extend(host_add_steps(ROUTE_HOST_203_EN0));
    steps.extend(vec![
        // Second route (0.0.0.0/1): explicit EEXIST, then confirmation query itself fails.
        absent_split_get(&["-n", "get", "-net", "0.0.0.0/1"]),
        ok_streams(
            ROUTE,
            &["-n", "add", "-net", "0.0.0.0/1", "-interface", "utun10"],
            "",
            "route: writing to routing socket: File exists\n",
        ),
        err_step(
            ROUTE,
            &["-n", "get", "-net", "0.0.0.0/1"],
            OsProxyError::OperationFailed("injected confirm query failure".into()),
        ),
        // Rollback skips 0.0.0.0/1 completely (marked preexisting before confirm) and unwinds 203.0.113.5.
    ]);
    steps.extend(host_delete_steps());
    let expected_calls = step_commands(&steps);

    let runner = ScriptedRunner::new(steps);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());
    let plan = minimal_v4_plan(vec![], vec![]);

    let error = apply_tunnel_routes(&adapter, &plan, &path).unwrap_err();

    assert!(
        error.to_string().contains("injected confirm query failure"),
        "{error}"
    );
    assert!(!path.exists());
    assert_eq!(runner.calls(), expected_calls);
    assert_eq!(runner.remaining(), 0);
}

#[test]
fn apply_eexist_with_conflicting_owner_fails_without_deleting_competitor() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("snapshot.json");
    let steps = vec![
        ok_step(ROUTE, &["-n", "get", "default"], DEFAULT_V4),
        err_step(
            ROUTE,
            &["-n", "get", "-inet6", "default"],
            no_v6_default_err(),
        ),
        ok_step(ROUTE, &["-n", "get", "-host", "203.0.113.5"], DEFAULT_V4),
        err_step(
            ROUTE,
            &["-n", "add", "-host", "203.0.113.5", "192.168.1.1"],
            route_exit_err("File exists"),
        ),
        // Confirm sees conflicting owner; rollback performs ZERO further queries or deletes.
        ok_step(
            ROUTE,
            &["-n", "get", "-host", "203.0.113.5"],
            ROUTE_HOST_203_CONFLICT,
        ),
    ];
    let expected_calls = step_commands(&steps);

    let runner = ScriptedRunner::new(steps);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());
    let plan = minimal_v4_plan(vec![], vec![]);

    let error = apply_tunnel_routes(&adapter, &plan, &path).unwrap_err();

    assert!(
        matches!(error, OsProxyError::RouteConflict { .. }),
        "{error:?}"
    );
    assert!(error.to_string().contains("10.9.9.1"), "{error}");
    assert!(!path.exists());
    assert_eq!(runner.calls(), expected_calls);
    assert_eq!(runner.remaining(), 0);
}

#[test]
fn delete_route_fails_when_exit_zero_leaves_matching_route_present() {
    let steps = vec![
        ok_step(ROUTE, &["-n", "delete", "-host", "203.0.113.5"], ""),
        ok_step(
            ROUTE,
            &["-n", "get", "-host", "203.0.113.5"],
            ROUTE_HOST_203_EN0,
        ),
    ];
    let expected_calls = step_commands(&steps);
    let runner = ScriptedRunner::new(steps);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());

    let error = adapter.delete_route(&sample_host_entry()).unwrap_err();

    assert!(matches!(
        error,
        OsProxyError::Route {
            operation: RouteOperation::Restore,
            ..
        }
    ));
    assert_eq!(runner.calls(), expected_calls);
    assert_eq!(runner.remaining(), 0);
}

#[test]
fn delete_route_succeeds_when_exit_zero_removes_route() {
    let runner = ScriptedRunner::new(vec![
        ok_step(ROUTE, &["-n", "delete", "-host", "203.0.113.5"], ""),
        ok_step(ROUTE, &["-n", "get", "-host", "203.0.113.5"], DEFAULT_V4),
    ]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());

    let outcome = adapter.delete_route(&sample_host_entry()).unwrap();

    assert_eq!(outcome, RouteDeleteResult::Deleted);
    assert_eq!(runner.remaining(), 0);
}

#[test]
fn snapshot_restore_clears_file_when_replacement_owner_holds_destination() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("snapshot.json");
    let mut entry = sample_host_entry();
    entry.step = RouteStep::Done;
    save_tunnel_snapshot(&path, &snapshot_with_single_route(entry)).unwrap();

    let runner = ScriptedRunner::new(vec![
        ok_step(ROUTE, &["-n", "delete", "-host", "203.0.113.5"], ""),
        ok_step(
            ROUTE,
            &["-n", "get", "-host", "203.0.113.5"],
            ROUTE_HOST_203_CONFLICT,
        ),
    ]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());

    let result = restore_tunnel_snapshot_file(&adapter, &path);

    assert!(result.is_ok(), "{result:?}");
    assert!(!path.exists());
    assert_eq!(runner.remaining(), 0);
}

#[test]
fn snapshot_restore_retains_route_when_post_delete_get_is_truncated_to_destination_only() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("snapshot.json");
    let mut entry = sample_host_entry();
    entry.step = RouteStep::Done;
    save_tunnel_snapshot(&path, &snapshot_with_single_route(entry.clone())).unwrap();

    let runner = ScriptedRunner::new(vec![
        ok_step(ROUTE, &["-n", "delete", "-host", "203.0.113.5"], ""),
        ok_step(
            ROUTE,
            &["-n", "get", "-host", "203.0.113.5"],
            "destination: 203.0.113.5\n",
        ),
    ]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());

    let error = restore_tunnel_snapshot_file(&adapter, &path).unwrap_err();
    let remaining = load_tunnel_snapshot(&path).unwrap().unwrap();

    assert_eq!(error.leftover(), Some(&[entry.clone()][..]));
    assert_eq!(remaining.added_routes, vec![entry]);
    assert_eq!(runner.remaining(), 0);
}

#[test]
fn snapshot_restore_retains_route_when_post_delete_get_truncates_gateway_on_same_interface() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("snapshot.json");
    let mut entry = sample_host_entry();
    entry.step = RouteStep::Done;
    save_tunnel_snapshot(&path, &snapshot_with_single_route(entry.clone())).unwrap();

    let runner = ScriptedRunner::new(vec![
        ok_step(ROUTE, &["-n", "delete", "-host", "203.0.113.5"], ""),
        ok_step(
            ROUTE,
            &["-n", "get", "-host", "203.0.113.5"],
            "destination: 203.0.113.5\n  interface: en0\n",
        ),
    ]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());

    let error = restore_tunnel_snapshot_file(&adapter, &path).unwrap_err();
    let remaining = load_tunnel_snapshot(&path).unwrap().unwrap();

    assert_eq!(error.leftover(), Some(&[entry.clone()][..]));
    assert_eq!(remaining.added_routes, vec![entry]);
    assert_eq!(runner.remaining(), 0);
}

#[test]
fn snapshot_restore_retains_route_when_post_delete_get_has_malformed_gateway() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("snapshot.json");
    let mut entry = sample_host_entry();
    entry.step = RouteStep::Done;
    save_tunnel_snapshot(&path, &snapshot_with_single_route(entry.clone())).unwrap();

    let runner = ScriptedRunner::new(vec![
        ok_step(ROUTE, &["-n", "delete", "-host", "203.0.113.5"], ""),
        ok_step(
            ROUTE,
            &["-n", "get", "-host", "203.0.113.5"],
            "destination: 203.0.113.5\n    gateway: bogus-gw\n  interface: en0\n",
        ),
    ]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());

    let error = restore_tunnel_snapshot_file(&adapter, &path).unwrap_err();
    let remaining = load_tunnel_snapshot(&path).unwrap().unwrap();

    assert_eq!(error.leftover(), Some(&[entry.clone()][..]));
    assert_eq!(remaining.added_routes, vec![entry]);
    assert_eq!(runner.remaining(), 0);
}

#[test]
fn snapshot_restore_retains_route_when_post_delete_get_has_wrong_family_mask() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("snapshot.json");
    let entry = sample_bypass_entry();
    save_tunnel_snapshot(&path, &snapshot_with_single_route(entry.clone())).unwrap();

    let runner = ScriptedRunner::new(vec![
        ok_step(ROUTE, &["-n", "delete", "-net", "10.0.0.0/8"], ""),
        ok_step(
            ROUTE,
            &["-n", "get", "-net", "10.0.0.0/8"],
            "destination: 10.0.0.0\n       mask: ffff::\n    gateway: 192.168.1.1\n  interface: en0\n",
        ),
    ]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());

    let error = restore_tunnel_snapshot_file(&adapter, &path).unwrap_err();
    let remaining = load_tunnel_snapshot(&path).unwrap().unwrap();

    assert_eq!(error.leftover(), Some(&[entry.clone()][..]));
    assert_eq!(remaining.added_routes, vec![entry]);
    assert_eq!(runner.remaining(), 0);
}

#[test]
fn snapshot_restore_retains_route_when_post_delete_get_truncates_ipv4_network_to_destination_only()
{
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("snapshot.json");
    let entry = sample_bypass_entry();
    save_tunnel_snapshot(&path, &snapshot_with_single_route(entry.clone())).unwrap();

    let runner = ScriptedRunner::new(vec![
        ok_step(ROUTE, &["-n", "delete", "-net", "10.0.0.0/8"], ""),
        ok_step(
            ROUTE,
            &["-n", "get", "-net", "10.0.0.0/8"],
            "destination: 10.0.0.0\n",
        ),
    ]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());

    let error = restore_tunnel_snapshot_file(&adapter, &path).unwrap_err();
    let remaining = load_tunnel_snapshot(&path).unwrap().unwrap();

    assert_eq!(error.leftover(), Some(&[entry.clone()][..]));
    assert_eq!(remaining.added_routes, vec![entry]);
    assert_eq!(runner.remaining(), 0);
}

#[test]
fn snapshot_restore_retains_route_when_post_delete_get_truncates_ipv6_network_to_destination_only()
{
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("snapshot.json");
    let entry = RouteEntry {
        destination: "2001:db8::/32".parse().unwrap(),
        gateway: Some("fe80::1".parse().unwrap()),
        interface: Some("en0".into()),
        metric: None,
        preexisting: false,
        blackhole: false,
        step: RouteStep::Done,
    };
    save_tunnel_snapshot(&path, &snapshot_with_single_route(entry.clone())).unwrap();

    let runner = ScriptedRunner::new(vec![
        ok_step(
            ROUTE,
            &["-n", "delete", "-inet6", "-net", "2001:db8::/32"],
            "",
        ),
        ok_step(
            ROUTE,
            &["-n", "get", "-inet6", "-net", "2001:db8::/32"],
            "destination: 2001:db8::\n",
        ),
    ]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());

    let error = restore_tunnel_snapshot_file(&adapter, &path).unwrap_err();
    let remaining = load_tunnel_snapshot(&path).unwrap().unwrap();

    assert_eq!(error.leftover(), Some(&[entry.clone()][..]));
    assert_eq!(remaining.added_routes, vec![entry]);
    assert_eq!(runner.remaining(), 0);
}

#[test]
fn snapshot_restore_retains_route_when_post_delete_get_has_wrong_family_gateway() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("snapshot.json");
    let mut entry = sample_host_entry();
    entry.step = RouteStep::Done;
    save_tunnel_snapshot(&path, &snapshot_with_single_route(entry.clone())).unwrap();

    let runner = ScriptedRunner::new(vec![
        ok_step(ROUTE, &["-n", "delete", "-host", "203.0.113.5"], ""),
        ok_step(
            ROUTE,
            &["-n", "get", "-host", "203.0.113.5"],
            "destination: 203.0.113.5\n    gateway: 2001:db8::1\n  interface: en0\n",
        ),
    ]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());

    let error = restore_tunnel_snapshot_file(&adapter, &path).unwrap_err();
    let remaining = load_tunnel_snapshot(&path).unwrap().unwrap();

    assert_eq!(error.leftover(), Some(&[entry.clone()][..]));
    assert_eq!(remaining.added_routes, vec![entry]);
    assert_eq!(runner.remaining(), 0);
}

#[test]
fn snapshot_restore_retains_route_when_post_delete_get_has_invalid_link_gateway() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("snapshot.json");
    let entry = RouteEntry {
        destination: "0.0.0.0/1".parse().unwrap(),
        gateway: None,
        interface: Some("utun10".into()),
        metric: Some(0),
        preexisting: false,
        blackhole: false,
        step: RouteStep::Done,
    };
    save_tunnel_snapshot(&path, &snapshot_with_single_route(entry.clone())).unwrap();

    let runner = ScriptedRunner::new(vec![
        ok_step(ROUTE, &["-n", "delete", "-net", "0.0.0.0/1"], ""),
        ok_step(
            ROUTE,
            &["-n", "get", "-net", "0.0.0.0/1"],
            "destination: 0.0.0.0\n       mask: 128.0.0.0\n    gateway: link#abc\n  interface: utun10\n",
        ),
    ]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());

    let error = restore_tunnel_snapshot_file(&adapter, &path).unwrap_err();
    let remaining = load_tunnel_snapshot(&path).unwrap().unwrap();

    assert_eq!(error.leftover(), Some(&[entry.clone()][..]));
    assert_eq!(remaining.added_routes, vec![entry]);
    assert_eq!(runner.remaining(), 0);
}

#[test]
fn route_get_exact_accepts_scoped_ipv6_gateway() {
    let host = "destination: 2001:db8::5\n    gateway: fe80::1%en0\n  interface: en0\n      flags: <UP,GATEWAY,HOST,DONE,STATIC>\n";
    let found = parse_route_get_exact(host, "2001:db8::5/128".parse().unwrap())
        .unwrap()
        .unwrap();

    assert_eq!(found.gateway, Some("fe80::1".parse().unwrap()));
    assert_eq!(found.interface.as_deref(), Some("en0"));
}

#[test]
fn snapshot_restore_retains_ipv4_network_when_post_delete_get_omits_mask() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("snapshot.json");
    let entry = sample_bypass_entry();
    save_tunnel_snapshot(&path, &snapshot_with_single_route(entry.clone())).unwrap();

    let runner = ScriptedRunner::new(vec![
        ok_step(ROUTE, &["-n", "delete", "-net", "10.0.0.0/8"], ""),
        ok_step(
            ROUTE,
            &["-n", "get", "-net", "10.0.0.0/8"],
            "destination: 10.0.0.0\n  interface: en0\n      flags: <UP,DONE,STATIC>\n",
        ),
    ]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());

    let error = restore_tunnel_snapshot_file(&adapter, &path).unwrap_err();
    let remaining = load_tunnel_snapshot(&path).unwrap().unwrap();

    assert_eq!(error.leftover(), Some(&[entry.clone()][..]));
    assert_eq!(remaining.added_routes, vec![entry]);
    assert_eq!(runner.remaining(), 0);
}

#[test]
fn snapshot_restore_retains_ipv6_network_when_post_delete_get_omits_mask() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("snapshot.json");
    let entry = RouteEntry {
        destination: "2001:db8::/32".parse().unwrap(),
        gateway: Some("fe80::1".parse().unwrap()),
        interface: Some("en0".into()),
        metric: None,
        preexisting: false,
        blackhole: false,
        step: RouteStep::Done,
    };
    save_tunnel_snapshot(&path, &snapshot_with_single_route(entry.clone())).unwrap();

    let runner = ScriptedRunner::new(vec![
        ok_step(
            ROUTE,
            &["-n", "delete", "-inet6", "-net", "2001:db8::/32"],
            "",
        ),
        ok_step(
            ROUTE,
            &["-n", "get", "-inet6", "-net", "2001:db8::/32"],
            "destination: 2001:db8::\n  interface: en0\n      flags: <UP,DONE,STATIC>\n",
        ),
    ]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());

    let error = restore_tunnel_snapshot_file(&adapter, &path).unwrap_err();
    let remaining = load_tunnel_snapshot(&path).unwrap().unwrap();

    assert_eq!(error.leftover(), Some(&[entry.clone()][..]));
    assert_eq!(remaining.added_routes, vec![entry]);
    assert_eq!(runner.remaining(), 0);
}

#[test]
fn snapshot_restore_retains_route_when_post_delete_get_has_truncated_flags() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("snapshot.json");
    let entry = sample_bypass_entry();
    save_tunnel_snapshot(&path, &snapshot_with_single_route(entry.clone())).unwrap();

    let runner = ScriptedRunner::new(vec![
        ok_step(ROUTE, &["-n", "delete", "-net", "10.0.0.0/8"], ""),
        ok_step(
            ROUTE,
            &["-n", "get", "-net", "10.0.0.0/8"],
            "destination: 10.0.0.0\n       mask: 255.0.0.0\n  interface: en1\n      flags: <UP,GATE\n",
        ),
    ]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());

    let error = restore_tunnel_snapshot_file(&adapter, &path).unwrap_err();
    let remaining = load_tunnel_snapshot(&path).unwrap().unwrap();

    assert_eq!(error.leftover(), Some(&[entry.clone()][..]));
    assert_eq!(remaining.added_routes, vec![entry]);
    assert_eq!(runner.remaining(), 0);
}

#[test]
fn snapshot_restore_retains_route_when_post_delete_get_has_mask_with_percent_suffix() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("snapshot.json");
    let entry = sample_bypass_entry();
    save_tunnel_snapshot(&path, &snapshot_with_single_route(entry.clone())).unwrap();
    let malformed =
        "destination: 10.0.0.0\n       mask: 255.255.0.0%\n  interface: en0\n      flags: <UP,DONE,STATIC>\n";

    let parse_error = parse_route_get_exact(malformed, "10.0.0.0/8".parse().unwrap()).unwrap_err();
    let runner = ScriptedRunner::new(vec![
        ok_step(ROUTE, &["-n", "delete", "-net", "10.0.0.0/8"], ""),
        ok_step(ROUTE, &["-n", "get", "-net", "10.0.0.0/8"], malformed),
    ]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());
    let restore_error = restore_tunnel_snapshot_file(&adapter, &path).unwrap_err();
    let remaining = load_tunnel_snapshot(&path).unwrap().unwrap();

    assert_eq!(parse_error.route_error_kind(), Some(RouteErrorKind::Parse));
    assert_eq!(restore_error.leftover(), Some(&[entry.clone()][..]));
    assert_eq!(remaining.added_routes, vec![entry]);
    assert_eq!(runner.remaining(), 0);
}

#[test]
fn snapshot_restore_retains_route_when_post_delete_get_has_numeric_flag_token() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("snapshot.json");
    let entry = sample_bypass_entry();
    save_tunnel_snapshot(&path, &snapshot_with_single_route(entry.clone())).unwrap();
    let malformed =
        "destination: 10.0.0.0\n       mask: 255.0.0.0\n  interface: en1\n      flags: <123>\n";

    let parse_error = parse_route_get_exact(malformed, "10.0.0.0/8".parse().unwrap()).unwrap_err();
    let runner = ScriptedRunner::new(vec![
        ok_step(ROUTE, &["-n", "delete", "-net", "10.0.0.0/8"], ""),
        ok_step(ROUTE, &["-n", "get", "-net", "10.0.0.0/8"], malformed),
    ]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());
    let restore_error = restore_tunnel_snapshot_file(&adapter, &path).unwrap_err();
    let remaining = load_tunnel_snapshot(&path).unwrap().unwrap();

    assert_eq!(parse_error.route_error_kind(), Some(RouteErrorKind::Parse));
    assert_eq!(restore_error.leftover(), Some(&[entry.clone()][..]));
    assert_eq!(remaining.added_routes, vec![entry]);
    assert_eq!(runner.remaining(), 0);
}

#[test]
fn snapshot_restore_retains_route_when_post_delete_get_has_unknown_closed_flag_token() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("snapshot.json");
    let entry = sample_bypass_entry();
    save_tunnel_snapshot(&path, &snapshot_with_single_route(entry.clone())).unwrap();
    let malformed =
        "destination: 10.0.0.0\n       mask: 255.0.0.0\n  interface: en1\n      flags: <UP,GATE>\n";

    let parse_error = parse_route_get_exact(malformed, "10.0.0.0/8".parse().unwrap()).unwrap_err();
    let runner = ScriptedRunner::new(vec![
        ok_step(ROUTE, &["-n", "delete", "-net", "10.0.0.0/8"], ""),
        ok_step(ROUTE, &["-n", "get", "-net", "10.0.0.0/8"], malformed),
    ]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());
    let restore_error = restore_tunnel_snapshot_file(&adapter, &path).unwrap_err();
    let remaining = load_tunnel_snapshot(&path).unwrap().unwrap();

    assert_eq!(parse_error.route_error_kind(), Some(RouteErrorKind::Parse));
    assert_eq!(restore_error.leftover(), Some(&[entry.clone()][..]));
    assert_eq!(remaining.added_routes, vec![entry]);
    assert_eq!(runner.remaining(), 0);
}

#[test]
fn snapshot_restore_retains_route_when_post_delete_get_has_dead_flag() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("snapshot.json");
    let entry = sample_bypass_entry();
    save_tunnel_snapshot(&path, &snapshot_with_single_route(entry.clone())).unwrap();
    let malformed =
        "destination: 10.0.0.0\n       mask: 255.0.0.0\n  interface: en1\n      flags: <UP,DEAD>\n";

    let parse_error = parse_route_get_exact(malformed, "10.0.0.0/8".parse().unwrap()).unwrap_err();
    let runner = ScriptedRunner::new(vec![
        ok_step(ROUTE, &["-n", "delete", "-net", "10.0.0.0/8"], ""),
        ok_step(ROUTE, &["-n", "get", "-net", "10.0.0.0/8"], malformed),
    ]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());
    let restore_error = restore_tunnel_snapshot_file(&adapter, &path).unwrap_err();
    let remaining = load_tunnel_snapshot(&path).unwrap().unwrap();

    assert_eq!(parse_error.route_error_kind(), Some(RouteErrorKind::Parse));
    assert_eq!(restore_error.leftover(), Some(&[entry.clone()][..]));
    assert_eq!(remaining.added_routes, vec![entry]);
    assert_eq!(runner.remaining(), 0);
}

#[test]
fn route_get_exact_accepts_apple_route_c_pinned_and_bit_flags() {
    let pinned = parse_route_get_exact(
        "destination: 10.0.0.0\n       mask: 255.0.0.0\n  interface: en0\n      flags: <UP,PINNED>\n",
        "10.0.0.0/8".parse().unwrap(),
    )
    .unwrap()
    .unwrap();
    let b016 = parse_route_get_exact(
        "destination: 10.0.0.0\n       mask: 255.0.0.0\n  interface: en0\n      flags: <UP,b016>\n",
        "10.0.0.0/8".parse().unwrap(),
    )
    .unwrap()
    .unwrap();
    let b024 = parse_route_get_exact(
        "destination: 10.0.0.0\n       mask: 255.0.0.0\n  interface: en0\n      flags: <UP,b024>\n",
        "10.0.0.0/8".parse().unwrap(),
    )
    .unwrap()
    .unwrap();

    assert_eq!(pinned.interface.as_deref(), Some("en0"));
    assert_eq!(b016.interface.as_deref(), Some("en0"));
    assert_eq!(b024.interface.as_deref(), Some("en0"));
}

#[test]
fn snapshot_restore_clears_file_when_post_delete_ipv6_get_returns_covering_default() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("snapshot.json");
    let entry = RouteEntry {
        destination: "2001:db8::/32".parse().unwrap(),
        gateway: Some("fe80::1".parse().unwrap()),
        interface: Some("en0".into()),
        metric: None,
        preexisting: false,
        blackhole: false,
        step: RouteStep::Done,
    };
    save_tunnel_snapshot(&path, &snapshot_with_single_route(entry)).unwrap();

    let runner = ScriptedRunner::new(vec![
        ok_step(
            ROUTE,
            &["-n", "delete", "-inet6", "-net", "2001:db8::/32"],
            "",
        ),
        ok_step(
            ROUTE,
            &["-n", "get", "-inet6", "-net", "2001:db8::/32"],
            DEFAULT_V6_SCOPED,
        ),
    ]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());

    let result = restore_tunnel_snapshot_file(&adapter, &path);

    assert!(result.is_ok(), "{result:?}");
    assert!(!path.exists());
    assert_eq!(runner.remaining(), 0);
}

#[test]
fn apply_eexist_interrupted_during_confirmation_recovers_only_earlier_owned_routes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("snapshot.json");
    let mut apply_steps = vec![
        ok_step(ROUTE, &["-n", "get", "default"], DEFAULT_V4),
        err_step(
            ROUTE,
            &["-n", "get", "-inet6", "default"],
            no_v6_default_err(),
        ),
    ];
    apply_steps.extend(host_add_steps(ROUTE_HOST_203_EN0));
    apply_steps.extend(vec![
        absent_split_get(&["-n", "get", "-net", "0.0.0.0/1"]),
        ok_streams(
            ROUTE,
            &["-n", "add", "-net", "0.0.0.0/1", "-interface", "utun10"],
            "",
            "route: writing to routing socket: File exists\n",
        ),
        // Script ends before confirmation `route -n get -net 0.0.0.0/1`, simulating
        // process interruption right at the confirmation boundary.
    ]);
    let apply_runner = ScriptedRunner::new(apply_steps);
    let apply_adapter = MacOsTunnelRouteAdapter::with_runner(apply_runner);
    let plan = minimal_v4_plan(vec![], vec![]);

    let interrupted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = apply_tunnel_routes(&apply_adapter, &plan, &path);
    }));
    let persisted = load_tunnel_snapshot(&path).unwrap().unwrap();

    // Startup recovery must unwind ONLY the earlier owned host route and NEVER touch 0.0.0.0/1.
    let recovery_steps = host_delete_steps().to_vec();
    let expected_recovery_calls = step_commands(&recovery_steps);
    let recovery_runner = ScriptedRunner::new(recovery_steps);
    let recovery_adapter = MacOsTunnelRouteAdapter::with_runner(recovery_runner.clone());
    let recovery = restore_tunnel_snapshot_file(&recovery_adapter, &path);

    assert!(interrupted.is_err());
    assert_eq!(persisted.added_routes.len(), 2);
    assert!(!persisted.added_routes[0].preexisting);
    assert_eq!(persisted.added_routes[0].step, RouteStep::Done);
    assert!(persisted.added_routes[1].preexisting);
    assert_eq!(persisted.added_routes[1].step, RouteStep::Done);
    assert!(recovery.is_ok(), "{recovery:?}");
    assert!(!path.exists());
    assert_eq!(recovery_runner.calls(), expected_recovery_calls);
    assert_eq!(recovery_runner.remaining(), 0);
}

#[test]
fn snapshot_restore_retains_route_when_post_delete_get_has_both_streams_empty() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("snapshot.json");
    let mut entry = sample_host_entry();
    entry.step = RouteStep::Done;
    save_tunnel_snapshot(&path, &snapshot_with_single_route(entry.clone())).unwrap();

    let runner = ScriptedRunner::new(vec![
        ok_step(ROUTE, &["-n", "delete", "-host", "203.0.113.5"], ""),
        ok_streams(ROUTE, &["-n", "get", "-host", "203.0.113.5"], "", ""),
    ]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());

    let error = restore_tunnel_snapshot_file(&adapter, &path).unwrap_err();
    let remaining = load_tunnel_snapshot(&path).unwrap().unwrap();

    assert_eq!(error.leftover(), Some(&[entry.clone()][..]));
    assert_eq!(remaining.added_routes, vec![entry]);
    assert_eq!(runner.remaining(), 0);
}

#[test]
fn snapshot_restore_clears_file_when_post_delete_get_returns_covering_default() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("snapshot.json");
    let mut entry = sample_host_entry();
    entry.step = RouteStep::Done;
    save_tunnel_snapshot(&path, &snapshot_with_single_route(entry)).unwrap();

    let runner = ScriptedRunner::new(vec![
        ok_step(ROUTE, &["-n", "delete", "-host", "203.0.113.5"], ""),
        ok_step(ROUTE, &["-n", "get", "-host", "203.0.113.5"], DEFAULT_V4),
    ]);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());

    let result = restore_tunnel_snapshot_file(&adapter, &path);

    assert!(result.is_ok(), "{result:?}");
    assert!(!path.exists());
    assert_eq!(runner.remaining(), 0);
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
fn parse_network_service_ignores_empty_device() {
    let service = parse_network_service_for_device(NETWORK_SERVICE_ORDER, "");

    assert_eq!(service, None);
}

#[test]
fn parse_network_service_ignores_unmatched_interface() {
    let service = parse_network_service_for_device(NETWORK_SERVICE_ORDER, "en9");

    assert_eq!(service, None);
}

#[test]
fn apply_and_restore_active_ethernet_dns_exact_command_stream() {
    let mut steps = vec![
        ok_step(ROUTE, &["-n", "get", "default"], DEFAULT_V4_EN5),
        err_step(
            ROUTE,
            &["-n", "get", "-inet6", "default"],
            no_v6_default_err(),
        ),
        ok_step(
            NETWORKSETUP,
            &["-listnetworkserviceorder"],
            NETWORK_SERVICE_ORDER,
        ),
        ok_step(
            NETWORKSETUP,
            &["-getdnsservers", "USB 10/100/1000 LAN"],
            "9.9.9.9\n",
        ),
        ok_step(
            NETWORKSETUP,
            &["-getdnsservers", "Wi-Fi"],
            "There aren't any DNS Servers set on Wi-Fi.\n",
        ),
    ];
    steps.extend(minimal_v4_apply_route_steps(ROUTE_HOST_203_EN5));
    steps.extend(vec![
        ok_step(
            NETWORKSETUP,
            &[
                "-setdnsservers",
                "USB 10/100/1000 LAN",
                "1.1.1.1",
                "8.8.8.8",
            ],
            "",
        ),
        ok_step(
            NETWORKSETUP,
            &["-setdnsservers", "Wi-Fi", "1.1.1.1", "8.8.8.8"],
            "",
        ),
    ]);
    steps.extend(minimal_v4_restore_route_steps());
    steps.extend(vec![
        ok_step(
            NETWORKSETUP,
            &["-setdnsservers", "USB 10/100/1000 LAN", "9.9.9.9"],
            "",
        ),
        ok_step(NETWORKSETUP, &["-setdnsservers", "Wi-Fi", "Empty"], ""),
    ]);
    let expected_calls = step_commands(&steps);

    let runner = ScriptedRunner::new(steps);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());
    let plan = minimal_v4_plan(
        vec!["Wi-Fi".into()],
        vec![
            IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)),
            IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8)),
        ],
    );

    let snap = adapter.apply(&plan).unwrap();
    let restore = adapter.restore(&snap);

    assert!(restore.is_ok(), "{restore:?}");
    assert_eq!(
        snap.dns,
        DnsSnapshot::Macos {
            services: vec![
                MacosDnsServiceSnapshot {
                    name: "USB 10/100/1000 LAN".into(),
                    servers: vec![IpAddr::V4(Ipv4Addr::new(9, 9, 9, 9))],
                },
                MacosDnsServiceSnapshot {
                    name: "Wi-Fi".into(),
                    servers: vec![],
                },
            ],
        }
    );
    assert_eq!(runner.calls(), expected_calls);
    assert_eq!(runner.remaining(), 0);
}

#[test]
fn apply_leaves_dns_empty_when_active_uplink_has_no_network_service() {
    let mut steps = vec![
        ok_step(ROUTE, &["-n", "get", "default"], DEFAULT_V4_EN9),
        err_step(
            ROUTE,
            &["-n", "get", "-inet6", "default"],
            no_v6_default_err(),
        ),
        ok_step(
            NETWORKSETUP,
            &["-listnetworkserviceorder"],
            NETWORK_SERVICE_ORDER,
        ),
    ];
    let host_en9 =
        "destination: 203.0.113.5\n    gateway: 192.168.1.1\n  interface: en9\n      flags: <UP,GATEWAY,HOST,DONE,STATIC>\n";
    steps.extend(minimal_v4_apply_route_steps(host_en9));
    let expected_calls = step_commands(&steps);

    let runner = ScriptedRunner::new(steps);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());
    let plan = minimal_v4_plan(
        vec!["Wi-Fi".into()],
        vec![IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1))],
    );

    let snap = adapter.apply(&plan).unwrap();

    assert_eq!(snap.dns, DnsSnapshot::Empty);
    assert_eq!(runner.calls(), expected_calls);
    assert_eq!(runner.remaining(), 0);
}

#[test]
fn apply_fails_when_listnetworkserviceorder_fails() {
    let steps = vec![
        ok_step(ROUTE, &["-n", "get", "default"], DEFAULT_V4_EN5),
        err_step(
            ROUTE,
            &["-n", "get", "-inet6", "default"],
            no_v6_default_err(),
        ),
        err_step(
            NETWORKSETUP,
            &["-listnetworkserviceorder"],
            OsProxyError::OperationFailed("injected listnetworkserviceorder failure".into()),
        ),
    ];
    let expected_calls = step_commands(&steps);
    let runner = ScriptedRunner::new(steps);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());
    let plan = minimal_v4_plan(
        vec!["Wi-Fi".into()],
        vec![IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1))],
    );

    let error = adapter.apply(&plan).unwrap_err();

    assert!(matches!(
        error,
        OsProxyError::Route {
            operation: RouteOperation::Dns,
            ..
        }
    ));
    assert!(
        error
            .to_string()
            .contains("injected listnetworkserviceorder failure"),
        "{error}"
    );
    assert_eq!(runner.calls(), expected_calls);
    assert_eq!(runner.remaining(), 0);
}

#[test]
fn apply_leaves_dns_empty_when_active_service_disappears_while_wifi_is_readable() {
    let mut steps = vec![
        ok_step(ROUTE, &["-n", "get", "default"], DEFAULT_V4_EN5),
        err_step(
            ROUTE,
            &["-n", "get", "-inet6", "default"],
            no_v6_default_err(),
        ),
        ok_step(
            NETWORKSETUP,
            &["-listnetworkserviceorder"],
            NETWORK_SERVICE_ORDER,
        ),
        ok_step(
            NETWORKSETUP,
            &["-getdnsservers", "USB 10/100/1000 LAN"],
            "USB 10/100/1000 LAN is not a recognized network service.\n",
        ),
        ok_step(NETWORKSETUP, &["-getdnsservers", "Wi-Fi"], "9.9.9.9\n"),
    ];
    steps.extend(minimal_v4_apply_route_steps(ROUTE_HOST_203_EN5));
    let expected_calls = step_commands(&steps);

    let runner = ScriptedRunner::new(steps);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());
    let plan = minimal_v4_plan(
        vec!["Wi-Fi".into()],
        vec![IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1))],
    );

    let snap = adapter.apply(&plan).unwrap();

    assert_eq!(snap.dns, DnsSnapshot::Empty);
    assert_eq!(runner.calls(), expected_calls);
    assert_eq!(runner.remaining(), 0);
}

#[test]
fn apply_rolls_back_routes_and_original_dns_when_second_service_set_fails() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("snapshot.json");
    let mut steps = vec![
        ok_step(ROUTE, &["-n", "get", "default"], DEFAULT_V4_EN5),
        err_step(
            ROUTE,
            &["-n", "get", "-inet6", "default"],
            no_v6_default_err(),
        ),
        ok_step(
            NETWORKSETUP,
            &["-listnetworkserviceorder"],
            NETWORK_SERVICE_ORDER,
        ),
        ok_step(
            NETWORKSETUP,
            &["-getdnsservers", "USB 10/100/1000 LAN"],
            "9.9.9.9\n",
        ),
        ok_step(
            NETWORKSETUP,
            &["-getdnsservers", "Wi-Fi"],
            "There aren't any DNS Servers set on Wi-Fi.\n",
        ),
    ];
    steps.extend(minimal_v4_apply_route_steps(ROUTE_HOST_203_EN5));
    steps.extend(vec![
        ok_step(
            NETWORKSETUP,
            &["-setdnsservers", "USB 10/100/1000 LAN", "1.1.1.1"],
            "",
        ),
        err_step(
            NETWORKSETUP,
            &["-setdnsservers", "Wi-Fi", "1.1.1.1"],
            OsProxyError::OperationFailed("injected wifi setdnsservers failure".into()),
        ),
    ]);
    steps.extend(minimal_v4_restore_route_steps());
    steps.extend(vec![
        ok_step(
            NETWORKSETUP,
            &["-setdnsservers", "USB 10/100/1000 LAN", "9.9.9.9"],
            "",
        ),
        ok_step(NETWORKSETUP, &["-setdnsservers", "Wi-Fi", "Empty"], ""),
    ]);
    let expected_calls = step_commands(&steps);

    let runner = ScriptedRunner::new(steps);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());
    let plan = minimal_v4_plan(
        vec!["Wi-Fi".into()],
        vec![IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1))],
    );

    let error = apply_tunnel_routes(&adapter, &plan, &path).unwrap_err();

    assert!(matches!(
        error,
        OsProxyError::Route {
            operation: RouteOperation::Dns,
            ..
        }
    ));
    assert!(
        error
            .to_string()
            .contains("injected wifi setdnsservers failure"),
        "{error}"
    );
    assert!(!path.exists());
    assert_eq!(runner.calls(), expected_calls);
    assert_eq!(runner.remaining(), 0);
}

#[test]
fn apply_retains_dns_snapshot_when_second_service_set_and_dns_restore_both_fail() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("snapshot.json");
    let mut steps = vec![
        ok_step(ROUTE, &["-n", "get", "default"], DEFAULT_V4_EN5),
        err_step(
            ROUTE,
            &["-n", "get", "-inet6", "default"],
            no_v6_default_err(),
        ),
        ok_step(
            NETWORKSETUP,
            &["-listnetworkserviceorder"],
            NETWORK_SERVICE_ORDER,
        ),
        ok_step(
            NETWORKSETUP,
            &["-getdnsservers", "USB 10/100/1000 LAN"],
            "9.9.9.9\n",
        ),
        ok_step(
            NETWORKSETUP,
            &["-getdnsservers", "Wi-Fi"],
            "There aren't any DNS Servers set on Wi-Fi.\n",
        ),
    ];
    steps.extend(minimal_v4_apply_route_steps(ROUTE_HOST_203_EN5));
    steps.extend(vec![
        ok_step(
            NETWORKSETUP,
            &["-setdnsservers", "USB 10/100/1000 LAN", "1.1.1.1"],
            "",
        ),
        err_step(
            NETWORKSETUP,
            &["-setdnsservers", "Wi-Fi", "1.1.1.1"],
            OsProxyError::OperationFailed("injected wifi setdnsservers failure".into()),
        ),
    ]);
    steps.extend(minimal_v4_restore_route_steps());
    steps.extend(vec![
        err_step(
            NETWORKSETUP,
            &["-setdnsservers", "USB 10/100/1000 LAN", "9.9.9.9"],
            OsProxyError::OperationFailed("injected ethernet restore failure".into()),
        ),
        ok_step(NETWORKSETUP, &["-setdnsservers", "Wi-Fi", "Empty"], ""),
    ]);
    let expected_calls = step_commands(&steps);

    let runner = ScriptedRunner::new(steps);
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());
    let plan = minimal_v4_plan(
        vec!["Wi-Fi".into()],
        vec![IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1))],
    );

    let error = apply_tunnel_routes(&adapter, &plan, &path).unwrap_err();
    let retained = load_tunnel_snapshot(&path).unwrap().unwrap();

    assert!(matches!(
        error,
        OsProxyError::RouteLeftover {
            dns_pending: true,
            ref leftover,
            ..
        } if leftover.is_empty()
    ));
    assert!(
        error
            .to_string()
            .contains("injected wifi setdnsservers failure"),
        "{error}"
    );
    assert!(
        error
            .to_string()
            .contains("injected ethernet restore failure"),
        "{error}"
    );
    assert!(retained.added_routes.is_empty());
    assert_eq!(
        retained.dns,
        DnsSnapshot::Macos {
            services: vec![
                MacosDnsServiceSnapshot {
                    name: "USB 10/100/1000 LAN".into(),
                    servers: vec![IpAddr::V4(Ipv4Addr::new(9, 9, 9, 9))],
                },
                MacosDnsServiceSnapshot {
                    name: "Wi-Fi".into(),
                    servers: vec![],
                },
            ],
        }
    );
    assert_eq!(runner.calls(), expected_calls);
    assert_eq!(runner.remaining(), 0);
}

#[test]
fn snapshot_restore_verifies_direct_ipv4_and_ipv6_split_routes_without_gateway_line() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("snapshot.json");
    let v4_entry = RouteEntry {
        destination: "0.0.0.0/1".parse().unwrap(),
        gateway: None,
        interface: Some("utun10".into()),
        metric: Some(0),
        preexisting: false,
        blackhole: false,
        step: RouteStep::Done,
    };
    let v6_entry = RouteEntry {
        destination: "::/1".parse().unwrap(),
        gateway: None,
        interface: Some("utun10".into()),
        metric: Some(0),
        preexisting: false,
        blackhole: false,
        step: RouteStep::Done,
    };
    save_tunnel_snapshot(
        &path,
        &TunnelRouteSnapshot {
            version: TUNNEL_SNAPSHOT_VERSION,
            physical: sample_physical(),
            added_routes: vec![v4_entry.clone(), v6_entry.clone()],
            dns: DnsSnapshot::Empty,
            created_at_ms: 0,
            state: TunnelSnapshotState::Applied,
            plan: None,
        },
    )
    .unwrap();

    // First restore attempt: both direct routes silently remain present (no gateway: line).
    let fail_runner = ScriptedRunner::new(vec![
        ok_step(ROUTE, &["-n", "delete", "-inet6", "-net", "::/1"], ""),
        ok_step(
            ROUTE,
            &["-n", "get", "-inet6", "-net", "::/1"],
            ROUTE_V6_LOWER_UTUN10,
        ),
        ok_step(ROUTE, &["-n", "delete", "-net", "0.0.0.0/1"], ""),
        ok_step(
            ROUTE,
            &["-n", "get", "-net", "0.0.0.0/1"],
            ROUTE_V4_LOWER_UTUN10,
        ),
    ]);
    let fail_adapter = MacOsTunnelRouteAdapter::with_runner(fail_runner.clone());
    let first_error = restore_tunnel_snapshot_file(&fail_adapter, &path).unwrap_err();
    let retained = load_tunnel_snapshot(&path).unwrap().unwrap();

    // Second restore attempt: both deletes succeed and post-delete get returns stderr not-in-table.
    let retry_runner = ScriptedRunner::new(vec![
        ok_step(ROUTE, &["-n", "delete", "-inet6", "-net", "::/1"], ""),
        absent_split_get(&["-n", "get", "-inet6", "-net", "::/1"]),
        ok_step(ROUTE, &["-n", "delete", "-net", "0.0.0.0/1"], ""),
        absent_split_get(&["-n", "get", "-net", "0.0.0.0/1"]),
    ]);
    let retry_adapter = MacOsTunnelRouteAdapter::with_runner(retry_runner.clone());
    let retry_result = restore_tunnel_snapshot_file(&retry_adapter, &path);

    assert_eq!(
        first_error.leftover(),
        Some(&[v4_entry.clone(), v6_entry.clone()][..])
    );
    assert_eq!(retained.added_routes, vec![v4_entry, v6_entry]);
    assert!(retry_result.is_ok(), "{retry_result:?}");
    assert!(!path.exists());
    assert_eq!(fail_runner.remaining(), 0);
    assert_eq!(retry_runner.remaining(), 0);
}

#[test]
fn apply_eexist_persist_failure_and_host_delete_failure_reinstates_only_owned_host_for_restart() {
    type ActionStep = (
        OsCommand,
        Box<dyn FnOnce() -> Result<CommandOutput, OsProxyError> + Send>,
    );
    struct ActionRunner {
        calls: Mutex<Vec<OsCommand>>,
        steps: Mutex<VecDeque<ActionStep>>,
    }
    impl CommandRunner for ActionRunner {
        fn run(&self, program: &str, args: &[&str]) -> Result<String, OsProxyError> {
            self.run_with_stderr(program, args).map(|o| o.stdout)
        }
        fn run_with_stderr(
            &self,
            program: &str,
            args: &[&str],
        ) -> Result<CommandOutput, OsProxyError> {
            let actual = OsCommand::new(program, args.iter().copied());
            self.calls.lock().unwrap().push(actual.clone());
            let (expected, action) = self
                .steps
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| panic!("unexpected extra command: {actual:?}"));
            assert_eq!(actual, expected, "unexpected command");
            action()
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("snapshot.json");
    let tmp_path = path.with_extension("json.tmp");
    let pre_path = path.with_extension("json.pre");
    let obstruct_tmp = tmp_path.clone();

    let mut steps: Vec<ActionStep> = vec![
        ok_step(ROUTE, &["-n", "get", "default"], DEFAULT_V4),
        err_step(
            ROUTE,
            &["-n", "get", "-inet6", "default"],
            no_v6_default_err(),
        ),
    ]
    .into_iter()
    .chain(host_add_steps(ROUTE_HOST_203_EN0))
    .chain([absent_split_get(&["-n", "get", "-net", "0.0.0.0/1"])])
    .map(|(cmd, res)| -> ActionStep { (cmd, Box::new(move || res)) })
    .collect();
    steps.push((
        OsCommand::new(
            ROUTE,
            ["-n", "add", "-net", "0.0.0.0/1", "-interface", "utun10"],
        ),
        Box::new(move || {
            std::fs::create_dir(&obstruct_tmp).unwrap();
            Ok(CommandOutput {
                stdout: String::new(),
                stderr: "route: writing to routing socket: File exists\n".into(),
            })
        }),
    ));
    steps.push((
        OsCommand::new(ROUTE, ["-n", "delete", "-host", "203.0.113.5"]),
        Box::new(|| {
            Err(OsProxyError::OperationFailed(
                "injected host delete failure".into(),
            ))
        }),
    ));
    let expected_apply_calls: Vec<OsCommand> = steps.iter().map(|(cmd, _)| cmd.clone()).collect();
    let apply_runner = Arc::new(ActionRunner {
        calls: Mutex::new(Vec::new()),
        steps: Mutex::new(steps.into()),
    });
    let apply_adapter = MacOsTunnelRouteAdapter::with_runner(apply_runner.clone());
    let plan = minimal_v4_plan(vec![], vec![]);

    let apply_error = apply_tunnel_routes(&apply_adapter, &plan, &path).unwrap_err();
    let persisted = load_tunnel_snapshot(&path).unwrap().unwrap();
    let checkpoint_exists = pre_path.exists();

    std::fs::remove_dir(&tmp_path).unwrap();
    let recovery_steps = host_delete_steps().to_vec();
    let expected_recovery_calls = step_commands(&recovery_steps);
    let recovery_runner = ScriptedRunner::new(recovery_steps);
    let recovery_adapter = MacOsTunnelRouteAdapter::with_runner(recovery_runner.clone());
    let recovery = restore_tunnel_snapshot_file(&recovery_adapter, &path);

    assert!(
        matches!(apply_error, OsProxyError::RouteLeftover { .. }),
        "{apply_error:?}"
    );
    assert!(
        apply_error
            .to_string()
            .contains("injected host delete failure"),
        "{apply_error}"
    );
    assert!(
        apply_error.to_string().contains("leftover snapshot save"),
        "{apply_error}"
    );
    assert_eq!(persisted.added_routes.len(), 1);
    assert_eq!(
        persisted.added_routes[0].destination,
        "203.0.113.5/32".parse().unwrap()
    );
    assert!(!persisted.added_routes[0].preexisting);
    assert_eq!(persisted.added_routes[0].step, RouteStep::Done);
    assert!(!checkpoint_exists);
    assert_eq!(
        apply_runner.calls.lock().unwrap().clone(),
        expected_apply_calls
    );
    assert_eq!(apply_runner.steps.lock().unwrap().len(), 0);
    assert!(recovery.is_ok(), "{recovery:?}");
    assert!(!path.exists());
    assert_eq!(recovery_runner.calls(), expected_recovery_calls);
    assert_eq!(recovery_runner.remaining(), 0);
}

#[test]
fn apply_rollback_surfaces_obstructed_checkpoint_cleanup_while_preserving_leftovers() {
    type StepAction = (
        OsCommand,
        Box<dyn FnOnce() -> Result<CommandOutput, OsProxyError> + Send>,
    );
    struct HookedRunner(Mutex<VecDeque<StepAction>>);
    impl CommandRunner for HookedRunner {
        fn run(&self, program: &str, args: &[&str]) -> Result<String, OsProxyError> {
            self.run_with_stderr(program, args).map(|o| o.stdout)
        }
        fn run_with_stderr(
            &self,
            program: &str,
            args: &[&str],
        ) -> Result<CommandOutput, OsProxyError> {
            let actual = OsCommand::new(program, args.iter().copied());
            let (expected, action) = self
                .0
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| panic!("unexpected extra command: {actual:?}"));
            assert_eq!(actual, expected, "unexpected command");
            action()
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("snapshot.json");
    let tmp_path = path.with_extension("json.tmp");
    let pre_path = path.with_extension("json.pre");
    let obstruct_tmp = tmp_path.clone();
    let obstruct_pre = pre_path.clone();

    let mut steps: Vec<StepAction> = vec![
        ok_step(ROUTE, &["-n", "get", "default"], DEFAULT_V4),
        err_step(
            ROUTE,
            &["-n", "get", "-inet6", "default"],
            no_v6_default_err(),
        ),
    ]
    .into_iter()
    .chain(host_add_steps(ROUTE_HOST_203_EN0))
    .chain([absent_split_get(&["-n", "get", "-net", "0.0.0.0/1"])])
    .map(|(cmd, res)| -> StepAction { (cmd, Box::new(move || res)) })
    .collect();
    steps.push((
        OsCommand::new(
            ROUTE,
            ["-n", "add", "-net", "0.0.0.0/1", "-interface", "utun10"],
        ),
        Box::new(move || {
            std::fs::create_dir(&obstruct_tmp).unwrap();
            Ok(CommandOutput {
                stdout: String::new(),
                stderr: "route: writing to routing socket: File exists\n".into(),
            })
        }),
    ));
    steps.push((
        OsCommand::new(ROUTE, ["-n", "delete", "-host", "203.0.113.5"]),
        Box::new(move || {
            // Obstruct the consumed checkpoint path with a directory so checkpoint cleanup fails.
            std::fs::create_dir(&obstruct_pre).unwrap();
            Err(OsProxyError::OperationFailed(
                "injected host delete failure".into(),
            ))
        }),
    ));
    let runner = Arc::new(HookedRunner(Mutex::new(steps.into())));
    let adapter = MacOsTunnelRouteAdapter::with_runner(runner.clone());
    let plan = minimal_v4_plan(vec![], vec![]);

    let error = apply_tunnel_routes(&adapter, &plan, &path).unwrap_err();
    let leftover = error.leftover().expect("RouteLeftover").to_vec();

    assert!(
        error.to_string().contains("checkpoint cleanup"),
        "expected checkpoint cleanup failure in cause: {error}"
    );
    assert!(
        error.to_string().contains("injected host delete failure"),
        "{error}"
    );
    assert_eq!(leftover.len(), 1);
    assert_eq!(leftover[0].destination, "203.0.113.5/32".parse().unwrap());
    assert_eq!(runner.0.lock().unwrap().len(), 0);
}
