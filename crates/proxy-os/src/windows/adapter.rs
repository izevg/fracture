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
        self.ensure_snapshot_saved()?;
        if self.manage_user_proxy {
            self.wininet.enable(host, port, bypass)?;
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

    fn restore(&self, snapshot: &ProxySnapshot) -> Result<(), OsProxyError> {
        self.restore_layers(snapshot)
    }

    fn restore_and_forget(&self, snapshot: &ProxySnapshot) -> Result<(), OsProxyError> {
        self.restore_layers(snapshot)?;
        self.clear_saved_snapshot()
    }

    fn disable_owned(&self, host: &str, port: u16) -> Result<(), OsProxyError> {
        let mut errors = Vec::new();

        if self.manage_user_proxy {
            match self.wininet.read() {
                Ok(snapshot) => {
                    let layer = wininet::layer_status_from_snapshot(&snapshot);
                    if layer_is_owned(&layer, host, port) {
                        if let Err(error) = self.wininet.disable() {
                            errors.push(format!("wininet: {error}"));
                        }
                    }
                }
                Err(error) => errors.push(format!("wininet read: {error}")),
            }
        }

        if self.manage_winhttp {
            match winhttp::show_proxy(self.runner.as_ref()) {
                Ok(snapshot) => {
                    let layer = winhttp::layer_status_from_snapshot(&snapshot);
                    if layer_is_owned(&layer, host, port) {
                        if let Err(error) = winhttp::reset_proxy(self.runner.as_ref()) {
                            errors.push(format!("winhttp: {error}"));
                        }
                    }
                }
                Err(error) => errors.push(format!("winhttp read: {error}")),
            }
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(OsProxyError::OperationFailed(errors.join("; ")))
        }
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
        responses: Mutex<VecDeque<Result<String, OsProxyError>>>,
    }

    impl MockRunner {
        fn new(responses: Vec<Result<String, OsProxyError>>) -> Self {
            Self {
                responses: Mutex::new(responses.into()),
            }
        }
    }

    impl CommandRunner for MockRunner {
        fn run(&self, _program: &str, _args: &[&str]) -> Result<String, OsProxyError> {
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
}
