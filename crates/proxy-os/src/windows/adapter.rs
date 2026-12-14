use crate::error::OsProxyError;
use crate::model::adapter::{
    layer_is_owned, ProxyEndpointStatus, ProxyStatusReport, SystemProxyAdapter,
};
use crate::model::snapshot::ProxySnapshot;

use super::inet::winhttp;
use super::inet::wininet;
use super::WindowsProxyAdapter;

impl SystemProxyAdapter for WindowsProxyAdapter {
    fn enable(&self, host: &str, port: u16, bypass: &[String]) -> Result<(), OsProxyError> {
        self.ensure_baseline_snapshot_saved()?;
        if self.manage_user_proxy {
            self.wininet.enable(host, port, bypass)?;
            self.commit_applied_endpoint(host, port)?;
        }

        if self.manage_winhttp {
            winhttp::set_proxy(self.runner.as_ref(), host, port, bypass)?;
        }

        Ok(())
    }

    fn disable(&self) -> Result<(), OsProxyError> {
        if let Some(snapshot) = self.saved_snapshot()? {
            self.restore_layers(&snapshot)?;
            self.clear_saved_snapshot()
        } else {
            self.reset_layers_best_effort()
        }
    }

    fn status(&self) -> Result<ProxyStatusReport, OsProxyError> {
        let user_proxy = if self.manage_user_proxy {
            Some(wininet::layer_status_from_snapshot(&self.wininet.read()?))
        } else {
            None
        };
        let winhttp_proxy = if self.manage_winhttp {
            let snapshot = winhttp::show_proxy(self.runner.as_ref())?;
            Some(winhttp::layer_status_from_snapshot(&snapshot))
        } else {
            None
        };

        let user_enabled = user_proxy.as_ref().is_some_and(|layer| layer.enabled);
        let winhttp_enabled = winhttp_proxy.as_ref().is_some_and(|layer| layer.enabled);
        let enabled = user_enabled || (self.manage_winhttp && winhttp_enabled);

        let (http, https, socks) =
            if let Some(layer) = user_proxy.as_ref().filter(|layer| layer.enabled) {
                (layer.http.clone(), layer.https.clone(), layer.socks.clone())
            } else if let Some(layer) = winhttp_proxy.as_ref().filter(|layer| layer.enabled) {
                (layer.http.clone(), layer.https.clone(), layer.socks.clone())
            } else {
                (
                    ProxyEndpointStatus::disabled(),
                    ProxyEndpointStatus::disabled(),
                    ProxyEndpointStatus::disabled(),
                )
            };

        Ok(ProxyStatusReport {
            enabled,
            http,
            https,
            socks,
            managed_services: self
                .managed_services
                .iter()
                .map(|name| crate::model::adapter::ManagedServiceStatus {
                    name: name.clone(),
                    http: ProxyEndpointStatus::disabled(),
                    https: ProxyEndpointStatus::disabled(),
                    socks: ProxyEndpointStatus::disabled(),
                })
                .collect(),
            user_proxy,
            winhttp_proxy,
        })
    }

    fn snapshot(&self) -> Result<ProxySnapshot, OsProxyError> {
        self.capture_snapshot()
    }

    fn clear_loopback_orphan(&self, host: &str, port: u16) -> Result<bool, OsProxyError> {
        self.clear_owned(host, port)
    }

    fn disable_owned(&self, host: &str, port: u16) -> Result<(), OsProxyError> {
        let _ = self.clear_owned(host, port)?;
        Ok(())
    }

    fn restore(&self, snapshot: &ProxySnapshot) -> Result<(), OsProxyError> {
        self.restore_layers(snapshot)
    }

    fn restore_and_forget(&self, snapshot: &ProxySnapshot) -> Result<(), OsProxyError> {
        self.restore_layers(snapshot)?;
        self.clear_saved_snapshot()
    }
}

impl WindowsProxyAdapter {
    fn clear_owned(&self, host: &str, port: u16) -> Result<bool, OsProxyError> {
        let mut errors = Vec::new();
        let mut cleared = false;

        if self.manage_user_proxy {
            match self.clear_owned_wininet(host, port) {
                Ok(did_clear) => cleared |= did_clear,
                Err(error) => errors.push(error),
            }
        }

        if self.manage_winhttp {
            match self.clear_owned_winhttp(host, port) {
                Ok(did_clear) => cleared |= did_clear,
                Err(error) => errors.push(error),
            }
        }

        if errors.is_empty() {
            Ok(cleared)
        } else {
            Err(OsProxyError::OperationFailed(errors.join("; ")))
        }
    }

