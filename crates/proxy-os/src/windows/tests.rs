use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use crate::error::OsProxyError;
use crate::model::adapter::{
    plan_offline_user_proxy_cleanup, OfflineProxyCleanupPlan, SavedSnapshotState,
    SystemProxyAdapter,
};
use crate::model::snapshot::{
    ProxyEndpointSnapshot, ProxySnapshot, WinHttpSnapshot, WinInetSnapshot,
};
use crate::TEST_PORT;

use super::command::CommandRunner;
use super::inet::wininet::{self, WinInetStore};
use super::WindowsProxyAdapter;

struct MockWinInetStore {
    state: Mutex<WinInetSnapshot>,
    calls: Mutex<Vec<String>>,
}

impl MockWinInetStore {
    fn with_state(initial: WinInetSnapshot) -> Self {
        Self {
            state: Mutex::new(initial),
            calls: Mutex::new(Vec::new()),
        }
    }

    fn disabled() -> Self {
        Self::with_state(WinInetSnapshot {
            proxy_enable: 0,
            proxy_server: String::new(),
            proxy_override: String::new(),
            applied_endpoint: None,
            pending_endpoint: None,
        })
    }
}

impl WinInetStore for MockWinInetStore {
    fn read(&self) -> Result<WinInetSnapshot, OsProxyError> {
        Ok(self.state.lock().unwrap().clone())
    }

    fn enable(&self, host: &str, port: u16, bypass: &[String]) -> Result<(), OsProxyError> {
        self.calls.lock().unwrap().push("enable".into());
        let mut state = self.state.lock().unwrap();
        state.proxy_enable = 1;
        state.proxy_server = format!("{host}:{port}");
        state.proxy_override = wininet::format_bypass(bypass);
        Ok(())
    }

    fn restore(&self, snapshot: &WinInetSnapshot) -> Result<(), OsProxyError> {
        self.calls.lock().unwrap().push("restore".into());
        let mut state = self.state.lock().unwrap();
        state.proxy_enable = snapshot.proxy_enable;
        state.proxy_server = snapshot.proxy_server.clone();
        state.proxy_override = snapshot.proxy_override.clone();
        Ok(())
    }

    fn disable(&self) -> Result<(), OsProxyError> {
        self.calls.lock().unwrap().push("disable".into());
        self.state.lock().unwrap().proxy_enable = 0;
        Ok(())
    }
}

type EnableHook =
    Box<dyn Fn(&MockWinInetStore, &str, u16, &[String]) -> Result<(), OsProxyError> + Send + Sync>;
type RestoreHook =
    Box<dyn Fn(&MockWinInetStore, &WinInetSnapshot) -> Result<(), OsProxyError> + Send + Sync>;

struct HookedWinInetStore {
    inner: Arc<MockWinInetStore>,
    on_enable: EnableHook,
    on_restore: RestoreHook,
}

fn delegate_restore(
    inner: &MockWinInetStore,
    snapshot: &WinInetSnapshot,
) -> Result<(), OsProxyError> {
    inner.restore(snapshot)
}

fn deny_restore(msg: &'static str) -> RestoreHook {
    Box::new(move |inner, _snapshot| {
        inner.calls.lock().unwrap().push("restore_err".into());
        Err(OsProxyError::RestoreFailed(msg.into()))
    })
}

impl WinInetStore for HookedWinInetStore {
    fn read(&self) -> Result<WinInetSnapshot, OsProxyError> {
        self.inner.read()
    }

    fn enable(&self, host: &str, port: u16, bypass: &[String]) -> Result<(), OsProxyError> {
        (self.on_enable)(&self.inner, host, port, bypass)
    }

    fn restore(&self, snapshot: &WinInetSnapshot) -> Result<(), OsProxyError> {
        (self.on_restore)(&self.inner, snapshot)
    }

    fn disable(&self) -> Result<(), OsProxyError> {
        self.inner.disable()
    }
}

fn partial_proxy_server_write(
    inner: &MockWinInetStore,
    host: &str,
    port: u16,
    _bypass: &[String],
) -> Result<(), OsProxyError> {
    let mut state = inner.state.lock().unwrap();
    state.proxy_server = format!("{host}:{port}");
    Err(OsProxyError::OperationFailed(
        "simulated ProxyOverride failure after ProxyServer write".into(),
    ))
}

