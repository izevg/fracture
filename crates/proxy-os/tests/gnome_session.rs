#![cfg(all(target_os = "linux", feature = "gnome-session"))]

use std::num::NonZeroU16;
use std::path::Path;
use std::process::Command;

use gio::prelude::{ProxyResolverExt, SettingsExt};
use proxy_core::consts::net::{DEFAULT_MIXED_PORT, LOOPBACK_HOST};
use proxy_os::GnomeProxySession;

const SCHEMA: &str = "org.gnome.system.proxy";
const PAC: &str = "https://pac.example.invalid/proxy.pac";

#[test]
#[ignore = "requires dbus-run-session, dconf and GNOME proxy schemas"]
fn linux_dconf_proxy_session() {
    for scenario in [
        "pac",
        "external_edit",
        "exclusive_owner",
        "pending_snapshot",
    ] {
        let config = tempfile::tempdir().unwrap();
        let runtime = tempfile::tempdir().unwrap();
        let output = Command::new("dbus-run-session")
            .arg("--")
            .arg(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "isolated_dconf_scenario",
                "--nocapture",
            ])
            .env("XDG_CONFIG_HOME", config.path())
            .env("XDG_RUNTIME_DIR", runtime.path())
            .env_remove("DCONF_PROFILE")
            .env("FRACTURE_DCONF_TEST_SCENARIO", scenario)
            .env("GSETTINGS_BACKEND", "dconf")
            .env("XDG_CURRENT_DESKTOP", "GNOME")
            .env("GIO_USE_PROXY_RESOLVER", "gnome")
            .env("G_DEBUG", "fatal-warnings")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{scenario}: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
#[ignore = "spawned by linux_dconf_proxy_session in a disposable user bus"]
fn isolated_dconf_scenario() {
    let Ok(scenario) = std::env::var("FRACTURE_DCONF_TEST_SCENARIO") else {
        return;
    };
    let config_dir = std::env::var_os("XDG_CONFIG_HOME").unwrap();
    let state_dir = Path::new(&config_dir).join("fracture");
    match scenario.as_str() {
        "pac" => restores_pac_after_process_replacement(&state_dir),
        "pac_apply" => apply_and_exit_without_cleanup(&state_dir),
        "external_edit" => keeps_newer_desktop_proxy_edit(&state_dir),
        "exclusive_owner" => denies_a_second_session_owner(&state_dir),
        "pending_snapshot" => rejects_apply_with_pending_snapshot(&state_dir),
        _ => panic!("unknown dconf test scenario"),
    }
}

fn restores_pac_after_process_replacement(state_dir: &Path) {
    let root = gio::Settings::new(SCHEMA);
    let http = root.child("http");
    root.set_string("mode", "auto").unwrap();
    root.set_string("autoconfig-url", PAC).unwrap();
    http.set_boolean("use-authentication", true).unwrap();
    gio::Settings::sync();
    assert!(http.user_value("port").is_none());
    let port = NonZeroU16::new(DEFAULT_MIXED_PORT).unwrap();

    let writer = Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "isolated_dconf_scenario"])
        .env("FRACTURE_DCONF_TEST_SCENARIO", "pac_apply")
        .output()
        .unwrap();
    assert_eq!(
        writer.status.code(),
        Some(42),
        "{}\n{}",
        String::from_utf8_lossy(&writer.stdout),
        String::from_utf8_lossy(&writer.stderr)
    );

    let active = gio::Settings::new(SCHEMA);
    let resolver = gio::ProxyResolver::default();
    let expected = format!("http://{LOOPBACK_HOST}:{port}");
    for target in ["http://example.invalid", "https://example.invalid"] {
        let candidates = resolver.lookup(target, gio::Cancellable::NONE).unwrap();
        assert_eq!(candidates[0], expected);
    }
    let candidates = resolver
        .lookup("ftp://example.invalid", gio::Cancellable::NONE)
        .unwrap();
    assert_eq!(candidates[0], format!("socks5://{LOOPBACK_HOST}:{port}"));
    let candidates = resolver
        .lookup("https://server.internal.invalid", gio::Cancellable::NONE)
        .unwrap();
    assert_eq!(candidates[0], "direct://");
    assert!(!active.child("http").boolean("use-authentication"));

    let mut replacement = GnomeProxySession::open(state_dir).unwrap();
    assert!(replacement.restore().unwrap());

    let restored = gio::Settings::new(SCHEMA);
    assert_eq!(restored.string("mode"), "auto");
    assert_eq!(restored.string("autoconfig-url"), PAC);
    let http = restored.child("http");
    assert!(http.boolean("use-authentication"));
    assert!(http.user_value("host").is_none());
    assert!(http.user_value("port").is_none());
    assert!(restored.user_value("ignore-hosts").is_none());
    assert!(!replacement.restore().unwrap());
}

fn apply_and_exit_without_cleanup(state_dir: &Path) {
    let mut session = GnomeProxySession::open(state_dir).unwrap();
    let port = NonZeroU16::new(DEFAULT_MIXED_PORT).unwrap();
    session.apply(port, &["*.internal.invalid".into()]).unwrap();
    std::process::exit(42);
}

fn keeps_newer_desktop_proxy_edit(state_dir: &Path) {
    let root = gio::Settings::new(SCHEMA);
    root.set_string("mode", "manual").unwrap();
    let http = root.child("http");
    http.set_string("host", "existing.example.invalid").unwrap();
    http.set_int("port", 8082).unwrap();
    gio::Settings::sync();
    let mut session = GnomeProxySession::open(state_dir).unwrap();
    let port = NonZeroU16::new(DEFAULT_MIXED_PORT).unwrap();
    session.apply(port, &[]).unwrap();
    let https = root.child("https");
    https.set_string("host", "edited.example.invalid").unwrap();
    https.set_int("port", 8083).unwrap();
    gio::Settings::sync();

    let restored = session.restore().unwrap();

    assert!(restored);
    let current = gio::Settings::new(SCHEMA);
    assert_eq!(current.string("mode"), "manual");
    let http = current.child("http");
    assert_eq!(http.string("host"), "existing.example.invalid");
    assert_eq!(http.int("port"), 8082);
    let https = current.child("https");
    assert_eq!(https.string("host"), "edited.example.invalid");
    assert_eq!(https.int("port"), 8083);
}

fn denies_a_second_session_owner(state_dir: &Path) {
    let owner = GnomeProxySession::open(state_dir).unwrap();

    let second = GnomeProxySession::open(state_dir);

    assert!(second.is_err());
    drop(owner);
    assert!(GnomeProxySession::open(state_dir).is_ok());
}

fn rejects_apply_with_pending_snapshot(state_dir: &Path) {
    let root = gio::Settings::new(SCHEMA);
    root.set_string("mode", "auto").unwrap();
    gio::Settings::sync();
    let mut session = GnomeProxySession::open(state_dir).unwrap();
    let port = NonZeroU16::new(DEFAULT_MIXED_PORT).unwrap();
    let other_port = NonZeroU16::new(DEFAULT_MIXED_PORT + 1).unwrap();
    session.apply(port, &[]).unwrap();

    let second_apply = session.apply(other_port, &[]);

    assert!(second_apply.is_err());
    assert_eq!(root.child("http").int("port"), i32::from(port.get()));
    assert!(session.restore().unwrap());
    assert_eq!(root.string("mode"), "auto");
    assert!(root.child("http").user_value("port").is_none());
}
