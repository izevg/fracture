use proxy_service::telemetry::log_buffer;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Must run before any init: a probe (`--version`) never starts the daemon.
    if matches!(std::env::args().nth(1).as_deref(), Some("--version" | "-V")) {
        println!("{}", version_line());
        return Ok(());
    }

    log_buffer::init_tracing_subscriber();

    #[cfg(windows)]
    if std::env::args().nth(1).as_deref() == Some("--service") {
        return proxy_service::platform::windows_service::run_as_windows_service()
            .map_err(|error| -> Box<dyn std::error::Error> { Box::new(error) });
    }

    tracing::info!("starting Fracture Service in console mode");
    proxy_service::runtime::run_daemon().await
}

fn version_line() -> String {
    proxy_core::build_info!().version_line("fracture-service")
}

#[cfg(test)]
mod tests {
    use super::version_line;

    #[test]
    fn version_line_has_version_and_sha() {
        let line = version_line();
        assert!(line.starts_with(concat!(
            "fracture-service ",
            env!("CARGO_PKG_VERSION"),
            " ("
        )));
        assert!(line.ends_with(')'));
    }
}