fn partial_proxy_override_write(
    inner: &MockWinInetStore,
    host: &str,
    port: u16,
    _bypass: &[String],
) -> Result<(), OsProxyError> {
    let mut state = inner.state.lock().unwrap();
    state.proxy_server = format!("{host}:{port}");
    state.proxy_enable = 1;
    Err(OsProxyError::OperationFailed(
        "simulated ProxyOverride failure after ProxyEnable write".into(),
    ))
}

fn read_snapshot_file(path: &std::path::Path) -> ProxySnapshot {
    let raw = std::fs::read_to_string(path).expect("snapshot file must exist on disk");
    serde_json::from_str(&raw).expect("snapshot json must parse")
}

fn corporate_baseline() -> WinInetSnapshot {
    WinInetSnapshot {
        proxy_enable: 1,
        proxy_server: "10.0.0.2:8080".into(),
        proxy_override: "<local>;corp.internal".into(),
        applied_endpoint: None,
        pending_endpoint: None,
    }
}

fn legacy_snapshot_json(baseline: &WinInetSnapshot) -> String {
    serde_json::json!({
        "http": { "enabled": true, "host": "10.0.0.2", "port": 8080 },
        "https": { "enabled": true, "host": "10.0.0.2", "port": 8080 },
        "socks": { "enabled": true, "host": "10.0.0.2", "port": 8080 },
        "bypass": ["<local>", "corp.internal"],
        "wininet": {
            "proxy_enable": baseline.proxy_enable,
            "proxy_server": baseline.proxy_server,
            "proxy_override": baseline.proxy_override
        }
    })
    .to_string()
}

struct MockRunner {
    calls: Mutex<Vec<(String, Vec<String>)>>,
    responses: Mutex<VecDeque<Result<String, OsProxyError>>>,
}

impl MockRunner {
    fn new(responses: Vec<Result<String, OsProxyError>>) -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
            responses: Mutex::new(responses.into()),
        }
    }

    fn calls(&self) -> Vec<(String, Vec<String>)> {
        self.calls.lock().unwrap().clone()
    }
}

impl CommandRunner for MockRunner {
    fn run(&self, program: &str, args: &[&str]) -> Result<String, OsProxyError> {
        self.calls.lock().unwrap().push((
            program.to_string(),
            args.iter().map(|arg| (*arg).to_string()).collect(),
        ));
        self.responses
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Ok(String::new()))
    }
}

fn user_adapter(path: Option<PathBuf>, store: Arc<dyn WinInetStore>) -> WindowsProxyAdapter {
    WindowsProxyAdapter::with_deps(
        vec![],
        true,
        false,
        path,
        store,
        Arc::new(MockRunner::new(vec![])),
    )
}

fn offline_plan_for(adapter: &WindowsProxyAdapter) -> OfflineProxyCleanupPlan {
    let state = adapter.saved_snapshot_state().expect("snapshot state");
    let report = adapter.status().expect("live status");
    plan_offline_user_proxy_cleanup(
        report.user_proxy.as_ref().expect("user proxy"),
        &state,
        "127.0.0.1",
        TEST_PORT,
    )
}

#[test]
fn disable_restores_saved_snapshot_instead_of_blind_reset() {
    let wininet = Arc::new(MockWinInetStore::disabled());
    let runner = Arc::new(MockRunner::new(vec![Ok(String::new())]));
    let adapter = WindowsProxyAdapter::with_deps(vec![], true, true, None, wininet.clone(), runner);

    let original = WinInetSnapshot {
        proxy_enable: 1,
        proxy_server: "10.0.0.2:8080".into(),
        proxy_override: "<local>".into(),
        applied_endpoint: None,
        pending_endpoint: None,
    };
    *adapter.saved_snapshot.lock().unwrap() = SavedSnapshotState::Loaded(Box::new(ProxySnapshot {
        http: ProxyEndpointSnapshot::disabled(),
        https: ProxyEndpointSnapshot::disabled(),
        socks: ProxyEndpointSnapshot::disabled(),
        bypass: Vec::new(),
        managed_services: None,
        wininet: Some(original.clone()),
        winhttp: Some(WinHttpSnapshot {
            proxy: Some("10.0.0.2:8080".into()),
            bypass: "<local>".into(),
        }),
    }));

    adapter.disable().unwrap();

    assert_eq!(wininet.read().unwrap(), original);
    assert_eq!(
        wininet.calls.lock().unwrap().clone(),
        vec!["restore".to_string()]
    );
}

