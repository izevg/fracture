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
        *self.state.lock().unwrap() = snapshot.clone();
        Ok(())
    }

    fn disable(&self) -> Result<(), OsProxyError> {
        self.calls.lock().unwrap().push("disable".into());
        self.state.lock().unwrap().proxy_enable = 0;
        Ok(())
    }
}

struct ScriptedEnableFailureStore {
    inner: Arc<MockWinInetStore>,
    on_enable: fn(&MockWinInetStore, &str, u16) -> Result<(), OsProxyError>,
}

fn partial_proxy_server_write(
    inner: &MockWinInetStore,
    host: &str,
    port: u16,
) -> Result<(), OsProxyError> {
    let mut state = inner.state.lock().unwrap();
    state.proxy_enable = 1;
    state.proxy_server = format!("{host}:{port}");
    Err(OsProxyError::OperationFailed(
        "simulated ProxyOverride failure after ProxyServer write".into(),
    ))
}

fn fail_before_write(
    _inner: &MockWinInetStore,
    _host: &str,
    _port: u16,
) -> Result<(), OsProxyError> {
    Err(OsProxyError::OperationFailed(
        "simulated registry failure before write".into(),
    ))
}

impl WinInetStore for ScriptedEnableFailureStore {
    fn read(&self) -> Result<WinInetSnapshot, OsProxyError> {
        self.inner.read()
    }

    fn enable(&self, host: &str, port: u16, _bypass: &[String]) -> Result<(), OsProxyError> {
        (self.on_enable)(&self.inner, host, port)
    }

    fn restore(&self, snapshot: &WinInetSnapshot) -> Result<(), OsProxyError> {
        self.inner.restore(snapshot)
    }

    fn disable(&self) -> Result<(), OsProxyError> {
        self.inner.disable()
    }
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
fn retry_after_partial_reenable_still_restores_exact_original_baseline() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("proxy-snapshot.json");
    let original = WinInetSnapshot {
        proxy_enable: 1,
        proxy_server: "10.0.0.2:8080".into(),
        proxy_override: "<local>;corp.internal".into(),
        applied_endpoint: None,
        pending_endpoint: None,
    };
    let store = Arc::new(MockWinInetStore::with_state(original.clone()));
    user_adapter(Some(path.clone()), store.clone())
        .enable("127.0.0.1", TEST_PORT, &["<local>".into()])
        .expect("enable A");

    let partial_b = user_adapter(
        Some(path.clone()),
        Arc::new(ScriptedEnableFailureStore {
            inner: store.clone(),
            on_enable: partial_proxy_server_write,
        }),
    );
    let b_result = partial_b.enable("127.0.0.1", 18080, &["<local>;b.example".into()]);
    let after_partial_b = store.read().expect("read live after partial B");

    let failed_c = user_adapter(
        Some(path.clone()),
        Arc::new(ScriptedEnableFailureStore {
            inner: store.clone(),
            on_enable: fail_before_write,
        }),
    );
    let c_result = failed_c.enable("127.0.0.1", 18081, &["<local>;c.example".into()]);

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
    assert_eq!(after_partial_b.proxy_server, "127.0.0.1:18080");
    assert_eq!(after_partial_b.proxy_override, "<local>");
    assert!(c_result.is_err());
    assert_eq!(plan, OfflineProxyCleanupPlan::RestoreSnapshot);
    assert_eq!(restored.proxy_enable, original.proxy_enable);
    assert_eq!(restored.proxy_server, original.proxy_server);
    assert_eq!(restored.proxy_override, original.proxy_override);
    assert!(!file_exists_after);
}

#[test]
fn commit_disk_failure_after_apply_retains_pending_endpoint_for_reload_recovery() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("proxy-snapshot.json");
    let store = Arc::new(MockWinInetStore::disabled());
    let adapter = user_adapter(Some(path.clone()), store.clone());
    adapter
        .enable("127.0.0.1", TEST_PORT, &["<local>".into()])
        .expect("enable A");
    adapter
        .stage_pending_endpoint("127.0.0.1", 18080)
        .expect("stage pending B");
    store
        .enable("127.0.0.1", 18080, &["<local>".into()])
        .expect("apply B to registry");

    std::fs::create_dir_all(path.with_extension("json.tmp")).expect("block temp file");
    let commit_err = adapter.commit_applied_endpoint("127.0.0.1", 18080);

    let reloaded = user_adapter(Some(path), store);
    let plan = offline_plan_for(&reloaded);

    assert!(commit_err.is_err());
    assert_eq!(plan, OfflineProxyCleanupPlan::RestoreSnapshot);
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
