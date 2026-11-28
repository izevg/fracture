use crate::error::OsProxyError;
use crate::model::adapter::ProxyEndpointStatus;
use crate::model::snapshot::{ManagedServiceSnapshot, ProxyEndpointSnapshot};

use super::super::command::CommandRunner;

const NETWORKSETUP: &str = "/usr/sbin/networksetup";

pub struct NetworkSetup<'a> {
    runner: &'a dyn CommandRunner,
}

impl<'a> NetworkSetup<'a> {
    pub fn new(runner: &'a dyn CommandRunner) -> Self {
        Self { runner }
    }

    pub fn get_web_proxy(&self, service: &str) -> Result<ProxyEndpointStatus, OsProxyError> {
        let output = self.runner.run(NETWORKSETUP, &["-getwebproxy", service])?;
        Ok(parse_proxy_output(&output))
    }

    pub fn get_secure_web_proxy(&self, service: &str) -> Result<ProxyEndpointStatus, OsProxyError> {
        let output = self
            .runner
            .run(NETWORKSETUP, &["-getsecurewebproxy", service])?;
        Ok(parse_proxy_output(&output))
    }

    pub fn get_socks_firewall_proxy(
        &self,
        service: &str,
    ) -> Result<ProxyEndpointStatus, OsProxyError> {
        let output = self
            .runner
            .run(NETWORKSETUP, &["-getsocksfirewallproxy", service])?;
        Ok(parse_proxy_output(&output))
    }

    pub fn get_bypass_domains(&self, service: &str) -> Result<Vec<String>, OsProxyError> {
        let output = self
            .runner
            .run(NETWORKSETUP, &["-getproxybypassdomains", service])?;
        Ok(parse_bypass_domains(&output))
    }

    pub fn set_proxies(
        &self,
        service: &str,
        host: &str,
        port: u16,
        bypass: &[String],
    ) -> Result<(), OsProxyError> {
        let port = port.to_string();

        self.runner
            .run(NETWORKSETUP, &["-setwebproxy", service, host, &port])?;
        self.runner
            .run(NETWORKSETUP, &["-setsecurewebproxy", service, host, &port])?;
        self.runner.run(
            NETWORKSETUP,
            &["-setsocksfirewallproxy", service, host, &port],
        )?;

        set_bypass_domains(self.runner, service, bypass)?;

        self.runner
            .run(NETWORKSETUP, &["-setwebproxystate", service, "on"])?;
        self.runner
            .run(NETWORKSETUP, &["-setsecurewebproxystate", service, "on"])?;
        self.runner.run(
            NETWORKSETUP,
            &["-setsocksfirewallproxystate", service, "on"],
        )?;

        Ok(())
    }

    pub fn disable_proxies(&self, service: &str) {
        let _ = self
            .runner
            .run(NETWORKSETUP, &["-setwebproxystate", service, "off"]);
        let _ = self
            .runner
            .run(NETWORKSETUP, &["-setsecurewebproxystate", service, "off"]);
        let _ = self.runner.run(
            NETWORKSETUP,
            &["-setsocksfirewallproxystate", service, "off"],
        );
    }

    /// Turns off only the layers of `service` whose current value is
    /// `host:port`; user-configured proxies are left untouched. Every layer is
    /// attempted; failures are reported together. Returns how many layers were
    /// turned off.
    pub fn disable_owned_proxies(
        &self,
        service: &str,
        host: &str,
        port: u16,
    ) -> Result<usize, OsProxyError> {
        let mut errors = Vec::new();
        let mut cleared = 0;
        let layers = [
            (self.get_web_proxy(service), "-setwebproxystate", "web"),
            (
                self.get_secure_web_proxy(service),
                "-setsecurewebproxystate",
                "secure web",
            ),
            (
                self.get_socks_firewall_proxy(service),
                "-setsocksfirewallproxystate",
                "socks",
            ),
        ];
        for (status, set_state, label) in layers {
            match status {
                Ok(endpoint) if crate::model::adapter::endpoint_is_owned(&endpoint, host, port) => {
                    match self.runner.run(NETWORKSETUP, &[set_state, service, "off"]) {
                        Ok(_) => cleared += 1,
                        Err(error) => errors.push(format!("{service} {label}: {error}")),
                    }
                }
                Ok(_) => {}
                Err(error) => errors.push(format!("{service} {label} read: {error}")),
            }
        }
        if errors.is_empty() {
            Ok(cleared)
        } else {
            Err(OsProxyError::OperationFailed(errors.join("; ")))
        }
    }

