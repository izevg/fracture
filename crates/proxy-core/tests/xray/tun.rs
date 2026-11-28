//! Golden JSON for the desktop `tun` xray config, validated by `xray run -test`.
//!
//! Regenerate goldens with `UPDATE_GOLDEN=1 cargo test -p proxy-core --test xray`.

use proxy_core::{
    build_xray_config, IpcErrorKind, TransportTuningConfig, XrayBuildInput, XrayInboundProfile,
};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

const REALITY_LINK: &str = "vless://11111111-1111-1111-1111-111111111111@reality.example.com:443?type=tcp&security=reality&pbk=kXaExRkDbOe9iLXO3AZpsNyvKbwNyCGWNuGNeDtII1Y&sni=reality.example.com&fp=chrome";
const WS_LINK: &str = "vless://22222222-2222-2222-2222-222222222222@ws.example.com:443?type=ws&security=tls&path=/ws&host=ws.example.com";

struct Case {
    golden: &'static str,
    profile: XrayInboundProfile,
    iface: &'static str,
}

fn cases() -> Vec<Case> {
    vec![
        Case {
            golden: "desktop_tun_macos.json",
            profile: XrayInboundProfile::DesktopTun {
                name: "utun10".into(),
                mtu: 1500,
                ipv6: false,
            },
            iface: "en0",
        },
        Case {
            golden: "desktop_tun_windows.json",
            profile: XrayInboundProfile::DesktopTun {
                name: "Fracture".into(),
                mtu: 1400,
                ipv6: true,
            },
            iface: "Ethernet",
        },
        Case {
            golden: "desktop_tun_linux.json",
            profile: XrayInboundProfile::DesktopTun {
                name: "fracture0".into(),
                mtu: 1500,
                ipv6: false,
            },
            iface: "eth0",
        },
    ]
}

fn build(case: &Case) -> Value {
    let input = XrayBuildInput {
        port: 12_334,
        links: vec![REALITY_LINK.to_string(), WS_LINK.to_string()],
        whitelist: &[],
        bypass: &[],
        inbound_profile: case.profile.clone(),
        transport_tuning: TransportTuningConfig::default(),
        selected_profile_tag: None,
        bind_interface: Some(case.iface),
        connect_overlay: None,
    };
    build_xray_config(&input).expect("build").config
}

fn golden_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/xray/golden")
        .join(name)
}

#[test]
fn desktop_tun_matches_golden() {
    for case in cases() {
        let actual = serde_json::to_string_pretty(&build(&case)).unwrap() + "\n";
        let path = golden_path(case.golden);
        if std::env::var("UPDATE_GOLDEN").is_ok() {
            std::fs::write(&path, &actual).unwrap();
        }
        let expected = std::fs::read_to_string(&path).expect("golden file");
        assert_eq!(actual, expected, "golden drift: {}", case.golden);
    }
}

#[test]
fn desktop_tun_binds_every_outbound_and_routes_dns() {
    for case in cases() {
        let config = build(&case);
        for outbound in config["outbounds"].as_array().unwrap() {
            let tag = outbound["tag"].as_str().unwrap();
            if tag == "block" {
                continue;
            }
            assert_eq!(
                outbound["streamSettings"]["sockopt"]["interface"], case.iface,
                "outbound {tag} not bound"
            );
        }
        let inbounds = config["inbounds"].as_array().unwrap();
        assert_eq!(
            inbounds[0]["tag"],
            proxy_core::consts::net::TUNNEL_INBOUND_TAG
        );
        assert_eq!(
            inbounds[0]["settings"]["name"],
            match &case.profile {
                XrayInboundProfile::DesktopTun { name, .. } => name.as_str(),
                _ => unreachable!(),
            }
        );
        assert_eq!(inbounds[1]["tag"], "mixed-in");
        let rules = config["routing"]["rules"].as_array().unwrap();
        assert_eq!(rules[2]["port"], "53");
        assert_eq!(
            rules[2]["inboundTag"][0],
            proxy_core::consts::net::TUNNEL_INBOUND_TAG
        );
        assert_eq!(rules[2]["network"], "tcp,udp");
        assert_eq!(rules[2]["outboundTag"], "dns-out");
    }
}

