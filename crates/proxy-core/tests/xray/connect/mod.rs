//! Connect carousel: planner goldens, overlay immutables, probe config, integration.
//!
//! Fixtures are synthetic links only. Regenerate goldens with
//! `UPDATE_GOLDEN=1 cargo test -p proxy-core --test xray connect`.

use proxy_core::protocol::vless::parsed_vless_profile_from_link;
use serde_json::Value;
use std::path::{Path, PathBuf};

mod overlay;
mod planner;
mod probe;

pub const PBK: &str = "kXaExRkDbOe9iLXO3AZpsNyvKbwNyCGWNuGNeDtII1Y";

pub fn reality_xhttp_link() -> String {
    format!("vless://11111111-1111-1111-1111-111111111111@xh.example.com:443?type=xhttp&security=reality&pbk={PBK}&sni=xh.example.com&fp=chrome&sid=ab12cd34&spx=%2F&path=/stream/v1&host=xh.example.com&mode=stream-up")
}

pub fn tls_ws_link() -> String {
    "vless://22222222-2222-2222-2222-222222222222@ws.example.com:443?type=ws&security=tls&fp=chrome&alpn=h2,http/1.1&path=/ws&host=ws.example.com".to_string()
}

pub fn reality_tcp_link() -> String {
    format!("vless://33333333-3333-3333-3333-333333333333@tcp.example.com:443?type=tcp&security=reality&pbk={PBK}&sni=tcp.example.com&fp=chrome&flow=xtls-rprx-vision")
}

pub fn ws_plain_link() -> String {
    "vless://44444444-4444-4444-4444-444444444444@plain.example.com:80?type=ws&security=none&path=/p".to_string()
}

pub fn outbound(link: &str) -> Value {
    parsed_vless_profile_from_link(link, "proxy-test-1")
        .expect("synthetic link parses")
        .outbound
}

pub fn golden_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/xray/connect/golden")
        .join(name)
}

pub fn assert_golden(name: &str, value: &Value) {
    let actual = serde_json::to_string_pretty(value).unwrap() + "\n";
    let path = golden_path(name);
    if std::env::var("UPDATE_GOLDEN").is_ok() {
        std::fs::write(&path, &actual).unwrap();
    }
    let expected = std::fs::read_to_string(&path).expect("golden file");
    assert_eq!(actual, expected, "golden drift: {name}");
}