#[test]
fn service_adapter_does_not_touch_wininet_hkcu() {
    let wininet = Arc::new(MockWinInetStore::disabled());
    let runner = Arc::new(MockRunner::new(vec![]));
    let adapter =
        WindowsProxyAdapter::with_deps(vec![], false, false, None, wininet.clone(), runner);

    adapter.enable("127.0.0.1", TEST_PORT, &[]).unwrap();

    assert!(wininet.calls.lock().unwrap().is_empty());
}

#[test]
fn disable_owned_leaves_user_proxy_untouched() {
    let wininet = Arc::new(MockWinInetStore::disabled());
    wininet.enable("10.0.0.2", 8080, &[]).unwrap();
    wininet.calls.lock().unwrap().clear();
    let adapter = user_adapter(None, wininet.clone());

    adapter.disable_owned("127.0.0.1", TEST_PORT).unwrap();
    let calls_on_foreign = wininet.calls.lock().unwrap().clone();

    wininet.enable("127.0.0.1", TEST_PORT, &[]).unwrap();
    wininet.calls.lock().unwrap().clear();
    adapter.disable_owned("127.0.0.1", TEST_PORT).unwrap();
    let calls_on_owned = wininet.calls.lock().unwrap().clone();

    assert!(calls_on_foreign.is_empty());
    assert_eq!(calls_on_owned, vec!["disable".to_string()]);
}

#[test]
fn clear_loopback_orphan_returns_false_when_proxy_is_disabled() {
    let wininet = Arc::new(MockWinInetStore::disabled());
    let adapter = user_adapter(None, wininet.clone());

    let cleared = adapter
        .clear_loopback_orphan("127.0.0.1", TEST_PORT)
        .unwrap();

    assert!(!cleared);
    assert!(wininet.calls.lock().unwrap().is_empty());
}

#[test]
fn clear_loopback_orphan_disables_owned_wininet_layer() {
    let wininet = Arc::new(MockWinInetStore::disabled());
    wininet.enable("127.0.0.1", TEST_PORT, &[]).unwrap();
    wininet.calls.lock().unwrap().clear();
    let adapter = user_adapter(None, wininet.clone());

    let cleared = adapter
        .clear_loopback_orphan("127.0.0.1", TEST_PORT)
        .unwrap();

    assert!(cleared);
    assert_eq!(
        wininet.calls.lock().unwrap().clone(),
        vec!["disable".to_string()]
    );
}

#[test]
fn clear_loopback_orphan_resets_russian_locale_owned_winhttp_proxy() {
    let wininet = Arc::new(MockWinInetStore::disabled());
    let ru_show = format!(
        "Текущие параметры прокси-сервера WinHTTP:\n\n    Прокси-сервер(ы) :  127.0.0.1:{TEST_PORT}\n    Список обхода    :  <local>\n"
    );
    let runner = Arc::new(MockRunner::new(vec![Ok(ru_show), Ok(String::new())]));
    let adapter =
        WindowsProxyAdapter::with_deps(vec![], false, true, None, wininet, runner.clone());

    let cleared = adapter
        .clear_loopback_orphan("127.0.0.1", TEST_PORT)
        .unwrap();

    assert!(cleared);
    assert_eq!(
        runner.calls(),
        vec![
            (
                "netsh".to_string(),
                vec!["winhttp".into(), "show".into(), "proxy".into()]
            ),
            (
                "netsh".to_string(),
                vec!["winhttp".into(), "reset".into(), "proxy".into()]
            ),
        ]
    );
}

