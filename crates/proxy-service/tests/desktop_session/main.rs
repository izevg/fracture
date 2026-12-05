#![cfg(all(target_os = "linux", feature = "gnome-session"))]

use std::num::NonZeroU16;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

use proxy_core::consts::net::DEFAULT_MIXED_PORT;
use proxy_core::consts::service::DESKTOP_PROXY_VERSION;
use proxy_core::state::desktop_proxy::{
    DesktopProxyAttach, DesktopProxyCommand, DesktopProxyRegistration, DesktopProxyResult,
};
use proxy_core::{IpcCommand, IpcResponse};
use proxy_ipc::{
    desktop_proxy, read_frame, write_frame, IpcClient, PlatformListener, PlatformStream,
};
use tokio::process::{Child, Command};
use tokio::sync::mpsc;
use tokio::time::timeout;

const BUDGET: Duration = Duration::from_secs(12);
const SCHEMA: &str = "org.gnome.system.proxy";

#[path = "../support/mod.rs"]
mod support;

#[tokio::test]
#[ignore = "run as root in an isolated Linux system with a dconf test user"]
async fn worker_applies_and_restores_on_a_root_service_socket() {
    assert_eq!(unsafe { libc::geteuid() }, 0);
    let user = std::env::var("FRACTURE_TEST_DESKTOP_USER").expect("set test user");
    let socket_group = std::env::var("FRACTURE_SOCKET_GROUP").expect("set test socket group");
    let uid = user_id(&user).await;
    assert_ne!(uid, 0);
    let fixture = tempfile::tempdir().unwrap();
    let session_dir = prepare_worker_dir(fixture.path(), uid).await;

    let endpoint = fixture.path().join("ipc.sock");
    let listener = PlatformListener::bind(&endpoint).await.unwrap();
    let (sender, mut sessions) = mpsc::channel(1);
    let server = tokio::spawn(async move {
        desktop_proxy::accept_connections(
            &listener,
            |command, _, _| async move {
                assert_eq!(command, IpcCommand::GetStatus);
                vec![IpcResponse::ok()]
            },
            move |pending| {
                let sender = sender.clone();
                async move {
                    let authenticated_uid = pending.uid();
                    let connection = pending.accept().await.unwrap();
                    let _ = sender.send((authenticated_uid, connection)).await;
                }
            },
        )
        .await
    });
    let rejected_admin = attempt_registration_as_root(&endpoint).await;
    let mut worker = start_worker(&user, &endpoint, &session_dir);
    let port = NonZeroU16::new(DEFAULT_MIXED_PORT).unwrap();
    let apply = DesktopProxyCommand::Apply {
        port,
        bypass: vec![],
    };

    let (authenticated_uid, mut session) = timeout(BUDGET, sessions.recv())
        .await
        .unwrap_or_else(|_| panic!("worker failed to register with socket group {socket_group}"))
        .unwrap();
    let first_apply = session.request(apply.clone()).await.unwrap();
    let active_mode = read_mode(&user, &session_dir).await;
    let explicit_restore = session.request(DesktopProxyCommand::Restore).await.unwrap();
    let restored_mode = read_mode(&user, &session_dir).await;
    let second_apply = session.request(apply).await.unwrap();
    let mut old_client = IpcClient::connect_to(endpoint.to_str().unwrap())
        .await
        .unwrap();
    let old_response = old_client.call(IpcCommand::GetStatus).await.unwrap();
    drop(session);
    let worker_exit = timeout(BUDGET, worker.wait()).await.unwrap().unwrap();
    let disconnected_mode = read_mode(&user, &session_dir).await;

    assert_eq!(rejected_admin, DesktopProxyRegistration::Rejected);
    assert_eq!(authenticated_uid, uid);
    assert_eq!(first_apply, DesktopProxyResult::Applied);
    assert_eq!(active_mode, "'manual'");
    assert_eq!(explicit_restore, DesktopProxyResult::Restored);
    assert_eq!(restored_mode, "'auto'");
    assert_eq!(second_apply, DesktopProxyResult::Applied);
    assert_eq!(old_response, vec![IpcResponse::Ok]);
    assert!(
        worker_exit.success(),
        "worker failed to restore on socket loss"
    );
    assert_eq!(disconnected_mode, "'auto'");
    assert!(!session_dir
        .join("state/fracture/gnome-proxy-snapshot.json")
        .exists());
    server.abort();
}