    pub fn restore_service(&self, snapshot: &ManagedServiceSnapshot) -> Result<(), OsProxyError> {
        if let Some(settings) = &snapshot.macos {
            return self.runner.restore_proxy_settings(settings);
        }

        restore_endpoint(
            self.runner,
            &snapshot.name,
            "-setwebproxy",
            "-setwebproxystate",
            &snapshot.http,
        )?;
        restore_endpoint(
            self.runner,
            &snapshot.name,
            "-setsecurewebproxy",
            "-setsecurewebproxystate",
            &snapshot.https,
        )?;
        restore_endpoint(
            self.runner,
            &snapshot.name,
            "-setsocksfirewallproxy",
            "-setsocksfirewallproxystate",
            &snapshot.socks,
        )?;

        set_bypass_domains(self.runner, &snapshot.name, &snapshot.bypass)?;

        Ok(())
    }

    pub fn capture_service_snapshot(
        &self,
        service: &str,
    ) -> Result<ManagedServiceSnapshot, OsProxyError> {
        Ok(ManagedServiceSnapshot {
            name: service.to_string(),
            http: endpoint_status_to_snapshot(self.get_web_proxy(service)?),
            https: endpoint_status_to_snapshot(self.get_secure_web_proxy(service)?),
            socks: endpoint_status_to_snapshot(self.get_socks_firewall_proxy(service)?),
            bypass: self.get_bypass_domains(service)?,
            macos: self.runner.capture_proxy_settings(service)?,
        })
    }
}

fn restore_endpoint(
    runner: &dyn CommandRunner,
    service: &str,
    set_proxy_flag: &str,
    set_state_flag: &str,
    endpoint: &ProxyEndpointSnapshot,
) -> Result<(), OsProxyError> {
    if let (Some(host), Some(port)) = (&endpoint.host, endpoint.port) {
        let port = port.to_string();
        runner.run(NETWORKSETUP, &[set_proxy_flag, service, host, &port])?;
    }

    let state = if endpoint.enabled { "on" } else { "off" };
    runner.run(NETWORKSETUP, &[set_state_flag, service, state])?;

    Ok(())
}

fn set_bypass_domains(
    runner: &dyn CommandRunner,
    service: &str,
    bypass: &[String],
) -> Result<(), OsProxyError> {
    let mut bypass_args = vec!["-setproxybypassdomains", service];
    if bypass.is_empty() {
        // networksetup treats "Empty" as the documented sentinel for clearing the list.
        bypass_args.push("Empty");
    } else {
        let bypass_refs: Vec<&str> = bypass.iter().map(String::as_str).collect();
        bypass_args.extend_from_slice(&bypass_refs);
    }
    runner.run(NETWORKSETUP, &bypass_args)?;
    Ok(())
}

fn endpoint_status_to_snapshot(status: ProxyEndpointStatus) -> ProxyEndpointSnapshot {
    ProxyEndpointSnapshot {
        enabled: status.enabled,
        host: status.host,
        port: status.port,
    }
}

pub fn parse_proxy_output(output: &str) -> ProxyEndpointStatus {
    let mut enabled = false;
    let mut host = None;
    let mut port = None;

    for line in output.lines() {
        let line = line.trim();
        if let Some(value) = line.strip_prefix("Enabled:") {
            let value = value.trim();
            enabled = value.eq_ignore_ascii_case("yes") || value == "1";
        } else if let Some(value) = line.strip_prefix("Server:") {
            let value = value.trim();
            if !value.is_empty() {
                host = Some(value.to_string());
            }
        } else if let Some(value) = line.strip_prefix("Port:") {
            if let Ok(parsed) = value.trim().parse::<u16>() {
                port = Some(parsed);
            }
        }
    }

    ProxyEndpointStatus {
        enabled,
        host,
        port,
    }
}