#[test]
fn clear_loopback_orphan_leaves_russian_locale_foreign_winhttp_proxy_untouched() {
    let wininet = Arc::new(MockWinInetStore::disabled());
    let ru_foreign = "Текущие параметры прокси-сервера WinHTTP:\n\n    Прокси-сервер(ы) :  10.0.0.5:8080\n    Список обхода    :  <local>\n".to_string();
    let runner = Arc::new(MockRunner::new(vec![Ok(ru_foreign)]));
    let adapter =
        WindowsProxyAdapter::with_deps(vec![], false, true, None, wininet, runner.clone());

    let cleared = adapter
        .clear_loopback_orphan("127.0.0.1", TEST_PORT)
        .unwrap();

    assert!(!cleared);
    assert_eq!(
        runner.calls(),
        vec![(
            "netsh".to_string(),
            vec!["winhttp".into(), "show".into(), "proxy".into()]
        )]
    );
}

#[test]
fn failed_enable_compensates_partial_write_and_restores_pre_attempt_state() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("proxy-snapshot.json");
    let original = corporate_baseline();
    let store = Arc::new(MockWinInetStore::with_state(original.clone()));
    let adapter = user_adapter(
        Some(path.clone()),
        Arc::new(HookedWinInetStore {
            inner: store.clone(),
            on_enable: Box::new(partial_proxy_override_write),
            on_restore: Box::new(delegate_restore),
        }),
    );

    let err = adapter
        .enable("127.0.0.1", TEST_PORT, &["<local>".into()])
        .expect_err("partial write must fail");
    let live_after = store.read().expect("read live after compensation");
    let calls = store.calls.lock().unwrap().clone();
    let file_exists = path.exists();
    let reloaded_state = user_adapter(Some(path), store)
        .saved_snapshot_state()
        .expect("reloaded state");

    assert!(err.to_string().contains("ProxyOverride"));
    assert_eq!(live_after, original);
    assert_eq!(calls, vec!["restore".to_string()]);
    assert!(!file_exists);
    assert!(matches!(reloaded_state, SavedSnapshotState::Absent));
}

#[test]
fn failed_enable_when_rollback_fails_retains_baseline_and_surfaces_both_errors() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("proxy-snapshot.json");
    let original = corporate_baseline();
    let store = Arc::new(MockWinInetStore::with_state(original.clone()));
    let adapter = user_adapter(
        Some(path.clone()),
        Arc::new(HookedWinInetStore {
            inner: store.clone(),
            on_enable: Box::new(partial_proxy_override_write),
            on_restore: deny_restore("simulated registry restore denied"),
        }),
    );

    let err = adapter
        .enable("127.0.0.1", TEST_PORT, &["<local>".into()])
        .expect_err("partial write + failed rollback must fail");
    let retained = read_snapshot_file(&path)
        .wininet
        .expect("retained wininet baseline");

    let reloaded = user_adapter(Some(path.clone()), store.clone());
    let plan = offline_plan_for(&reloaded);
    let snapshot = reloaded
        .saved_snapshot()
        .expect("saved snapshot")
        .expect("baseline present");
    reloaded
        .restore_and_forget(&snapshot)
        .expect("offline recovery must restore original baseline");
    let restored = store.read().expect("read restored state");
    let file_exists_after = path.exists();

    let message = err.to_string();
    assert!(message.contains("ProxyOverride"), "message={message}");
    assert!(
        message.contains("simulated registry restore denied"),
        "message={message}"
    );
    assert_eq!(retained.proxy_server, original.proxy_server);
    assert_eq!(
        retained.pending_endpoint.as_ref().and_then(|ep| ep.port),
        Some(TEST_PORT)
    );
    assert_eq!(plan, OfflineProxyCleanupPlan::RestoreSnapshot);
    assert_eq!(restored, original);
    assert!(!file_exists_after);
}

