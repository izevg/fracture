//! Probe-core config golden, tag hygiene, and `xray run -test`.

use proxy_core::xray::connect::{build_probe_config, plan_candidates, ProbeConfigError};
use serde_json::Value;
use std::path::PathBuf;
use std::process::Command;

use super::{assert_golden, outbound, reality_xhttp_link};

const FIRST_PORT: u16 = 40_100;
const AUTH: (&str, &str) = ("probe-user", "probe-pass");

fn config_with(bind: Option<&str>) -> Value {
    let ob = outbound(&reality_xhttp_link());
    let cands = plan_candidates(&ob, None);
    build_probe_config(&ob, &cands, FIRST_PORT, AUTH, bind).expect("probe config")
}

fn config() -> Value {
    config_with(None)
}

#[test]
fn probe_config_bound_matches_golden() {
    assert_golden("probe_config_bound.json", &config_with(Some("en0")));
}

#[test]
fn bind_interface_covers_probe_and_frag_outbounds_only() {
    let cfg = config_with(Some("en0"));
    let mut frag_seen = false;
    for ob in cfg["outbounds"].as_array().unwrap() {
        let tag = ob["tag"].as_str().unwrap();
        let iface = &ob["streamSettings"]["sockopt"]["interface"];
        if tag.starts_with("probe-") || tag.starts_with("frag-") {
            assert_eq!(iface, "en0", "{tag}");
            frag_seen |= tag.starts_with("frag-");
        } else {
            assert!(iface.is_null(), "{tag} must stay unbound");
        }
    }
    assert!(frag_seen, "fixture must exercise a frag outbound");
    // None leaves every outbound without an interface.
    assert!(!config().to_string().contains("\"interface\""));
}

#[test]
fn bind_interface_keeps_profile_interface() {
    let mut ob = outbound(&reality_xhttp_link());
    ob["streamSettings"]["sockopt"] = serde_json::json!({ "interface": "profile0" });
    let cands = plan_candidates(&ob, None);
    let cfg = build_probe_config(&ob, &cands, FIRST_PORT, AUTH, Some("en0")).unwrap();
    assert_eq!(
        cfg["outbounds"][0]["streamSettings"]["sockopt"]["interface"],
        "profile0"
    );
}

#[test]
fn port_range_overflow_is_a_typed_error() {
    let ob = outbound(&reality_xhttp_link());
    let cands = plan_candidates(&ob, None);
    assert!(cands.len() > 1);
    let last = u16::MAX - (cands.len() as u16 - 2);
    let err = build_probe_config(&ob, &cands, last, AUTH, None).unwrap_err();
    assert!(matches!(err, ProbeConfigError::PortOverflow { .. }));
    // Exact fit still works.
    let fit = u16::MAX - (cands.len() as u16 - 1);
    assert!(build_probe_config(&ob, &cands, fit, AUTH, None).is_ok());
}

#[test]
fn probe_config_matches_golden() {
    assert_golden("probe_config.json", &config());
}

#[test]
fn probe_config_hygiene() {
    let cfg = config();
    for key in ["metrics", "burstObservatory", "observatory", "dns", "stats"] {
        assert!(cfg.get(key).is_none(), "{key} must be absent");
    }
    assert_eq!(cfg["log"]["loglevel"], "warning");
    for ob in cfg["outbounds"].as_array().unwrap() {
        let tag = ob["tag"].as_str().unwrap();
        assert!(!tag.starts_with("proxy-"), "{tag}");
    }
    let inbounds = cfg["inbounds"].as_array().unwrap();
    assert_eq!(inbounds.len(), 6);
    for (i, inbound) in inbounds.iter().enumerate() {
        assert_eq!(inbound["protocol"], "socks");
        assert_eq!(inbound["tag"], format!("probe-in-{i}"));
        assert_eq!(inbound["listen"], "127.0.0.1");
        assert_eq!(inbound["port"], FIRST_PORT + i as u16);
        assert_eq!(inbound["settings"]["auth"], "password");
        assert_eq!(inbound["settings"]["accounts"][0]["user"], AUTH.0);
        assert_eq!(inbound["settings"]["accounts"][0]["pass"], AUTH.1);
        assert_eq!(inbound["settings"]["udp"], false);
    }
    let rules = cfg["routing"]["rules"].as_array().unwrap();
    assert_eq!(rules.len(), 6);
    for (i, rule) in rules.iter().enumerate() {
        assert_eq!(rule["inboundTag"][0], format!("probe-in-{i}"));
        assert_eq!(rule["outboundTag"], format!("probe-{i}"));
    }
}

fn locate_xray() -> Option<PathBuf> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    [
        "target/xray/aarch64-apple-darwin/xray",
        "target/xray/x86_64-apple-darwin/xray",
        "target/xray/x86_64-unknown-linux-gnu/xray",
        "target/xray/aarch64-unknown-linux-gnu/xray",
        "target/xray/x86_64-pc-windows-msvc/xray.exe",
        "target/xray/aarch64-pc-windows-msvc/xray.exe",
    ]
    .iter()
    .map(|c| root.join(c))
    .find(|p| p.is_file())
}

#[test]
fn probe_config_passes_xray_test_when_binary_available() {
    let Some(xray) = locate_xray() else {
        if std::env::var("FRACTURE_REQUIRE_XRAY_TESTS").is_ok_and(|v| v == "1" || v == "true") {
            panic!("built Xray binary required in target/xray/");
        }
        eprintln!("skip: no built Xray binary in target/xray/");
        return;
    };
    for (n, bind) in [None, Some("lo0")].into_iter().enumerate() {
        let path =
            std::env::temp_dir().join(format!("fracture-probe-{}-{n}.json", std::process::id()));
        std::fs::write(&path, serde_json::to_string(&config_with(bind)).unwrap()).unwrap();
        let out = Command::new(&xray)
            .args(["run", "-test", "-c"])
            .arg(&path)
            .output()
            .expect("spawn xray");
        let _ = std::fs::remove_file(&path);
        assert!(
            out.status.success(),
            "xray -test failed (bind={bind:?}): {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
