use crate::error::OsProxyError;
use crate::model::adapter::{
    ManagedServiceStatus, ProxyEndpointStatus, ProxyStatusReport, SystemProxyAdapter,
};
use crate::model::snapshot::ProxySnapshot;

use super::net::networksetup::NetworkSetup;
use super::MacOsProxyAdapter;

impl SystemProxyAdapter for MacOsProxyAdapter {
    fn enable(&self, host: &str, port: u16, bypass: &[String]) -> Result<(), OsProxyError> {
        if self.managed_services.is_empty() {
            return Err(OsProxyError::OperationFailed(
                "no managed network services configured".into(),
            ));
        }

        self.ensure_snapshot_saved()?;

        let networksetup = NetworkSetup::new(self.runner.as_ref());
        for service in &self.managed_services {
            networksetup.set_proxies(service, host, port, bypass)?;
        }

        Ok(())
    }

    fn disable(&self) -> Result<(), OsProxyError> {
        if let Some(snapshot) = self.saved_snapshot()? {
            self.restore(&snapshot)?;
            self.clear_saved_snapshot()?;
            return Ok(());
        }

        let networksetup = NetworkSetup::new(self.runner.as_ref());
        for service in &self.managed_services {
            networksetup.disable_proxies(service);
        }
        Ok(())
    }

    fn status(&self) -> Result<ProxyStatusReport, OsProxyError> {
        let networksetup = NetworkSetup::new(self.runner.as_ref());
        let mut managed_services = Vec::with_capacity(self.managed_services.len());
        let mut any_enabled = false;

        for name in &self.managed_services {
            let http = networksetup.get_web_proxy(name)?;
            let https = networksetup.get_secure_web_proxy(name)?;
            let socks = networksetup.get_socks_firewall_proxy(name)?;

            if http.enabled || https.enabled || socks.enabled {
                any_enabled = true;
            }

            managed_services.push(ManagedServiceStatus {
                name: name.clone(),
                http,
                https,
                socks,
            });
        }

        let (http, https, socks) = aggregate_endpoint_status(&managed_services);

        Ok(ProxyStatusReport {
            enabled: any_enabled,
            http,
            https,
            socks,
            managed_services,
            user_proxy: None,
            winhttp_proxy: None,
        })
    }

    fn snapshot(&self) -> Result<ProxySnapshot, OsProxyError> {
        self.capture_snapshot()
    }

    fn restore(&self, snapshot: &ProxySnapshot) -> Result<(), OsProxyError> {
        let services = snapshot.managed_services.as_ref().ok_or_else(|| {
            OsProxyError::RestoreFailed("snapshot missing managed_services".into())
        })?;

        // Every service is attempted; one failing service must not leave the
        // others pointed at Fracture.
        let networksetup = NetworkSetup::new(self.runner.as_ref());
        let errors: Vec<String> = services
            .iter()
            .filter_map(|service| {
                networksetup
                    .restore_service(service)
                    .err()
                    .map(|error| format!("failed to restore service {}: {error}", service.name))
            })
            .collect();
        if errors.is_empty() {
            Ok(())
        } else {
            Err(OsProxyError::RestoreFailed(errors.join("; ")))
        }
    }

    fn restore_and_forget(&self, snapshot: &ProxySnapshot) -> Result<(), OsProxyError> {
        self.restore(snapshot)?;
        self.clear_saved_snapshot()
    }

    fn disable_owned(&self, host: &str, port: u16) -> Result<(), OsProxyError> {
        self.clear_owned(host, port).map(|_| ())
    }

    fn clear_loopback_orphan(&self, host: &str, port: u16) -> Result<bool, OsProxyError> {
        self.clear_owned(host, port).map(|cleared| cleared > 0)
    }
}