#[test]
fn legacy_snapshot_port_change_crash_before_write_preserves_default_ownership() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("proxy-snapshot.json");
    let original = corporate_baseline();
    std::fs::write(&path, legacy_snapshot_json(&original)).expect("write legacy snapshot");
    let store = Arc::new(MockWinInetStore::with_state(WinInetSnapshot {
        proxy_enable: 1,
        proxy_server: format!("127.0.0.1:{TEST_PORT}"),
        proxy_override: "<local>".into(),
        applied_endpoint: None,
        pending_endpoint: None,
    }));
    let crashed_on_disk: Arc<Mutex<Option<ProxySnapshot>>> = Arc::new(Mutex::new(None));
    let staged_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let capture_path = path.clone();
    let capture_slot = Arc::clone(&crashed_on_disk);
    let capture_calls = Arc::clone(&staged_calls);
    let failing = user_adapter(
        Some(path.clone()),
        Arc::new(HookedWinInetStore {
            inner: store.clone(),
            on_enable: Box::new(move |_inner, _host, _port, _bypass| {
                capture_calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                *capture_slot.lock().unwrap() = Some(read_snapshot_file(&capture_path));
                Err(OsProxyError::OperationFailed(
                    "simulated failure before registry write".into(),
                ))
            }),
            on_restore: Box::new(delegate_restore),
        }),
    );

    let err = failing
        .enable("127.0.0.1", 18081, &["<local>".into()])
        .expect_err("fail before write must surface error");
    let crashed_snapshot = crashed_on_disk
        .lock()
        .unwrap()
        .take()
        .expect("snapshot must be durably staged before enable");
    let crashed_wininet = crashed_snapshot.wininet.clone().expect("wininet");
    let live_report = failing.status().expect("live status");
    let crashed_plan = plan_offline_user_proxy_cleanup(
        live_report.user_proxy.as_ref().expect("user proxy"),
        &SavedSnapshotState::Loaded(Box::new(crashed_snapshot)),
        "127.0.0.1",
        TEST_PORT,
    );

    let reloaded = user_adapter(Some(path.clone()), store.clone());
    let reloaded_plan = offline_plan_for(&reloaded);
    let saved = reloaded
        .saved_snapshot()
        .expect("saved snapshot")
        .expect("baseline present");
    reloaded
        .restore_and_forget(&saved)
        .expect("restore original baseline");
    let restored = store.read().expect("read restored");
    let file_exists_after = path.exists();

    assert!(err.to_string().contains("before registry write"));
    assert_eq!(staged_calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(
        crashed_wininet
            .applied_endpoint
            .as_ref()
            .and_then(|ep| ep.port),
        Some(TEST_PORT)
    );
    assert_eq!(
        crashed_wininet
            .pending_endpoint
            .as_ref()
            .and_then(|ep| ep.port),
        Some(18081)
    );
    assert_eq!(crashed_plan, OfflineProxyCleanupPlan::RestoreSnapshot);
    assert_eq!(reloaded_plan, OfflineProxyCleanupPlan::RestoreSnapshot);
    assert_eq!(restored, original);
    assert!(!file_exists_after);
}

#[test]
fn legacy_snapshot_stage_for_foreign_live_endpoint_stays_untouched() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("proxy-snapshot.json");
    let original = corporate_baseline();
    std::fs::write(&path, legacy_snapshot_json(&original)).expect("write legacy snapshot");
    let foreign_live = WinInetSnapshot {
        proxy_enable: 1,
        proxy_server: "10.0.0.5:8080".into(),
        proxy_override: "<local>".into(),
        applied_endpoint: None,
        pending_endpoint: None,
    };
    let store = Arc::new(MockWinInetStore::with_state(foreign_live));
    let adapter = user_adapter(Some(path.clone()), store.clone());

    adapter
        .stage_pending_endpoint("127.0.0.1", 18081)
        .expect("stage pending on legacy snapshot");
    let reloaded = user_adapter(Some(path.clone()), store);
    let plan = offline_plan_for(&reloaded);
    let disk_wininet = read_snapshot_file(&path).wininet.expect("wininet");

    assert_eq!(disk_wininet.applied_endpoint, None);
    assert_eq!(
        disk_wininet
            .pending_endpoint
            .as_ref()
            .and_then(|ep| ep.port),
        Some(18081)
    );
    assert_eq!(plan, OfflineProxyCleanupPlan::LeaveUntouched);
}