    fn clear_owned_wininet(&self, host: &str, port: u16) -> Result<bool, String> {
        let snapshot = self
            .wininet
            .read()
            .map_err(|error| format!("wininet read: {error}"))?;
        let layer = wininet::layer_status_from_snapshot(&snapshot);
        if !layer_is_owned(&layer, host, port) {
            return Ok(false);
        }
        self.wininet
            .disable()
            .map_err(|error| format!("wininet: {error}"))?;
        Ok(true)
    }

    fn clear_owned_winhttp(&self, host: &str, port: u16) -> Result<bool, String> {
        let snapshot = winhttp::show_proxy(self.runner.as_ref())
            .map_err(|error| format!("winhttp read: {error}"))?;
        let layer = winhttp::layer_status_from_snapshot(&snapshot);
        if !layer_is_owned(&layer, host, port) {
            return Ok(false);
        }
        winhttp::reset_proxy(self.runner.as_ref()).map_err(|error| format!("winhttp: {error}"))?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use crate::TEST_PORT;
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    use super::super::command::CommandRunner;
    use super::super::inet::wininet::WinInetStore;
    use super::*;
    use crate::model::snapshot::{ProxyEndpointSnapshot, WinHttpSnapshot, WinInetSnapshot};

    struct MockWinInetStore {
        state: Mutex<WinInetSnapshot>,
        calls: Mutex<Vec<String>>,
    }

    impl MockWinInetStore {
        fn disabled() -> Self {
            Self {
                state: Mutex::new(WinInetSnapshot {
                    proxy_enable: 0,
                    proxy_server: String::new(),
                    proxy_override: String::new(),
                    applied_endpoint: None,
                }),
                calls: Mutex::new(Vec::new()),
            }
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

    #[test]
    fn disable_restores_saved_snapshot_instead_of_blind_reset() {
        let wininet = Arc::new(MockWinInetStore::disabled());
        let runner = Arc::new(MockRunner::new(vec![Ok(String::new())]));
        let adapter =
            WindowsProxyAdapter::with_deps(vec![], true, true, None, wininet.clone(), runner);

        let original = WinInetSnapshot {
            proxy_enable: 1,
            proxy_server: "10.0.0.2:8080".into(),
            proxy_override: "<local>".into(),
            applied_endpoint: None,
        };
        adapter
            .saved_snapshot
            .lock()
            .unwrap()
            .replace(ProxySnapshot {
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
            });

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
        let runner = Arc::new(MockRunner::new(vec![]));
        let adapter =
            WindowsProxyAdapter::with_deps(vec![], true, false, None, wininet.clone(), runner);

        adapter.disable_owned("127.0.0.1", TEST_PORT).unwrap();
        assert!(wininet.calls.lock().unwrap().is_empty());

        wininet.enable("127.0.0.1", TEST_PORT, &[]).unwrap();
        wininet.calls.lock().unwrap().clear();
        adapter.disable_owned("127.0.0.1", TEST_PORT).unwrap();
        assert_eq!(
            wininet.calls.lock().unwrap().clone(),
            vec!["disable".to_string()]
        );
    }

    #[test]
    fn clear_loopback_orphan_returns_false_when_proxy_is_disabled() {
        let wininet = Arc::new(MockWinInetStore::disabled());
        let runner = Arc::new(MockRunner::new(vec![]));
        let adapter =
            WindowsProxyAdapter::with_deps(vec![], true, false, None, wininet.clone(), runner);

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
        let runner = Arc::new(MockRunner::new(vec![]));
        let adapter =
            WindowsProxyAdapter::with_deps(vec![], true, false, None, wininet.clone(), runner);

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

    struct FailingEnableWinInetStore {
        inner: Arc<MockWinInetStore>,
    }

    impl WinInetStore for FailingEnableWinInetStore {
        fn read(&self) -> Result<WinInetSnapshot, OsProxyError> {
            self.inner.read()
        }

        fn enable(&self, _host: &str, _port: u16, _bypass: &[String]) -> Result<(), OsProxyError> {
            Err(OsProxyError::OperationFailed(
                "simulated registry failure".into(),
            ))
        }

        fn restore(&self, snapshot: &WinInetSnapshot) -> Result<(), OsProxyError> {
            self.inner.restore(snapshot)
        }

        fn disable(&self) -> Result<(), OsProxyError> {
            self.inner.disable()
        }
    }

    #[test]
    fn failed_reenable_preserves_original_baseline_and_prior_applied_endpoint() {
        let dir = tempfile::tempdir().expect("tempdir");
        let snapshot_path = dir.path().join("proxy-snapshot.json");
        let store = Arc::new(MockWinInetStore::disabled());
        let runner = Arc::new(MockRunner::new(vec![]));
        let initial_adapter = WindowsProxyAdapter::with_deps(
            vec![],
            true,
            false,
            Some(snapshot_path.clone()),
            store.clone(),
            runner.clone(),
        );
        initial_adapter
            .enable("127.0.0.1", TEST_PORT, &["<local>".into()])
            .expect("initial enable");

        let failing_adapter = WindowsProxyAdapter::with_deps(
            vec![],
            true,
            false,
            Some(snapshot_path.clone()),
            Arc::new(FailingEnableWinInetStore {
                inner: store.clone(),
            }),
            runner,
        );
        let result = failing_adapter.enable("127.0.0.1", 18080, &["<local>".into()]);

        let persisted: ProxySnapshot =
            serde_json::from_str(&std::fs::read_to_string(&snapshot_path).expect("read snapshot"))
                .expect("parse snapshot");
        let applied = persisted
            .wininet
            .expect("wininet snapshot")
            .applied_endpoint
            .expect("applied endpoint");
        assert!(result.is_err());
        assert_eq!(applied.host.as_deref(), Some("127.0.0.1"));
        assert_eq!(applied.port, Some(TEST_PORT));
    }

    #[test]
    fn snapshot_commit_disk_failure_does_not_poison_cached_applied_endpoint() {
        let dir = tempfile::tempdir().expect("tempdir");
        let unwritable_path = dir.path().join("existing-dir");
        std::fs::create_dir_all(&unwritable_path).expect("create blocking directory");
        let store = Arc::new(MockWinInetStore::disabled());
        let runner = Arc::new(MockRunner::new(vec![]));
        let adapter = WindowsProxyAdapter::with_deps(
            vec![],
            true,
            false,
            Some(unwritable_path),
            store,
            runner,
        );
        adapter
            .saved_snapshot
            .lock()
            .unwrap()
            .replace(ProxySnapshot {
                http: ProxyEndpointSnapshot::disabled(),
                https: ProxyEndpointSnapshot::disabled(),
                socks: ProxyEndpointSnapshot::disabled(),
                bypass: Vec::new(),
                managed_services: None,
                wininet: Some(WinInetSnapshot {
                    proxy_enable: 0,
                    proxy_server: String::new(),
                    proxy_override: String::new(),
                    applied_endpoint: Some(ProxyEndpointSnapshot {
                        enabled: true,
                        host: Some("127.0.0.1".into()),
                        port: Some(TEST_PORT),
                    }),
                }),
                winhttp: None,
            });

        let result = adapter.enable("127.0.0.1", 18080, &["<local>".into()]);

        let cached_port = adapter
            .saved_snapshot()
            .expect("read cached snapshot")
            .expect("snapshot cached")
            .wininet
            .expect("wininet snapshot")
            .applied_endpoint
            .expect("applied endpoint")
            .port;
        assert!(result.is_err());
        assert_eq!(cached_port, Some(TEST_PORT));
    }

    #[test]
    fn reloaded_adapter_preserves_applied_endpoint_and_original_baseline() {
        let dir = tempfile::tempdir().expect("tempdir");
        let snapshot_path = dir.path().join("proxy-snapshot.json");
        let store = Arc::new(MockWinInetStore::disabled());
        let runner = Arc::new(MockRunner::new(vec![]));
        let adapter = WindowsProxyAdapter::with_deps(
            vec![],
            true,
            false,
            Some(snapshot_path.clone()),
            store.clone(),
            runner.clone(),
        );
        adapter
            .enable("127.0.0.1", 18080, &["<local>".into()])
            .expect("enable");

        let reloaded =
            WindowsProxyAdapter::with_deps(vec![], true, false, Some(snapshot_path), store, runner);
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
    }
}
