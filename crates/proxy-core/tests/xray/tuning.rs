//! Gated integration: tuning presets must pass `xray run -test` when a desktop Xray binary exists.

use proxy_core::xray::tuning::TransportTuningProfile;
use proxy_core::{build_xray_config, TransportTuningConfig, XrayBuildInput, XrayInboundProfile};
use std::path::Path;
use std::process::Command;

fn xhttp_reality_link(host: &str) -> String {
    format!(
        "vless://11111111-1111-1111-1111-111111111111@{host}:443?type=xhttp&security=reality&pbk=kXaExRkDbOe9iLXO3AZpsNyvKbwNyCGWNuGNeDtII1Y&sni={host}&fp=chrome&flow=xtls-rprx-vision&path=/stream/v1&host={host}"
    )
}

fn locate_xray_binary() -> Option<std::path::PathBuf> {
    let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let candidates = [
        "target/xray/x86_64-unknown-linux-gnu/xray",
        "target/xray/aarch64-unknown-linux-gnu/xray",
        "target/xray/aarch64-apple-darwin/xray",
        "target/xray/x86_64-apple-darwin/xray",
        "target/xray/x86_64-pc-windows-msvc/xray.exe",
        "target/xray/aarch64-pc-windows-msvc/xray.exe",
    ];
    for candidate in candidates {
        let path = workspace_root.join(candidate);
        if path.is_file() {
            return Some(path);
        }
    }
    None
}

fn xray_test_config(xray_bin: &Path, config: &serde_json::Value) -> bool {
    let temp =
        std::env::temp_dir().join(format!("fracture-tuning-test-{}.json", std::process::id()));
    let payload = serde_json::to_string(config).expect("serialize config");
    if std::fs::write(&temp, payload).is_err() {
        return false;
    }
    let status = Command::new(xray_bin)
        .args(["run", "-test", "-c"])
        .arg(&temp)
        .status();
    let _ = std::fs::remove_file(&temp);
    status.map(|s| s.success()).unwrap_or(false)
}

fn preset_passes_xray_test(profile: TransportTuningProfile, custom_overlay: Option<String>) {
    let Some(xray_bin) = locate_xray_binary() else {
        if std::env::var("FRACTURE_REQUIRE_XRAY_TESTS")
            .map(|value| value == "1" || value.eq_ignore_ascii_case("true"))
            .unwrap_or(false)
        {
            panic!("built Xray binary required in target/xray/ (set FRACTURE_REQUIRE_XRAY_TESTS only after ./build/xray/build.sh)");
        }
        eprintln!("skip: no built Xray binary in target/xray/");
        return;
    };

    let profile_label = format!("{:?}", profile);
    let input = XrayBuildInput {
        port: 12_334,
        links: vec![xhttp_reality_link("entry.example.com")],
        whitelist: &[],
        bypass: &[],
        inbound_profile: XrayInboundProfile::DesktopMixed,
        transport_tuning: TransportTuningConfig {
            profile,
            custom_overlay,
        },
        selected_profile_tag: None,
        bind_interface: None,
        connect_overlay: None,
    };

    let result = build_xray_config(&input).expect("build config");
    assert!(
        xray_test_config(&xray_bin, &result.config),
        "preset {profile_label} failed xray run -test"
    );
}

#[test]
fn conservative_preset_passes_xray_test_when_binary_available() {
    preset_passes_xray_test(TransportTuningProfile::Conservative, None);
}

#[test]
fn xhttp_stream_up_preset_passes_xray_test_when_binary_available() {
    preset_passes_xray_test(TransportTuningProfile::XhttpStreamUp, None);
}

#[test]
fn xhttp_packet_up_preset_passes_xray_test_when_binary_available() {
    preset_passes_xray_test(TransportTuningProfile::XhttpPacketUp, None);
}

#[test]
fn fragment_experimental_preset_passes_xray_test_when_binary_available() {
    preset_passes_xray_test(TransportTuningProfile::FragmentExperimental, None);
}

#[test]
fn custom_json_overlay_preset_passes_xray_test_when_binary_available() {
    let overlay = serde_json::json!({
        "sockopt": { "tcpFastOpen": true },
        "xhttp_mode": "packet-up",
    });
    preset_passes_xray_test(
        TransportTuningProfile::CustomJsonOverlay,
        Some(overlay.to_string()),
    );
}

#[test]
fn finalmask_experimental_preset_passes_xray_test_when_binary_available() {
    preset_passes_xray_test(TransportTuningProfile::FinalmaskExperimental, None);
}