#[test]
fn retry_after_partial_reenable_still_restores_exact_original_baseline() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("proxy-snapshot.json");
    let original = corporate_baseline();
    let store = Arc::new(MockWinInetStore::with_state(original.clone()));
    user_adapter(Some(path.clone()), store.clone())
        .enable("127.0.0.1", TEST_PORT, &["<local>".into()])
        .expect("enable A");

    // Simulate a crash mid-B: pending B is staged and only ProxyServer is written (no rollback).
    let crashing_b = user_adapter(Some(path.clone()), store.clone());
    crashing_b
        .stage_pending_endpoint("127.0.0.1", 18080)
        .expect("stage pending B");
    let b_result = partial_proxy_server_write(&store, "127.0.0.1", 18080, &["<local>;b".into()]);
    let after_partial_b = store.read().expect("read live after partial B");

    let c_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let staged_c_disk: Arc<Mutex<Option<ProxySnapshot>>> = Arc::new(Mutex::new(None));
    let c_calls_ref = Arc::clone(&c_calls);
    let c_disk_ref = Arc::clone(&staged_c_disk);
    let c_path = path.clone();
    let failed_c = user_adapter(
        Some(path.clone()),
        Arc::new(HookedWinInetStore {
            inner: store.clone(),
            on_enable: Box::new(move |_inner, _host, _port, _bypass| {
                c_calls_ref.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                *c_disk_ref.lock().unwrap() = Some(read_snapshot_file(&c_path));
                Err(OsProxyError::OperationFailed(
                    "simulated registry failure before write".into(),
                ))
            }),
            on_restore: Box::new(delegate_restore),
        }),
    );
    let c_result = failed_c.enable("127.0.0.1", 18081, &["<local>;c.example".into()]);
    let staged_c_wininet = staged_c_disk
        .lock()
        .unwrap()
        .take()
        .expect("C must observe durably staged snapshot")
        .wininet
        .expect("wininet");

    let reloaded = user_adapter(Some(path.clone()), store.clone());
    let plan = offline_plan_for(&reloaded);
    let snapshot = reloaded
        .saved_snapshot()
        .expect("saved snapshot")
        .expect("baseline present");
    reloaded
        .restore_and_forget(&snapshot)
        .expect("restore original baseline");
    let restored = store.read().expect("read restored wininet");
    let file_exists_after = path.exists();

    assert!(b_result.is_err());
    assert_eq!(after_partial_b.proxy_enable, 1);
    assert_eq!(after_partial_b.proxy_server, "127.0.0.1:18080");
    assert_eq!(after_partial_b.proxy_override, "<local>");
    assert_eq!(c_calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(c_result.is_err());
    assert_eq!(
        staged_c_wininet
            .applied_endpoint
            .as_ref()
            .and_then(|ep| ep.port),
        Some(18080)
    );
    assert_eq!(
        staged_c_wininet
            .pending_endpoint
            .as_ref()
            .and_then(|ep| ep.port),
        Some(18081)
    );
    assert_eq!(plan, OfflineProxyCleanupPlan::RestoreSnapshot);
    assert_eq!(restored, original);
    assert!(!file_exists_after);
}

#[test]
fn commit_disk_failure_via_enable_rolls_back_registry_and_retains_baseline() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("proxy-snapshot.json");
    let original = corporate_baseline();
    let store = Arc::new(MockWinInetStore::with_state(original.clone()));
    user_adapter(Some(path.clone()), store.clone())
        .enable("127.0.0.1", TEST_PORT, &["<local>".into()])
        .expect("enable A");

    let tmp_blocker = path.with_extension("json.tmp");
    let adapter = user_adapter(
        Some(path.clone()),
        Arc::new(HookedWinInetStore {
            inner: store.clone(),
            on_enable: Box::new(move |inner, host, port, bypass| {
                inner.enable(host, port, bypass)?;
                std::fs::create_dir_all(&tmp_blocker).expect("block commit temp file");
                Ok(())
            }),
            on_restore: Box::new(delegate_restore),
        }),
    );

    let err = adapter
        .enable("127.0.0.1", 18080, &["<local>".into()])
        .expect_err("commit disk failure inside enable must surface");
    let live_after_rollback = store.read().expect("live after rollback");
    let retained = read_snapshot_file(&path).wininet.expect("retained wininet");

    let reloaded = user_adapter(Some(path.clone()), store.clone());
    let plan = offline_plan_for(&reloaded);
    let saved = reloaded
        .saved_snapshot()
        .expect("saved snapshot")
        .expect("baseline present");
    reloaded
        .restore_and_forget(&saved)
        .expect("restore original baseline");
    let restored = store.read().expect("restored baseline");

    let message = err.to_string();
    assert!(message.contains("temp snapshot"), "message={message}");
    assert!(
        message.contains("snapshot rollback failed"),
        "message={message}"
    );
    assert_eq!(
        live_after_rollback.proxy_server,
        format!("127.0.0.1:{TEST_PORT}")
    );
    assert_eq!(retained.proxy_server, original.proxy_server);
    assert_eq!(
        retained.applied_endpoint.as_ref().and_then(|ep| ep.port),
        Some(TEST_PORT)
    );
    assert_eq!(
        retained.pending_endpoint.as_ref().and_then(|ep| ep.port),
        Some(18080)
    );
    assert_eq!(plan, OfflineProxyCleanupPlan::RestoreSnapshot);
    assert_eq!(restored, original);
}