pub fn parse_bypass_domains(output: &str) -> Vec<String> {
    output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .filter(|line| !line.starts_with("There aren't"))
        .filter(|line| !line.eq_ignore_ascii_case("Bypass domains:"))
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::TEST_PORT;
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::model::snapshot::ProxyEndpointSnapshot;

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
    fn parse_get_webproxy_output() {
        let output = &format!(
            "Enabled: Yes\nServer: 127.0.0.1\nPort: {TEST_PORT}\nAuthenticated Proxy Enabled: 0\n"
        );
        let status = parse_proxy_output(output);
        assert!(status.enabled);
        assert_eq!(status.host.as_deref(), Some("127.0.0.1"));
        assert_eq!(status.port, Some(TEST_PORT));
    }

    #[test]
    fn parse_get_webproxy_disabled() {
        let output = "Enabled: No\nServer: 127.0.0.1\nPort: 8080\n";
        let status = parse_proxy_output(output);
        assert!(!status.enabled);
        assert_eq!(status.host.as_deref(), Some("127.0.0.1"));
        assert_eq!(status.port, Some(8080));
    }

    #[test]
    fn parse_bypass_domains_output() {
        let output = "Bypass domains:\nlocalhost\n127.0.0.1\n*.local\n";
        assert_eq!(
            parse_bypass_domains(output),
            vec![
                "localhost".to_string(),
                "127.0.0.1".to_string(),
                "*.local".to_string(),
            ]
        );
    }

    #[test]
    fn parse_bypass_domains_empty_message() {
        let output = "There aren't any bypass domains set on Wi-Fi.\n";
        assert!(parse_bypass_domains(output).is_empty());
    }

    #[test]
    fn set_proxies_calls_expected_networksetup_args() {
        let runner = Arc::new(MockRunner::new(vec![
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
        ]));
        let networksetup = NetworkSetup::new(runner.as_ref());

        networksetup
            .set_proxies(
                "Wi-Fi",
                "127.0.0.1",
                TEST_PORT,
                &["localhost".to_string(), "127.0.0.1".to_string()],
            )
            .unwrap();

        let calls = runner.calls();
        assert_eq!(calls.len(), 7);
        assert_eq!(
            calls[0],
            (
                NETWORKSETUP.to_string(),
                vec![
                    "-setwebproxy".to_string(),
                    "Wi-Fi".to_string(),
                    "127.0.0.1".to_string(),
                    TEST_PORT.to_string(),
                ]
            )
        );
        assert_eq!(
            calls[3],
            (
                NETWORKSETUP.to_string(),
                vec![
                    "-setproxybypassdomains".to_string(),
                    "Wi-Fi".to_string(),
                    "localhost".to_string(),
                    "127.0.0.1".to_string(),
                ]
            )
        );
        assert_eq!(
            calls[4],
            (
                NETWORKSETUP.to_string(),
                vec![
                    "-setwebproxystate".to_string(),
                    "Wi-Fi".to_string(),
                    "on".to_string(),
                ]
            )
        );
    }

    #[test]
    fn set_proxies_clears_empty_bypass_domains_with_empty_sentinel() {
        let runner = Arc::new(MockRunner::new(vec![
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
        ]));
        let networksetup = NetworkSetup::new(runner.as_ref());

        networksetup
            .set_proxies("Wi-Fi", "127.0.0.1", TEST_PORT, &[])
            .unwrap();

        let calls = runner.calls();
        assert_eq!(
            calls[3],
            (
                NETWORKSETUP.to_string(),
                vec![
                    "-setproxybypassdomains".to_string(),
                    "Wi-Fi".to_string(),
                    "Empty".to_string(),
                ]
            )
        );
    }

    #[test]
    fn disable_proxies_is_idempotent_when_already_disabled() {
        let runner = Arc::new(MockRunner::new(vec![
            Err(OsProxyError::OperationFailed("already off".into())),
            Err(OsProxyError::OperationFailed("already off".into())),
            Err(OsProxyError::OperationFailed("already off".into())),
        ]));
        let networksetup = NetworkSetup::new(runner.as_ref());

        networksetup.disable_proxies("Wi-Fi");

        assert_eq!(runner.calls().len(), 3);
    }

    #[test]
    fn capture_service_snapshot_reads_all_proxy_layers() {
        let runner = Arc::new(MockRunner::new(vec![
            Ok(format!(
                "Enabled: Yes\nServer: 127.0.0.1\nPort: {TEST_PORT}\n"
            )),
            Ok(format!(
                "Enabled: Yes\nServer: 127.0.0.1\nPort: {TEST_PORT}\n"
            )),
            Ok(format!(
                "Enabled: No\nServer: 127.0.0.1\nPort: {TEST_PORT}\n"
            )),
            Ok("localhost\n127.0.0.1\n".into()),
        ]));
        let networksetup = NetworkSetup::new(runner.as_ref());

        let snapshot = networksetup.capture_service_snapshot("Wi-Fi").unwrap();
        assert_eq!(snapshot.name, "Wi-Fi");
        assert!(snapshot.http.enabled);
        assert!(snapshot.https.enabled);
        assert!(!snapshot.socks.enabled);
        assert_eq!(
            snapshot.bypass,
            vec!["localhost".to_string(), "127.0.0.1".to_string()]
        );
    }

    #[test]
    fn restore_service_applies_saved_endpoint_state() {
        let runner = Arc::new(MockRunner::new(vec![
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
            Ok(String::new()),
        ]));
        let networksetup = NetworkSetup::new(runner.as_ref());

        networksetup
            .restore_service(&ManagedServiceSnapshot {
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
            })
            .unwrap();

        let calls = runner.calls();
        assert_eq!(
            calls[0].1,
            vec![
                "-setwebproxy".to_string(),
                "Wi-Fi".to_string(),
                "127.0.0.1".to_string(),
                "8080".to_string(),
            ]
        );
        assert_eq!(
            calls[1].1,
            vec![
                "-setwebproxystate".to_string(),
                "Wi-Fi".to_string(),
                "on".to_string(),
            ]
        );
        assert_eq!(
            calls[4].1,
            vec![
                "-setproxybypassdomains".to_string(),
                "Wi-Fi".to_string(),
                "localhost".to_string(),
            ]
        );
    }
}