impl MacOsProxyAdapter {
    /// Turns off every managed-service layer pointing at `host:port`; every
    /// service is attempted. Returns the number of layers cleared; logs a
    /// warning per service that had any.
    fn clear_owned(&self, host: &str, port: u16) -> Result<usize, OsProxyError> {
        let networksetup = NetworkSetup::new(self.runner.as_ref());
        let mut errors = Vec::new();
        let mut total = 0;
        for service in &self.managed_services {
            match networksetup.disable_owned_proxies(service, host, port) {
                Ok(0) => {}
                Ok(cleared) => {
                    tracing::warn!(
                        service = %service,
                        layers = cleared,
                        host,
                        port,
                        "cleared orphaned Fracture proxy"
                    );
                    total += cleared;
                }
                Err(error) => errors.push(error.to_string()),
            }
        }
        if errors.is_empty() {
            Ok(total)
        } else {
            Err(OsProxyError::OperationFailed(errors.join("; ")))
        }
    }
}

fn aggregate_endpoint_status(
    services: &[ManagedServiceStatus],
) -> (
    ProxyEndpointStatus,
    ProxyEndpointStatus,
    ProxyEndpointStatus,
) {
    if let Some(service) = services
        .iter()
        .find(|service| service.http.enabled || service.https.enabled || service.socks.enabled)
        .or_else(|| services.first())
    {
        (
            service.http.clone(),
            service.https.clone(),
            service.socks.clone(),
        )
    } else {
        (
            ProxyEndpointStatus::disabled(),
            ProxyEndpointStatus::disabled(),
            ProxyEndpointStatus::disabled(),
        )
    }
}

#[cfg(test)]
mod tests {
    use crate::TEST_PORT;
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    use super::super::command::CommandRunner;
    use super::super::MacOsProxyAdapter;
    use super::*;
    use crate::model::snapshot::{ManagedServiceSnapshot, ProxyEndpointSnapshot};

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

    fn disabled_service_output() -> String {
        "Enabled: No\nServer: 127.0.0.1\nPort: 8080\n".into()
    }

    #[test]
    fn enable_fails_without_managed_services() {
        let adapter =
            MacOsProxyAdapter::with_runner(vec![], Arc::new(MockRunner::new(vec![])), None);
        let error = adapter.enable("127.0.0.1", TEST_PORT, &[]).unwrap_err();
        assert!(matches!(error, OsProxyError::OperationFailed(_)));
    }