async fn attempt_registration_as_root(endpoint: &Path) -> DesktopProxyRegistration {
    let mut connection = PlatformStream::connect(endpoint).await.unwrap();
    let attach = DesktopProxyAttach::DesktopProxySession {
        version: DESKTOP_PROXY_VERSION,
    };
    write_frame(&mut connection, &serde_json::to_vec(&attach).unwrap())
        .await
        .unwrap();
    serde_json::from_slice(&read_frame(&mut connection).await.unwrap()).unwrap()
}

async fn prepare_worker_dir(fixture: &Path, uid: u32) -> std::path::PathBuf {
    std::fs::set_permissions(fixture, std::fs::Permissions::from_mode(0o755)).unwrap();
    let session_dir = fixture.join("user");
    for dir in [
        session_dir.clone(),
        session_dir.join("config"),
        session_dir.join("runtime"),
        session_dir.join("state"),
    ] {
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    assert!(Command::new("chown")
        .arg("-R")
        .arg(uid.to_string())
        .arg(&session_dir)
        .status()
        .await
        .unwrap()
        .success());

    session_dir
}

fn start_worker(user: &str, endpoint: &Path, dir: &Path) -> Child {
    const SCRIPT: &str = r#"
        gsettings set org.gnome.system.proxy mode "'auto'"
        gsettings set org.gnome.system.proxy autoconfig-url "'https://pac.example.invalid/proxy.pac'"
        "$1" &
        worker=$!
        printf '%s\n' "$worker" > "$XDG_STATE_HOME/worker.pid"
        wait "$worker" || :
        test "$(gsettings get org.gnome.system.proxy mode)" = "'auto'"
        test "$(gsettings get org.gnome.system.proxy autoconfig-url)" = "'https://pac.example.invalid/proxy.pac'"
    "#;
    Command::new("runuser")
        .args(["-u", user, "--", "env"])
        .arg(format!("FRACTURE_IPC={}", endpoint.display()))
        .arg(format!("XDG_CONFIG_HOME={}", dir.join("config").display()))
        .arg(format!("XDG_RUNTIME_DIR={}", dir.join("runtime").display()))
        .arg(format!("XDG_STATE_HOME={}", dir.join("state").display()))
        .args([
            "GSETTINGS_BACKEND=dconf",
            "XDG_CURRENT_DESKTOP=GNOME",
            "G_DEBUG=fatal-warnings",
            "dbus-run-session",
            "--",
            "sh",
            "-euc",
            SCRIPT,
            "fixture",
        ])
        .arg(env!("CARGO_BIN_EXE_fracture-proxy-session"))
        .kill_on_drop(true)
        .spawn()
        .unwrap()
}

async fn user_id(user: &str) -> u32 {
    let result = Command::new("id")
        .args(["-u", user])
        .output()
        .await
        .unwrap();
    assert!(result.status.success());
    String::from_utf8(result.stdout)
        .unwrap()
        .trim()
        .parse()
        .unwrap()
}

async fn read_mode(user: &str, dir: &Path) -> String {
    let result = Command::new("runuser")
        .args(["-u", user, "--", "env"])
        .arg(format!("XDG_CONFIG_HOME={}", dir.join("config").display()))
        .arg(format!("XDG_RUNTIME_DIR={}", dir.join("runtime").display()))
        .args([
            "GSETTINGS_BACKEND=dconf",
            "gsettings",
            "get",
            SCHEMA,
            "mode",
        ])
        .output()
        .await
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap().trim().to_owned()
}

#[tokio::test]
async fn linux_proxy_requires_a_registered_desktop_before_starting() {
    use proxy_core::{AppConfig, ConnectionMode, IpcErrorKind};
    use proxy_service::runtime::desktop::DesktopSessions;
    use proxy_service::runtime::engine::XrayEngine;
    use proxy_service::state::InnerState;

    let fixture = tempfile::tempdir().unwrap();
    let config_path = fixture.path().join("app.toml");
    let engine = XrayEngine::new(
        fixture.path().join("missing-xray"),
        fixture.path().join("xray.json"),
    );
    let mut state = InnerState::with_paths(
        AppConfig::default(),
        config_path,
        engine,
        fixture.path().into(),
    );
    DesktopSessions::default().install(&mut state, proxy_os::TunnelDnsBackend::Auto);
    let peer = proxy_ipc::PeerIdentity {
        uid_or_sid: "12345".into(),
        is_console_user: true,
        is_admin: false,
        session_id: None,
    };
    let handle = proxy_service::actor::spawn(state).await;

    let response = handle
        .call(
            IpcCommand::Connect {
                mode: Some(ConnectionMode::Proxy),
                allow_relay_fallback: None,
                preferred_binding_id: None,
            },
            peer,
        )
        .await;

    assert!(
        matches!(&response[..], [IpcResponse::Error { kind: IpcErrorKind::Unsupported, error, .. }] if error.code == "linux.proxy_session_unavailable")
    );
    assert!(!handle.status().engine.running);
    handle.shutdown().await;
}

#[tokio::test]
#[ignore = "requires root, a dconf test user, and the fracture socket group"]
async fn actor_rolls_back_linux_proxy_on_disconnect_and_desktop_loss() {
    use proxy_core::{AppConfig, ConnectionMode};
    use proxy_service::runtime::desktop::DesktopSessions;
    use proxy_service::runtime::engine::XrayEngine;
    use proxy_service::state::InnerState;

    assert_eq!(unsafe { libc::geteuid() }, 0);
    let user = std::env::var("FRACTURE_TEST_DESKTOP_USER").expect("set test user");
    let uid = user_id(&user).await;
    let fixture = tempfile::tempdir().unwrap();
    let session_dir = prepare_worker_dir(fixture.path(), uid).await;
    let inbound = support::reserve_inbound().await;
    let port = inbound.local_addr().unwrap().port();
    let xray = fixture.path().join("isolated-xray");
    std::fs::write(&xray, include_str!("../support/fixtures/mock-xray.sh")).unwrap();
    std::fs::set_permissions(&xray, std::fs::Permissions::from_mode(0o755)).unwrap();
    let xray_config = fixture.path().join("xray.json");
    std::fs::write(&xray_config, "{}").unwrap();
    let config = AppConfig {
        local_port: port,
        xray_config_path: Some(xray_config.to_string_lossy().into_owned()),
        ..Default::default()
    };
    let mut state = InnerState::with_paths(
        config,
        fixture.path().join("config.toml"),
        XrayEngine::new(xray, xray_config),
        fixture.path().join("actor-state"),
    );
    state.set_egress_gate(std::sync::Arc::new(support::PassingEgress));
    let registry = DesktopSessions::default();
    registry.install(&mut state, proxy_os::TunnelDnsBackend::Auto);
    let handle = proxy_service::actor::spawn(state).await;
    let endpoint = fixture.path().join("ipc.sock");
    let listener = PlatformListener::bind(&endpoint).await.unwrap();
    let server_handle = handle.clone();
    let server = tokio::spawn(async move { registry.serve(&listener, server_handle).await });
    let mut worker = start_worker(&user, &endpoint, &session_dir);
    let peer = proxy_ipc::PeerIdentity {
        uid_or_sid: uid.to_string(),
        is_console_user: true,
        is_admin: false,
        session_id: None,
    };
    let connect = IpcCommand::Connect {
        mode: Some(ConnectionMode::Proxy),
        allow_relay_fallback: None,
        preferred_binding_id: None,
    };

    let first = timeout(BUDGET, async {
        loop {
            let response = handle.call(connect.clone(), peer.clone()).await;
            if !matches!(&response[..], [IpcResponse::Error { error, .. }] if error.code == "linux.proxy_session_unavailable") {
                break response;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.unwrap();
    assert_eq!(first, vec![IpcResponse::Ok], "{first:?}");
    assert_eq!(read_mode(&user, &session_dir).await, "'manual'");
    assert!(handle.status().engine.listening);

    let disconnected = handle.call(IpcCommand::Disconnect, peer.clone()).await;

    assert_eq!(disconnected, vec![IpcResponse::Ok]);
    assert_eq!(read_mode(&user, &session_dir).await, "'auto'");
    assert!(!handle.status().engine.running);
    assert_eq!(handle.call(connect, peer).await, vec![IpcResponse::Ok]);
    let pid = std::fs::read_to_string(session_dir.join("state/worker.pid")).unwrap();
    assert!(pid.trim().parse::<u32>().unwrap() > 1);

    let signalled = Command::new("kill")
        .arg("-TERM")
        .arg(pid.trim())
        .status()
        .await
        .unwrap();
    let worker_exit = timeout(BUDGET, worker.wait()).await.unwrap().unwrap();
    timeout(BUDGET, async {
        while handle.status().engine.running || handle.status().proxy.enabled {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    assert!(signalled.success());
    assert!(worker_exit.success());
    assert_eq!(read_mode(&user, &session_dir).await, "'auto'");
    assert_eq!(
        handle.status().service.last_error.as_deref(),
        Some("The desktop proxy session closed")
    );
    drop(inbound);
    handle.shutdown().await;
    server.abort();
}
