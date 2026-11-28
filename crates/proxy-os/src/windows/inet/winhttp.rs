use crate::error::OsProxyError;
use crate::model::adapter::{ProxyEndpointStatus, ProxyLayerStatus};
use crate::model::snapshot::WinHttpSnapshot;

use super::super::command::CommandRunner;
use super::wininet::{format_bypass, parse_host_port};

pub fn show_proxy(runner: &dyn CommandRunner) -> Result<WinHttpSnapshot, OsProxyError> {
    let output = runner.run("netsh", &["winhttp", "show", "proxy"])?;
    Ok(parse_show_proxy_output(&output))
}

pub fn set_proxy(
    runner: &dyn CommandRunner,
    host: &str,
    port: u16,
    bypass: &[String],
) -> Result<(), OsProxyError> {
    let bypass = format_bypass(bypass);
    runner.run(
        "netsh",
        &[
            "winhttp",
            "set",
            "proxy",
            &format!("{host}:{port}"),
            &bypass,
        ],
    )?;
    Ok(())
}

pub fn reset_proxy(runner: &dyn CommandRunner) -> Result<(), OsProxyError> {
    runner.run("netsh", &["winhttp", "reset", "proxy"])?;
    Ok(())
}

pub fn restore(runner: &dyn CommandRunner, snapshot: &WinHttpSnapshot) -> Result<(), OsProxyError> {
    match snapshot.proxy.as_deref() {
        Some(proxy) => {
            let (host, port) = split_host_port(proxy).ok_or_else(|| {
                OsProxyError::RestoreFailed(format!("invalid WinHTTP proxy server: {proxy}"))
            })?;
            let bypass = parse_bypass_entries(&snapshot.bypass);
            set_proxy(runner, host, port, &bypass)
        }
        None => reset_proxy(runner),
    }
}

pub fn layer_status_from_snapshot(snapshot: &WinHttpSnapshot) -> ProxyLayerStatus {
    let endpoint = snapshot
        .proxy
        .as_deref()
        .map(parse_host_port)
        .unwrap_or_else(ProxyEndpointStatus::disabled);

    ProxyLayerStatus {
        enabled: endpoint.enabled,
        http: endpoint.clone(),
        https: endpoint.clone(),
        socks: endpoint,
    }
}

pub fn parse_show_proxy_output(output: &str) -> WinHttpSnapshot {
    let mut proxy = None;
    let mut bypass = String::new();
    let mut saw_direct_access = false;

    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.contains("Direct access (no proxy server)") {
            saw_direct_access = true;
        }
        if let Some(value) = value_after_label(trimmed, "Proxy Server(s)") {
            proxy = Some(value);
        }
        if let Some(value) = value_after_label(trimmed, "Bypass List") {
            bypass = value;
        }
    }

    if proxy.is_none() && saw_direct_access {
        WinHttpSnapshot {
            proxy: None,
            bypass: String::new(),
        }
    } else {
        WinHttpSnapshot { proxy, bypass }
    }
}

fn value_after_label(line: &str, label: &str) -> Option<String> {
    let rest = line.strip_prefix(label)?;
    let value = rest.trim().strip_prefix(':').unwrap_or(rest).trim();
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

fn split_host_port(proxy: &str) -> Option<(&str, u16)> {
    let (host, port_str) = proxy.rsplit_once(':')?;
    let port = port_str.parse().ok()?;
    Some((host, port))
}

fn parse_bypass_entries(bypass: &str) -> Vec<String> {
    if bypass.trim().is_empty() {
        return Vec::new();
    }

    bypass
        .split(';')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(ToString::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::TEST_PORT;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use super::*;
    use crate::error::OsProxyError;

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
    fn parse_show_proxy_output_with_proxy_server() {
        let output = format!(
            "\
Current WinHTTP proxy settings:

    Proxy Server(s) :  127.0.0.1:{TEST_PORT}
    Bypass List     :  <local>;localhost
"
        );
        let snapshot = parse_show_proxy_output(&output);
        assert_eq!(
            snapshot.proxy.as_deref(),
            Some(format!("127.0.0.1:{TEST_PORT}").as_str())
        );
        assert_eq!(snapshot.bypass, "<local>;localhost");
    }

    #[test]
    fn parse_show_proxy_output_direct_access() {
        let output = "\
Current WinHTTP proxy settings:

    Direct access (no proxy server).
";
        let snapshot = parse_show_proxy_output(output);
        assert!(snapshot.proxy.is_none());
        assert!(snapshot.bypass.is_empty());
    }

    #[test]
    fn set_proxy_invokes_netsh_with_bypass() {
        let runner = MockRunner::new(vec![Ok(String::new())]);
        set_proxy(&runner, "127.0.0.1", TEST_PORT, &["localhost".to_string()]).unwrap();

        assert_eq!(
            runner.calls(),
            vec![(
                "netsh".to_string(),
                vec![
                    "winhttp".to_string(),
                    "set".to_string(),
                    "proxy".to_string(),
                    format!("127.0.0.1:{TEST_PORT}"),
                    "<local>;localhost".to_string(),
                ]
            )]
        );
    }

    #[test]
    fn restore_resets_when_snapshot_has_no_proxy() {
        let runner = MockRunner::new(vec![Ok(String::new())]);
        restore(
            &runner,
            &WinHttpSnapshot {
                proxy: None,
                bypass: String::new(),
            },
        )
        .unwrap();

        assert_eq!(
            runner.calls(),
            vec![(
                "netsh".to_string(),
                vec![
                    "winhttp".to_string(),
                    "reset".to_string(),
                    "proxy".to_string()
                ]
            )]
        );
    }

    #[test]
    fn restore_sets_proxy_from_snapshot() {
        let runner = MockRunner::new(vec![Ok(String::new())]);
        restore(
            &runner,
            &WinHttpSnapshot {
                proxy: Some("10.0.0.1:8080".to_string()),
                bypass: "<local>;corp.local".to_string(),
            },
        )
        .unwrap();

        assert_eq!(
            runner.calls(),
            vec![(
                "netsh".to_string(),
                vec![
                    "winhttp".to_string(),
                    "set".to_string(),
                    "proxy".to_string(),
                    "10.0.0.1:8080".to_string(),
                    "<local>;corp.local".to_string(),
                ]
            )]
        );
    }
}
