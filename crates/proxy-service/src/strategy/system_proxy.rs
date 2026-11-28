//! Mode `proxy`: OS HTTP/HTTPS/SOCKS settings pointed at the local mixed inbound.
//! A thin wrapper over [`crate::ops::connection`]; behavior is unchanged.

use std::time::Duration;

use proxy_core::state::status::TunnelStatus;
use proxy_core::{ConnectionMode, ProxyError};

use crate::error::os_proxy_error;
use crate::ops::connection::{self, EnableError};
use crate::state::SharedAdapter;

use super::{
    ConnectError, ConnectProgress, ConnectionStrategy, ReconcileError, Reconciled, StrategyEnv,
    XrayRuntime,
};

pub struct SystemProxy {
    holder: SharedAdapter,
}

impl SystemProxy {
    pub fn new(holder: SharedAdapter) -> Self {
        Self { holder }
    }
}

impl ConnectionStrategy for SystemProxy {
    fn mode(&self) -> ConnectionMode {
        ConnectionMode::Proxy
    }

    fn prepare(&self, _env: &StrategyEnv, _links: &[String]) -> Result<XrayRuntime, ProxyError> {
        Ok(XrayRuntime::default())
    }

    fn connect(&self, env: &StrategyEnv) -> Result<ConnectProgress, ConnectError> {
        connection::enable_blocking(
            &self.holder,
            &env.proxy_snapshot_path(),
            proxy_core::consts::net::LOOPBACK_HOST,
            env.local_port,
            &env.proxy_bypass,
        )
        .map(|()| ConnectProgress::Ready)
        .map_err(|error| match error {
            EnableError::Cancelled => ConnectError::Cancelled,
            EnableError::Os(error) => ConnectError::Failed(os_proxy_error(error)),
        })
    }

    fn disconnect(&self, env: &StrategyEnv, wait: Option<Duration>) -> Result<(), ProxyError> {
        connection::restore_blocking(
            &self.holder,
            &env.proxy_snapshot_path(),
            env.local_port,
            wait,
        )
        .map_err(os_proxy_error)
    }

    fn reconcile_on_startup(&self, env: &StrategyEnv) -> Result<Reconciled, ReconcileError> {
        let path = env.proxy_snapshot_path();
        if !path.exists() {
            // No snapshot (lost, other state dir, never written): a crashed run may
            // still have left the OS pointed at our dead inbound.
            return match connection::clear_orphan_blocking(&self.holder, env.local_port) {
                Ok(true) => Ok(Reconciled::Restored),
                Ok(false) => Ok(Reconciled::Clean),
                Err(error) => Err(ReconcileError {
                    quarantined: false,
                    error: os_proxy_error(error),
                }),
            };
        }
        match self.disconnect(env, None) {
            Ok(()) => {
                connection::clear_startup_restore_attempts(&path);
                Ok(Reconciled::Restored)
            }
            Err(error) => Err(ReconcileError {
                quarantined: connection::note_startup_restore_failure(&path),
                error,
            }),
        }
    }

    fn status(&self) -> Option<TunnelStatus> {
        None
    }

    fn begin_shutdown(&self) {
        self.holder.begin_shutdown();
    }
}