    #[test]
    fn enable_saves_snapshot_before_applying_proxies() {
        let runner = Arc::new(MockRunner::new(vec![
            Ok(disabled_service_output()),
            Ok(disabled_service_output()),
            Ok(disabled_service_output()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
        ]));
        let adapter = MacOsProxyAdapter::with_runner(vec!["Wi-Fi".to_string()], runner, None);

        adapter
            .enable("127.0.0.1", TEST_PORT, &["localhost".to_string()])
            .unwrap();

        let saved = adapter.saved_snapshot.lock().unwrap();
        let snapshot = saved.as_ref().expect("snapshot should be saved");
        assert_eq!(snapshot.managed_services.as_ref().unwrap().len(), 1);
    }

    #[test]
    fn disable_returns_ok_when_proxy_already_off() {
        let runner = Arc::new(MockRunner::new(vec![
            Err(OsProxyError::OperationFailed("already off".into())),
            Err(OsProxyError::OperationFailed("already off".into())),
            Err(OsProxyError::OperationFailed("already off".into())),
        ]));
        let adapter =
            MacOsProxyAdapter::with_runner(vec!["Wi-Fi".to_string()], runner.clone(), None);

        adapter.disable().unwrap();

        let calls = runner.calls.lock().unwrap();
        let arguments: Vec<_> = calls.iter().map(|(_, args)| args.as_slice()).collect();
        assert_eq!(
            arguments,
            [
                ["-setwebproxystate", "Wi-Fi", "off"],
                ["-setsecurewebproxystate", "Wi-Fi", "off"],
                ["-setsocksfirewallproxystate", "Wi-Fi", "off"],
            ]
        );
    }

    #[test]
    fn disable_restores_saved_snapshot_before_clearing_it() {
        let runner = Arc::new(MockRunner::new(vec![
            Ok(disabled_service_output()),
            Ok(disabled_service_output()),
            Ok(disabled_service_output()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
        ]));
        let adapter =
            MacOsProxyAdapter::with_runner(vec!["Wi-Fi".to_string()], runner.clone(), None);

        adapter.enable("127.0.0.1", TEST_PORT, &[]).unwrap();
        adapter.disable().unwrap();

        let calls = runner.calls.lock().unwrap();
        assert!(calls.iter().any(|(_, args)| {
            args == &vec![
                "-setwebproxy".to_string(),
                "Wi-Fi".to_string(),
                "127.0.0.1".to_string(),
                "8080".to_string(),
            ]
        }));
        assert!(adapter.saved_snapshot.lock().unwrap().is_none());
    }

    #[test]
    fn status_marks_enabled_when_any_service_proxy_is_on() {
        let runner = Arc::new(MockRunner::new(vec![
            Ok(format!(
                "Enabled: Yes\nServer: 127.0.0.1\nPort: {TEST_PORT}\n"
            )),
            Ok(disabled_service_output()),
            Ok(disabled_service_output()),
        ]));
        let adapter = MacOsProxyAdapter::with_runner(vec!["Wi-Fi".to_string()], runner, None);

        let report = adapter.status().unwrap();
        assert!(report.enabled);
        assert!(report.http.enabled);
        assert_eq!(report.http.port, Some(TEST_PORT));
    }

    #[test]
    fn restore_and_forget_clears_memory_and_disk_snapshot() {
        let dir = std::env::temp_dir().join(format!("fracture-os-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("proxy-snapshot-forget.json");
        let runner = Arc::new(MockRunner::new(vec![
            Ok(disabled_service_output()),
            Ok(disabled_service_output()),
            Ok(disabled_service_output()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
        ]));
        let adapter =
            MacOsProxyAdapter::with_runner(vec!["Wi-Fi".to_string()], runner, Some(path.clone()));

        adapter.enable("127.0.0.1", TEST_PORT, &[]).unwrap();
        assert!(path.exists(), "enable must persist the snapshot");
        let snapshot = adapter.saved_snapshot().unwrap().expect("saved");

        adapter.restore_and_forget(&snapshot).unwrap();

        assert!(adapter.saved_snapshot().unwrap().is_none());
        assert!(!path.exists(), "restore_and_forget must delete the file");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn proxy_output(enabled: bool, host: &str, port: u16) -> String {
        format!(
            "Enabled: {}\nServer: {host}\nPort: {port}\n",
            if enabled { "Yes" } else { "No" }
        )
    }

    #[test]
    fn disable_owned_turns_off_only_fracture_endpoints() {
        let runner = Arc::new(MockRunner::new(vec![
            // Service A: web + secure point at Fracture, socks off.
            Ok(proxy_output(true, "127.0.0.1", TEST_PORT)),
            Ok(proxy_output(true, "127.0.0.1", TEST_PORT)),
            Ok(proxy_output(false, "", 0)),
            Ok(String::new()),
            Ok(String::new()),
            // Service B: user proxy on every layer.
            Ok(proxy_output(true, "10.0.0.1", 3128)),
            Ok(proxy_output(true, "10.0.0.1", 3128)),
            Ok(proxy_output(true, "10.0.0.1", 1080)),
        ]));
        let adapter = MacOsProxyAdapter::with_runner(
            vec!["A".to_string(), "B".to_string()],
            runner.clone(),
            None,
        );

        adapter.disable_owned("127.0.0.1", TEST_PORT).unwrap();

        let calls = runner.calls.lock().unwrap();
        let offs: Vec<_> = calls
            .iter()
            .filter(|(_, args)| args.last().map(String::as_str) == Some("off"))
            .map(|(_, args)| args.clone())
            .collect();
        assert_eq!(
            offs,
            vec![
                vec!["-setwebproxystate", "A", "off"],
                vec!["-setsecurewebproxystate", "A", "off"],
            ]
        );
    }

    fn off_calls(runner: &MockRunner) -> Vec<Vec<String>> {
        runner
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, args)| args.last().map(String::as_str) == Some("off"))
            .map(|(_, args)| args.clone())
            .collect()
    }

    #[test]
    fn clear_loopback_orphan_turns_off_all_three_layers() {
        let runner = Arc::new(MockRunner::new(vec![
            Ok(proxy_output(true, "127.0.0.1", TEST_PORT)),
            Ok(proxy_output(true, "127.0.0.1", TEST_PORT)),
            Ok(proxy_output(true, "127.0.0.1", TEST_PORT)),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
        ]));
        let adapter =
            MacOsProxyAdapter::with_runner(vec!["Wi-Fi".to_string()], runner.clone(), None);

        let cleared = adapter
            .clear_loopback_orphan("127.0.0.1", TEST_PORT)
            .unwrap();

        assert!(cleared);
        assert_eq!(
            off_calls(&runner),
            vec![
                vec!["-setwebproxystate", "Wi-Fi", "off"],
                vec!["-setsecurewebproxystate", "Wi-Fi", "off"],
                vec!["-setsocksfirewallproxystate", "Wi-Fi", "off"],
            ]
        );
        // Idempotent: a second pass sees everything off and mutates nothing.
        let runner = Arc::new(MockRunner::new(vec![
            Ok(proxy_output(false, "", 0)),
            Ok(proxy_output(false, "", 0)),
            Ok(proxy_output(false, "", 0)),
        ]));
        let adapter =
            MacOsProxyAdapter::with_runner(vec!["Wi-Fi".to_string()], runner.clone(), None);
        assert!(!adapter
            .clear_loopback_orphan("127.0.0.1", TEST_PORT)
            .unwrap());
        assert!(off_calls(&runner).is_empty());
    }

    #[test]
    fn clear_loopback_orphan_never_touches_foreign_proxies() {
        let runner = Arc::new(MockRunner::new(vec![
            Ok(proxy_output(true, "10.0.0.5", 8080)),
            Ok(proxy_output(true, "127.0.0.1", TEST_PORT + 1)),
            Ok(proxy_output(true, "10.0.0.5", TEST_PORT)),
        ]));
        let adapter =
            MacOsProxyAdapter::with_runner(vec!["Wi-Fi".to_string()], runner.clone(), None);

        let cleared = adapter
            .clear_loopback_orphan("127.0.0.1", TEST_PORT)
            .unwrap();

        assert!(!cleared);
        assert!(off_calls(&runner).is_empty(), "no mutating call allowed");
        assert_eq!(runner.calls.lock().unwrap().len(), 3, "reads only");
    }

    #[test]
    fn disable_owned_reports_failed_read() {
        let runner = Arc::new(MockRunner::new(vec![
            Err(OsProxyError::OperationFailed("read failed".into())),
            Ok(proxy_output(false, "", 0)),
            Ok(proxy_output(false, "", 0)),
        ]));
        let adapter = MacOsProxyAdapter::with_runner(vec!["A".to_string()], runner, None);
        assert!(adapter.disable_owned("127.0.0.1", TEST_PORT).is_err());
    }

    #[test]
    fn restore_and_forget_reports_forget_failure_distinctly_and_keeps_memory() {
        let dir = std::env::temp_dir().join(format!("fracture-os-forget-{}", std::process::id()));
        // A non-empty directory at the snapshot path cannot be removed as a file.
        let path = dir.join("proxy-snapshot.json");
        std::fs::create_dir_all(path.join("blocker")).unwrap();
        let runner = Arc::new(MockRunner::new(vec![]));
        let adapter = MacOsProxyAdapter::with_runner(vec!["Wi-Fi".to_string()], runner, Some(path));
        adapter
            .saved_snapshot
            .lock()
            .unwrap()
            .replace(ProxySnapshot::empty());

        let snapshot = ProxySnapshot {
            managed_services: Some(vec![]),
            ..ProxySnapshot::empty()
        };
        let error = adapter.restore_and_forget(&snapshot).unwrap_err();

        assert!(matches!(error, OsProxyError::SnapshotForgetFailed(_)));
        assert!(
            adapter.saved_snapshot().unwrap().is_some(),
            "memory must survive a failed file removal"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn restore_applies_managed_service_snapshot() {
        let runner = Arc::new(FakeNetworksetup::with_user_proxy(
            &["Wi-Fi"],
            "192.0.2.10",
            3128,
        ));
        let adapter =
            MacOsProxyAdapter::with_runner(vec!["Wi-Fi".to_string()], runner.clone(), None);
        let snapshot = ProxySnapshot {
            http: ProxyEndpointSnapshot::disabled(),
            https: ProxyEndpointSnapshot::disabled(),
            socks: ProxyEndpointSnapshot::disabled(),
            bypass: Vec::new(),
            managed_services: Some(vec![ManagedServiceSnapshot {
                name: "Wi-Fi".to_string(),
                http: ProxyEndpointSnapshot {
                    enabled: true,
                    host: Some("127.0.0.1".to_string()),
                    port: Some(8080),
                },
                https: ProxyEndpointSnapshot::disabled(),
                socks: ProxyEndpointSnapshot::disabled(),
                bypass: vec!["localhost".to_string()],
                macos: None,
            }]),
            wininet: None,
            winhttp: None,
        };

        adapter.restore(&snapshot).unwrap();

        assert_eq!(
            runner.state("Wi-Fi", "webproxy"),
            (true, "127.0.0.1".into(), 8080)
        );
        assert!(!runner.state("Wi-Fi", "securewebproxy").0);
        assert!(!runner.state("Wi-Fi", "socksfirewallproxy").0);
        assert!(runner
            .calls
            .lock()
            .unwrap()
            .iter()
            .any(|args| { args == &["-setproxybypassdomains", "Wi-Fi", "localhost"] }));
    }

    type LayerState = (bool, String, u16);

    /// Stateful `networksetup`: get/set per service and layer.
    #[derive(Default)]
    struct FakeNetworksetup {
        layers: Mutex<std::collections::BTreeMap<(String, &'static str), LayerState>>,
        calls: Mutex<Vec<Vec<String>>>,
        fail_service: Option<String>,
    }

    fn layer_of(flag: &str) -> Option<&'static str> {
        let name = flag
            .trim_start_matches("-get")
            .trim_start_matches("-set")
            .trim_end_matches("state");
        ["webproxy", "securewebproxy", "socksfirewallproxy"]
            .into_iter()
            .find(|layer| *layer == name)
    }

    impl FakeNetworksetup {
        fn with_user_proxy(services: &[&str], host: &str, port: u16) -> Self {
            let fake = Self::default();
            for service in services {
                for layer in ["webproxy", "securewebproxy", "socksfirewallproxy"] {
                    fake.layers
                        .lock()
                        .unwrap()
                        .insert(((*service).to_owned(), layer), (true, host.into(), port));
                }
            }
            fake
        }

        fn state(&self, service: &str, layer: &'static str) -> LayerState {
            self.layers.lock().unwrap()[&(service.to_owned(), layer)].clone()
        }

        fn off_calls(&self) -> usize {
            self.calls
                .lock()
                .unwrap()
                .iter()
                .filter(|args| args[0].ends_with("state") && args.last().unwrap() == "off")
                .count()
        }
    }

    impl CommandRunner for FakeNetworksetup {
        fn run(&self, _program: &str, args: &[&str]) -> Result<String, OsProxyError> {
            self.calls
                .lock()
                .unwrap()
                .push(args.iter().map(|a| (*a).to_owned()).collect());
            let service = args[1].to_owned();
            if self.fail_service.as_deref() == Some(service.as_str()) {
                return Err(OsProxyError::OperationFailed("simulated".into()));
            }
            let flag = args[0];
            if flag.contains("bypass") {
                return Ok(format!(
                    "There aren't any bypass domains set on {service}.\n"
                ));
            }
            let layer = layer_of(flag).expect("known layer");
            let mut layers = self.layers.lock().unwrap();
            let entry = layers
                .entry((service, layer))
                .or_insert((false, String::new(), 0));
            if flag.starts_with("-get") {
                return Ok(format!(
                    "Enabled: {}\nServer: {}\nPort: {}\n",
                    if entry.0 { "Yes" } else { "No" },
                    entry.1,
                    entry.2
                ));
            }
            if flag.ends_with("state") {
                entry.0 = args[2] == "on";
            } else {
                entry.1 = args[2].to_owned();
                entry.2 = args[3].parse().unwrap();
                // networksetup -set*proxy also switches the layer on.
                entry.0 = true;
            }
            Ok(String::new())
        }
    }

    #[test]
    fn connect_disconnect_restores_user_proxy_without_ever_switching_it_off() {
        let dir = std::env::temp_dir().join(format!("fracture-os-e2e-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let runner = Arc::new(FakeNetworksetup::with_user_proxy(
            &["Wi-Fi"],
            "10.0.0.1",
            3128,
        ));
        let adapter = MacOsProxyAdapter::with_runner(
            vec!["Wi-Fi".to_string()],
            runner.clone(),
            Some(dir.join("proxy-snapshot.json")),
        );

        adapter.enable("127.0.0.1", TEST_PORT, &[]).unwrap();
        assert_eq!(runner.state("Wi-Fi", "webproxy").1, "127.0.0.1");
        let snapshot = adapter.saved_snapshot().unwrap().expect("snapshot saved");
        adapter.restore_and_forget(&snapshot).unwrap();

        for layer in ["webproxy", "securewebproxy", "socksfirewallproxy"] {
            assert_eq!(
                runner.state("Wi-Fi", layer),
                (true, "10.0.0.1".to_string(), 3128),
                "{layer}"
            );
        }
        assert_eq!(runner.off_calls(), 0, "{:?}", runner.calls.lock().unwrap());
        assert!(!dir.join("proxy-snapshot.json").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn restore_attempts_every_service_when_the_first_fails() {
        let mut fake = FakeNetworksetup::with_user_proxy(&["A", "B"], "10.0.0.1", 3128);
        fake.fail_service = Some("A".into());
        let runner = Arc::new(fake);
        // Both services currently point at Fracture.
        for service in ["A", "B"] {
            for layer in ["webproxy", "securewebproxy", "socksfirewallproxy"] {
                runner.layers.lock().unwrap().insert(
                    (service.to_owned(), layer),
                    (true, "127.0.0.1".into(), TEST_PORT),
                );
            }
        }
        let adapter = MacOsProxyAdapter::with_runner(
            vec!["A".to_string(), "B".to_string()],
            runner.clone(),
            None,
        );
        let user = ProxyEndpointSnapshot {
            enabled: true,
            host: Some("10.0.0.1".into()),
            port: Some(3128),
        };
        let service = |name: &str| ManagedServiceSnapshot {
            name: name.into(),
            http: user.clone(),
            https: user.clone(),
            socks: user.clone(),
            bypass: vec![],
            macos: None,
        };
        let snapshot = ProxySnapshot {
            managed_services: Some(vec![service("A"), service("B")]),
            ..ProxySnapshot::empty()
        };

        let error = adapter.restore(&snapshot).unwrap_err();

        assert!(error.to_string().contains('A'), "{error}");
        assert_eq!(
            runner.state("B", "webproxy"),
            (true, "10.0.0.1".to_string(), 3128),
            "B must be restored although A failed"
        );
    }
}
