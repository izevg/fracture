#[cfg(target_os = "linux")]
#[doc(hidden)]
pub mod desktop;
#[cfg(not(target_os = "linux"))]
mod desktop {
    use crate::{actor::ServiceHandle, state::InnerState};

    #[derive(Default)]
    pub struct DesktopSessions(());
    impl DesktopSessions {
        pub fn install(&self, _state: &mut InnerState, _dns_backend: proxy_os::TunnelDnsBackend) {}

        pub async fn serve(
            &self,
            listener: &proxy_ipc::PlatformListener,
            handle: ServiceHandle,
        ) -> Result<(), proxy_ipc::IpcError> {
            proxy_ipc::accept_connections_streaming(listener, move |cmd, peer, sink| {
                let handle = handle.clone();
                async move {
                    crate::ipc::handler::handle_command_streaming(handle, cmd, &peer, Some(sink))
                        .await
                }
            })
            .await
        }
    }
}

pub mod engine;
pub mod hygiene;
pub mod relay;
pub mod supervisor;
pub mod xray_resolver;

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use proxy_core::AppConfig;
use tracing::{error, info, warn};

use crate::actor;
use crate::config::migration;
use crate::config::store;
use crate::state::InnerState;
use crate::strategy::{self, StrategyEnv, StrategySet};
use crate::telemetry::sampler;

/// Longest the exit guard waits for a stuck OS call before restoring anyway.
const GUARD_GATE_WAIT: Duration = Duration::from_secs(5);

/// Last-resort OS proxy restore if the actor never acknowledged shutdown.
struct RestoreOnExit {
    strategies: StrategySet,
    env: StrategyEnv,
    done: Arc<AtomicBool>,
}

impl Drop for RestoreOnExit {
    fn drop(&mut self) {
        if self.done.load(Ordering::SeqCst) {
            return;
        }
        warn!("actor did not acknowledge shutdown; restoring OS proxy from snapshot");
        // Refuse new enables first, then wait (bounded) for any in-flight OS call.
        for strategy in self.strategies.both() {
            strategy.begin_shutdown();
        }
        if let Err(error) =
            strategy::restore_all_blocking(&self.strategies, &self.env, Some(GUARD_GATE_WAIT))
        {
            error!(error = %error, "exit restore failed");
        }
    }
}

async fn wait_for_shutdown_signal() {
    #[cfg(unix)]
    {
        let mut sigterm =
            match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
                Ok(signal) => signal,
                Err(error) => {
                    warn!(error = %error, "failed to listen for SIGTERM");
                    let _ = tokio::signal::ctrl_c().await;
                    return;
                }
            };
        let mut sigint =
            match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt()) {
                Ok(signal) => signal,
                Err(error) => {
                    warn!(error = %error, "failed to listen for SIGINT");
                    let _ = tokio::signal::ctrl_c().await;
                    return;
                }
            };
        tokio::select! {
            _ = sigterm.recv() => {}
            _ = sigint.recv() => {}
            _ = tokio::signal::ctrl_c() => {}
        }
    }

    #[cfg(not(unix))]
    {
        if tokio::signal::ctrl_c().await.is_err() {
            warn!("failed to listen for Ctrl+C");
        }
    }
}

pub async fn run_daemon() -> Result<(), Box<dyn std::error::Error>> {
    run_daemon_with_shutdown(wait_for_shutdown_signal()).await
}

pub async fn run_daemon_with_shutdown(
    shutdown: impl Future<Output = ()> + Send,
) -> Result<(), Box<dyn std::error::Error>> {
    info!("Fracture Service starting");

    let dns_backend = match crate::state::resolve_tunnel_dns_backend() {
        Ok(backend) => backend,
        Err(error) => {
            error!(error = %error, "refusing to start");
            return Err(error.into());
        }
    };

    let config_path = migration::resolve_config_path();
    if let Err(error) = migration::run_startup_migrations(&config_path) {
        warn!(error = %error, "legacy layout migration skipped or partial");
    }
    if let Err(error) = migration::ensure_production_layout() {
        warn!(error = %error, "production layout preparation skipped or partial");
    }
    if let Err(error) = migration::seed_default_config_if_missing(&config_path) {
        warn!(error = %error, path = %config_path.display(), "default config seed skipped");
    }
    let (config, migrated) = match store::load_with_migration(&config_path) {
        Ok((config, migrated)) => {
            info!(path = %config_path.display(), "loaded configuration from disk");
            (config, migrated)
        }
        Err(error) => {
            warn!(
                path = %config_path.display(),
                error = %error,
                "config missing or invalid; using defaults"
            );
            (AppConfig::default(), false)
        }
    };

    info!(
        local_port = config.local_port,
        managed_services = ?config.managed_network_services,
        manage_winhttp = config.manage_winhttp,
        "service configuration ready"
    );

    // `InnerState::new` probes `xray version` (blocking process spawn).
    let mut inner = tokio::task::spawn_blocking(move || {
        InnerState::with_dns_backend(config, config_path, dns_backend)
    })
    .await?;
    if migrated {
        // The legacy source is gone: drop its cached links and persist the migrated form once.
        crate::subscription::cache::clear(&mut inner);
        if let Err(error) = store::save(&inner.config_path, &inner.config) {
            warn!(error = %error, "failed to persist migrated configuration");
        }
    }
    info!(state_dir = %inner.state_dir.display(), "proxy state directory ready");
    sampler::configure_persistence(&inner.state_dir);

    let desktop = desktop::DesktopSessions::default();
    desktop.install(&mut inner, dns_backend);
    let strategies = inner.strategies().clone();
    let env = inner.strategy_env();
    let handle = actor::spawn(inner).await;
    let _restore_guard = RestoreOnExit {
        strategies,
        env,
        done: handle.shutdown_done_flag(),
    };
    let listener = proxy_ipc::bind_ipc_listener().await?;
    info!(endpoint = %proxy_ipc::paths::ipc_endpoint(), "IPC listening");

    tokio::select! {
        result = desktop.serve(&listener, handle.clone()) => {
            if let Err(err) = result {
                error!(error = %err, "IPC server exited with error");
            }
            info!("IPC server stopped, shutting down actor");
            handle.shutdown().await;
        }
        () = shutdown => {
            info!("shutdown signal received, stopping actor");
            handle.shutdown().await;
        }
    }

    Ok(())
}
