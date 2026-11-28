mod strategy;

use std::collections::{hash_map::Entry, HashMap};
use std::sync::{mpsc as blocking, Arc, Mutex};
use std::time::Duration;

use proxy_core::state::desktop_proxy::{DesktopProxyCommand, DesktopProxyResult};
use proxy_core::{ConnectionMode, IpcCommand, IpcErrorKind, IpcResponse, ProxyError};
use proxy_ipc::desktop_proxy::{self, DesktopProxyServer, PendingDesktopProxy};
use proxy_ipc::{IpcError, PeerIdentity, PlatformListener};
use tokio::sync::{mpsc, watch};

use crate::actor::ServiceHandle;
use crate::state::InnerState;
use crate::strategy::default_strategy_factory;

const OPERATION_BUDGET: Duration = Duration::from_secs(5);

#[derive(Clone, Default)]
pub struct DesktopSessions(Arc<Mutex<HashMap<u32, Arc<Session>>>>);

impl DesktopSessions {
    /// Installs the Linux proxy strategy alongside the existing tunnel strategy.
    pub fn install(&self, state: &mut InnerState, dns_backend: proxy_os::TunnelDnsBackend) {
        let fallback = default_strategy_factory(dns_backend);
        let desktop = Arc::new(strategy::LinuxProxy::new(self.clone()));
        state.set_strategy_factory(Arc::new(move |holder, active| {
            let mut set = fallback(holder, active);
            set.proxy = desktop.clone();
            set
        }));
    }

    pub async fn serve(
        &self,
        listener: &PlatformListener,
        handle: ServiceHandle,
    ) -> Result<(), IpcError> {
        let sessions = self.clone();
        let registrations = self.clone();
        desktop_proxy::accept_connections(
            listener,
            move |cmd, peer, sink| {
                let sessions = sessions.clone();
                let handle = handle.clone();
                async move {
                    if cmd == IpcCommand::GetStatus {
                        let mut snapshot = handle.status();
                        if sessions.for_peer(&peer).is_none() {
                            snapshot
                                .supported_modes
                                .retain(|mode| *mode != ConnectionMode::Proxy);
                        }
                        return vec![IpcResponse::Status { snapshot }];
                    }
                    crate::ipc::handler::handle_command_streaming(handle, cmd, &peer, Some(sink))
                        .await
                }
            },
            move |pending| {
                let sessions = registrations.clone();
                async move { sessions.attach(pending).await }
            },
        )
        .await
    }

    fn for_peer(&self, peer: &PeerIdentity) -> Option<Arc<Session>> {
        if !peer.is_console_user {
            return None;
        }
        let uid = peer.uid_or_sid.parse().ok()?;
        self.0
            .lock()
            .ok()?
            .get(&uid)
            .filter(|session| !session.is_closed())
            .cloned()
    }

    async fn attach(&self, pending: PendingDesktopProxy) {
        let (requests, mut queue) = mpsc::channel(1);
        let (closed, mut close) = watch::channel(false);
        let session = Arc::new(Session {
            uid: pending.uid(),
            requests,
            closed,
        });
        if !self.claim(&session) {
            let _ = pending.reject().await;
            return;
        }
        if let Ok(connection) = pending.accept().await {
            run_connection(connection, &mut queue, &mut close).await;
        }
        session.closed.send_replace(true);
        if let Ok(mut sessions) = self.0.lock() {
            sessions.remove(&session.uid);
        }
    }

    fn claim(&self, session: &Arc<Session>) -> bool {
        let Ok(mut sessions) = self.0.lock() else {
            return false;
        };
        match sessions.entry(session.uid) {
            Entry::Occupied(_) => false,
            Entry::Vacant(slot) => {
                slot.insert(session.clone());
                true
            }
        }
    }
}

struct Session {
    uid: u32,
    requests: mpsc::Sender<Request>,
    closed: watch::Sender<bool>,
}

struct Request {
    command: DesktopProxyCommand,
    result: blocking::Sender<DesktopProxyResult>,
}

impl Session {
    fn is_closed(&self) -> bool {
        *self.closed.borrow()
    }

    fn request(&self, command: DesktopProxyCommand) -> Result<(), ProxyError> {
        let (result, reply) = blocking::channel();
        let queued = self.requests.try_send(Request { command, result }).is_ok();
        if queued {
            match reply.recv_timeout(OPERATION_BUDGET) {
                Ok(DesktopProxyResult::Applied | DesktopProxyResult::Restored) => return Ok(()),
                Ok(DesktopProxyResult::Failed) => {
                    return Err(ProxyError::new(
                        IpcErrorKind::OsAdapter,
                        "linux.proxy_settings_failed",
                        "Could not update desktop proxy settings",
                    ))
                }
                Err(_) => {}
            }
        }
        self.closed.send_replace(true);
        Err(session_lost())
    }
}

pub(crate) fn session_lost() -> ProxyError {
    ProxyError::new(
        IpcErrorKind::OsAdapter,
        "linux.proxy_session_lost",
        "The desktop proxy session closed",
    )
}

async fn run_connection(
    mut connection: DesktopProxyServer,
    queue: &mut mpsc::Receiver<Request>,
    close: &mut watch::Receiver<bool>,
) {
    loop {
        let request = tokio::select! {
            biased;
            _ = crate::subscription::fetch::wait_cancelled(close) => return,
            _ = connection.wait_for_disconnect() => return,
            request = queue.recv() => request,
        };
        let Some(request) = request else { return };
        let result = tokio::select! {
            biased;
            _ = crate::subscription::fetch::wait_cancelled(close) => return,
            result = connection.request(request.command) => result,
        };
        let Ok(result) = result else { return };
        let _ = request.result.send(result);
    }
}
