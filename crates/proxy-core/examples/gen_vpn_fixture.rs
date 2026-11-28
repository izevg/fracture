//! Write the hand-maintained Android VPN transition fixture from the Rust oracle.

use std::fs;

fn main() {
    let path = proxy_core::config::mobile::android_vpn_fixture_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create vpn fixture directory");
    }
    let document = proxy_core::config::mobile::android_vpn_fixture_document();
    let rendered = serde_json::to_string_pretty(&document).expect("render fixture") + "\n";
    fs::write(&path, rendered).expect("write vpn_transitions.json");
    println!("wrote {}", path.display());
}