#[test]
fn commit_disk_failure_with_failed_rollback_retains_pending_for_reload_recovery() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("proxy-snapshot.json");
    let original = corporate_baseline();
    let store = Arc::new(MockWinInetStore::with_state(original.clone()));
    user_adapter(Some(path.clone()), store.clone())
        .enable("127.0.0.1", TEST_PORT, &["<local>".into()])
        .expect("enable A");

    let tmp_blocker = path.with_extension("json.tmp");
    let adapter = user_adapter(
        Some(path.clone()),
        Arc::new(HookedWinInetStore {
            inner: store.clone(),
            on_enable: Box::new(move |inner, host, port, bypass| {
                inner.enable(host, port, bypass)?;
                std::fs::create_dir_all(&tmp_blocker).expect("block commit temp file");
                Ok(())
            }),
            on_restore: deny_restore("simulated rollback denied"),
        }),
    );

    let err = adapter
        .enable("127.0.0.1", 18080, &["<local>".into()])
        .expect_err("commit + rollback failure must surface");
    let live_stuck = store.read().expect("live stuck at B");

    let reloaded = user_adapter(Some(path.clone()), store.clone());
    let plan = offline_plan_for(&reloaded);
    let saved = reloaded
        .saved_snapshot()
        .expect("saved snapshot")
        .expect("baseline present");
    reloaded
        .restore_and_forget(&saved)
        .expect("reload recovery restores original baseline");
    let restored = store.read().expect("restored baseline");
    let file_exists_after = path.exists();

    let message = err.to_string();
    assert!(message.contains("temp snapshot"), "message={message}");
    assert!(
        message.contains("simulated rollback denied"),
        "message={message}"
    );
    assert_eq!(live_stuck.proxy_server, "127.0.0.1:18080");
    assert_eq!(plan, OfflineProxyCleanupPlan::RestoreSnapshot);
    assert_eq!(restored, original);
    assert!(!file_exists_after);
}

#[test]
fn corrupt_snapshot_file_loads_as_unreadable_not_absent() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("proxy-snapshot.json");
    std::fs::write(&path, "{corrupt json").expect("write corrupt snapshot");
    let adapter = user_adapter(Some(path), Arc::new(MockWinInetStore::disabled()));

    let state = adapter.saved_snapshot_state().expect("snapshot state");

    assert!(matches!(state, SavedSnapshotState::Unreadable(_)));
}

#[test]
fn reloaded_adapter_preserves_applied_endpoint_and_original_baseline() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("proxy-snapshot.json");
    let store = Arc::new(MockWinInetStore::disabled());
    user_adapter(Some(path.clone()), store.clone())
        .enable("127.0.0.1", 18080, &["<local>".into()])
        .expect("enable");

    let reloaded = user_adapter(Some(path), store);
    let saved = reloaded
        .saved_snapshot()
        .expect("saved snapshot")
        .expect("reloaded from disk");
    let wininet = saved.wininet.expect("wininet baseline");

    assert_eq!(wininet.proxy_enable, 0);
    assert_eq!(
        wininet.applied_endpoint,
        Some(ProxyEndpointSnapshot {
            enabled: true,
            host: Some("127.0.0.1".into()),
            port: Some(18080),
        })
    );
    assert_eq!(wininet.pending_endpoint, None);
}