fn build_with(links: &[&str], profile: XrayInboundProfile, iface: Option<&'static str>) -> Value {
    let input = XrayBuildInput {
        port: 12_334,
        links: links.iter().map(|l| l.to_string()).collect(),
        whitelist: &[],
        bypass: &[],
        inbound_profile: profile,
        transport_tuning: TransportTuningConfig::default(),
        selected_profile_tag: None,
        bind_interface: iface,
        connect_overlay: None,
    };
    build_xray_config(&input).expect("config").config
}

fn tun_profiles() -> Vec<(XrayInboundProfile, Option<&'static str>)> {
    let desktop = |ipv6| XrayInboundProfile::DesktopTun {
        name: "utun10".into(),
        mtu: 1500,
        ipv6,
    };
    vec![
        (XrayInboundProfile::AndroidTun, None),
        (desktop(false), Some("en0")),
        (desktop(true), Some("en0")),
    ]
}

fn vless(host: &str, id: char) -> String {
    format!(
        "vless://{0}{0}{0}{0}{0}{0}{0}{0}-1111-1111-1111-111111111111@{host}:443?type=tcp&security=reality&pbk=kXaExRkDbOe9iLXO3AZpsNyvKbwNyCGWNuGNeDtII1Y&sni={host}&fp=chrome",
        id
    )
}

