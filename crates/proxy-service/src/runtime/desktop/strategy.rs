use std::num::NonZeroU16;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use proxy_core::state::desktop_proxy::DesktopProxyCommand;
use proxy_core::state::status::TunnelStatus;
use proxy_core::{ConnectionMode, IpcErrorKind, ProxyError};
use proxy_ipc::PeerIdentity;
use tokio::sync::watch;

use crate::strategy::{
    ConnectError, ConnectProgress, ConnectionStrategy, ReconcileError, Reconciled, StrategyEnv,
    XrayRuntime,
};

use super::{session_lost, DesktopSessions, Session};

pub(super) struct LinuxProxy {
    sessions: DesktopSessions,
    selected: Mutex<Option<Arc<Session>>>,
    shutting_down: AtomicBool,
}

impl LinuxProxy {
    pub(super) fn new(sessions: DesktopSessions) -> Self {
        Self {
            sessions,
            selected: Mutex::new(None),
            shutting_down: AtomicBool::new(false),
        }
    }

    fn selected(&self) -> Option<Arc<Session>> {
        self.selected.lock().ok()?.clone()
    }

    fn available_session(&self, peer: &PeerIdentity) -> Result<Arc<Session>, ProxyError> {
        let candidate = self.sessions.for_peer(peer).ok_or_else(|| {
            ProxyError::new(
                IpcErrorKind::Unsupported,
                "linux.proxy_session_unavailable",
                "No supported desktop proxy session is available for this user",
            )
        })?;
        if self
            .selected()
            .is_some_and(|previous| !Arc::ptr_eq(&previous, &candidate))
        {
            return Err(ProxyError::new(
                IpcErrorKind::Unauthorized,
                "linux.proxy_session_owned",
                "A different desktop session owns this proxy connection",
            ));
        }
        Ok(candidate)
    }
}

impl ConnectionStrategy for LinuxProxy {
    fn mode(&self) -> ConnectionMode {
        ConnectionMode::Proxy
    }

    fn requires_desktop_session(&self) -> bool {
        true
    }

    fn check_peer(&self, peer: &PeerIdentity) -> Result<(), ProxyError> {
        self.available_session(peer).map(|_| ())
    }

    fn bind_peer(&self, peer: &PeerIdentity) -> Result<(), ProxyError> {
        let candidate = self.available_session(peer)?;
        *self.selected.lock().map_err(|_| session_lost())? = Some(candidate);
        Ok(())
    }

    fn detached_signal(&self) -> Option<watch::Receiver<bool>> {
        Some(self.selected()?.closed.subscribe())
    }

    fn prepare(&self, _env: &StrategyEnv, _links: &[String]) -> Result<XrayRuntime, ProxyError> {
        if self.selected().is_none_or(|session| session.is_closed()) {
            return Err(session_lost());
        }
        Ok(XrayRuntime::default())
    }

    fn connect(&self, env: &StrategyEnv) -> Result<ConnectProgress, ConnectError> {
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err(ConnectError::Cancelled);
        }
        let session = self
            .selected()
            .ok_or_else(|| ConnectError::Failed(session_lost()))?;
        let port = NonZeroU16::new(env.local_port).ok_or_else(|| {
            ConnectError::Failed(ProxyError::new(
                IpcErrorKind::InvalidInput,
                "linux.proxy_port_invalid",
                "The proxy listener port is invalid",
            ))
        })?;
        // Repeated Connect and config-driven engine restart both update the settings.
        // Restore first so a second apply cannot replace the original journal.
        session
            .request(DesktopProxyCommand::Restore)
            .map_err(ConnectError::Failed)?;
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err(ConnectError::Cancelled);
        }
        session
            .request(DesktopProxyCommand::Apply {
                port,
                bypass: env.proxy_bypass.clone(),
            })
            .map_err(ConnectError::Failed)?;
        Ok(ConnectProgress::Ready)
    }

    fn disconnect(&self, _env: &StrategyEnv, _wait: Option<Duration>) -> Result<(), ProxyError> {
        self.selected().map_or(Ok(()), |session| {
            session.request(DesktopProxyCommand::Restore)
        })
    }

    fn reconcile_on_startup(&self, _env: &StrategyEnv) -> Result<Reconciled, ReconcileError> {
        // The unprivileged process reconciles its journal before registering.
        Ok(Reconciled::Clean)
    }

    fn status(&self) -> Option<TunnelStatus> {
        None
    }

    fn end_session(&self) {
        if let Ok(mut slot) = self.selected.lock() {
            slot.take();
        }
    }

    fn begin_shutdown(&self) {
        self.shutting_down.store(true, Ordering::SeqCst);
    }
}