fn server_addresses(config: &Value) -> Vec<String> {
    config["dns"]["servers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["address"].as_str().expect("object server").to_string())
        .collect()
}

#[test]
fn tun_dns_domain_server_gets_full_bootstrap_entries() {
    let link = vless("proxy.example.test", '1');
    for (profile, iface) in tun_profiles() {
        let android = matches!(profile, XrayInboundProfile::AndroidTun);
        let config = build_with(&[&link], profile, iface);
        let servers = config["dns"]["servers"].as_array().unwrap();
        let mut expected: Vec<&str> = vec!["1.1.1.1", "8.8.8.8"];
        if android {
            expected.push("localhost");
        }
        expected.extend(["tcp://1.1.1.1:53", "tcp://8.8.8.8:53"]);
        let got: Vec<&str> = servers
            .iter()
            .map(|s| s["address"].as_str().unwrap())
            .collect();
        assert_eq!(got, expected);
        let bootstrap = expected.len() - 2;
        for server in &servers[..bootstrap] {
            assert_eq!(
                server["domains"],
                serde_json::json!(["full:proxy.example.test"])
            );
            assert_eq!(server["skipFallback"], true);
        }
        for server in &servers[bootstrap..] {
            assert!(server.get("domains").is_none());
            assert_eq!(server["skipFallback"], false);
        }
    }
}

#[test]
fn tun_dns_ip_only_server_has_no_bootstrap_entries() {
    let link = vless("203.0.113.7", '1');
    let v6 = vless("[2001:db8::1]", '2');
    for (profile, iface) in tun_profiles() {
        let config = build_with(&[&link, &v6], profile, iface);
        assert_eq!(
            server_addresses(&config),
            ["tcp://1.1.1.1:53", "tcp://8.8.8.8:53"]
        );
        for server in config["dns"]["servers"].as_array().unwrap() {
            assert!(server.get("domains").is_none(), "empty domains matches all");
        }
    }
}

#[test]
fn tun_dns_same_host_is_deduped_and_sorted() {
    let a = vless("proxy.example.test", '1');
    let b = vless("proxy.example.test", '2');
    let c = vless("alpha.example.test", '3');
    let config = build_with(&[&a, &b, &c], XrayInboundProfile::AndroidTun, None);
    assert_eq!(
        config["dns"]["servers"][0]["domains"],
        serde_json::json!(["full:alpha.example.test", "full:proxy.example.test"])
    );
}

#[test]
fn tun_dns_bootstrap_hostnames_are_lowercased() {
    let a = vless("Reality.Example.COM", '1');
    let b = vless("reality.example.com", '2');
    for (profile, iface) in tun_profiles() {
        let config = build_with(&[&a, &b], profile, iface);
        let servers = config["dns"]["servers"].as_array().unwrap();
        let bootstrap: Vec<_> = servers
            .iter()
            .filter(|s| s.get("domains").is_some())
            .collect();
        assert!(!bootstrap.is_empty());
        for server in bootstrap {
            assert_eq!(
                server["domains"],
                serde_json::json!(["full:reality.example.com"])
            );
        }
    }
}

#[test]
fn tun_dns_android_has_no_domainless_localhost() {
    for link in [vless("proxy.example.test", '1'), vless("203.0.113.7", '1')] {
        let config = build_with(&[&link], XrayInboundProfile::AndroidTun, None);
        for server in config["dns"]["servers"].as_array().unwrap() {
            assert!(!server.is_string(), "bare string server: {server}");
            if server["address"] == "localhost" {
                assert!(server["domains"].as_array().is_some_and(|d| !d.is_empty()));
            }
        }
    }
}

#[test]
fn tun_dns_remote_tcp_routes_to_proxy_before_direct() {
    let one = vless("proxy.example.test", '1');
    let two = vless("proxy2.example.test", '2');
    for (profile, iface) in tun_profiles() {
        for links in [vec![one.as_str()], vec![one.as_str(), two.as_str()]] {
            let config = build_with(&links, profile.clone(), iface);
            let rules = config["routing"]["rules"].as_array().unwrap();
            let pos = |pred: &dyn Fn(&Value) -> bool| rules.iter().position(pred).unwrap();
            let internal = |r: &Value| r["inboundTag"] == serde_json::json!(["dns-internal"]);
            let tcp = pos(&|r| internal(r) && r["network"] == "tcp");
            let direct = pos(&|r| internal(r) && r["outboundTag"] == "direct");
            let dns_out = pos(&|r| r["outboundTag"] == "dns-out");
            assert!(tcp < direct && direct < dns_out);
            if links.len() == 1 {
                assert!(rules[tcp]["outboundTag"]
                    .as_str()
                    .unwrap()
                    .starts_with("proxy-"));
                assert!(rules[tcp].get("balancerTag").is_none());
            } else {
                assert_eq!(rules[tcp]["balancerTag"], "proxy-auto");
                assert!(rules[tcp].get("outboundTag").is_none());
            }
        }
    }
}

#[test]
fn desktop_mixed_has_no_dns_section() {
    let config = build_with(
        &[&vless("proxy.example.test", '1')],
        XrayInboundProfile::DesktopMixed,
        None,
    );
    assert!(config.get("dns").is_none());
    let rules = config["routing"]["rules"].as_array().unwrap();
    assert!(rules
        .iter()
        .all(|r| r["inboundTag"] != serde_json::json!(["dns-internal"])));
}

#[test]
fn desktop_tun_requires_bind_interface() {
    let input = XrayBuildInput {
        port: 12_334,
        links: vec![REALITY_LINK.to_string()],
        whitelist: &[],
        bypass: &[],
        inbound_profile: cases().remove(0).profile,
        transport_tuning: TransportTuningConfig::default(),
        selected_profile_tag: None,
        bind_interface: None,
        connect_overlay: None,
    };
    let error = build_xray_config(&input).expect_err("must fail");
    assert_eq!(error.kind, IpcErrorKind::InvalidInput);
    assert_eq!(error.code, "validation.bind_interface_required");
}

fn locate_xray_binary() -> Option<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    [
        "target/xray/aarch64-apple-darwin/xray",
        "target/xray/x86_64-apple-darwin/xray",
        "target/xray/x86_64-unknown-linux-gnu/xray",
        "target/xray/x86_64-pc-windows-msvc/xray.exe",
        "target/xray/aarch64-pc-windows-msvc/xray.exe",
    ]
    .iter()
    .map(|candidate| root.join(candidate))
    .find(|path| path.is_file())
}

#[test]
fn desktop_tun_goldens_pass_xray_test() {
    let Some(xray) = locate_xray_binary() else {
        if std::env::var("FRACTURE_REQUIRE_XRAY_TESTS")
            .map(|value| value == "1" || value.eq_ignore_ascii_case("true"))
            .unwrap_or(false)
        {
            panic!("built Xray binary required in target/xray/");
        }
        eprintln!("skip: no built Xray binary in target/xray/");
        return;
    };
    for case in cases() {
        // 1) Config minus the tun inbound: creating a tun device needs root, so
        //    everything else (outbounds, sockopt, dns, routing) is validated strictly.
        let mut config: Value =
            serde_json::from_str(&std::fs::read_to_string(golden_path(case.golden)).unwrap())
                .unwrap();
        config["inbounds"]
            .as_array_mut()
            .unwrap()
            .retain(|inbound| inbound["protocol"] != "tun");
        let stripped = std::env::temp_dir().join(format!(
            "fracture-tun-golden-{}-{}",
            std::process::id(),
            case.golden
        ));
        std::fs::write(&stripped, serde_json::to_string(&config).unwrap()).unwrap();
        let output = run_xray_test(&xray, &stripped);
        let _ = std::fs::remove_file(&stripped);
        assert!(
            output.status.success(),
            "xray -test (no tun) failed for {}: {}",
            case.golden,
            combined(&output)
        );

        // 2) Full golden: parse must succeed; unprivileged runs may only fail at
        //    server creation (tun device / wintun), never at config load.
        let output = run_xray_test(&xray, &golden_path(case.golden));
        let text = combined(&output);
        assert!(
            output.status.success() || text.contains("failed to create server"),
            "xray -test failed to parse {}: {text}",
            case.golden
        );
    }
}

fn build_mixed(links: Vec<String>) -> Value {
    let input = XrayBuildInput {
        port: 12_334,
        links,
        whitelist: &[],
        bypass: &[],
        inbound_profile: XrayInboundProfile::DesktopMixed,
        transport_tuning: TransportTuningConfig::default(),
        selected_profile_tag: None,
        bind_interface: None,
        connect_overlay: None,
    };
    build_xray_config(&input).expect("build").config
}

#[test]
fn desktop_mixed_single_outbound_matches_golden_without_balancer() {
    let config = build_mixed(vec![REALITY_LINK.to_string()]);
    assert!(config["routing"].get("balancers").is_none());
    let actual = serde_json::to_string_pretty(&config).unwrap() + "\n";
    let path = golden_path("desktop_mixed_single.json");
    if std::env::var("UPDATE_GOLDEN").is_ok() {
        std::fs::write(&path, &actual).unwrap();
    }
    let expected = std::fs::read_to_string(&path).expect("golden file");
    assert_eq!(actual, expected, "golden drift: desktop_mixed_single.json");
}

#[test]
fn desktop_mixed_single_and_multi_pass_xray_test() {
    let Some(xray) = locate_xray_binary() else {
        eprintln!("skip: no built Xray binary in target/xray/");
        return;
    };
    let shapes = [
        ("single", vec![REALITY_LINK.to_string()]),
        ("multi", vec![REALITY_LINK.to_string(), WS_LINK.to_string()]),
    ];
    for (name, links) in shapes {
        let path =
            std::env::temp_dir().join(format!("fracture-mixed-{name}-{}.json", std::process::id()));
        std::fs::write(&path, serde_json::to_string(&build_mixed(links)).unwrap()).unwrap();
        let output = run_xray_test(&xray, &path);
        let _ = std::fs::remove_file(&path);
        assert!(
            output.status.success(),
            "xray -test failed for {name}: {}",
            combined(&output)
        );
    }
}

fn run_xray_test(xray: &Path, config: &Path) -> std::process::Output {
    Command::new(xray)
        .args(["run", "-test", "-c"])
        .arg(config)
        .output()
        .expect("spawn xray")
}

fn combined(output: &std::process::Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}
