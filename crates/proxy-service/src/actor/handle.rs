//! Cloneable front to the actor mailbox and status cache.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use proxy_core::{IpcCommand, IpcErrorKind, IpcResponse, ProxyError, StatusSnapshot, VkAuthStatus};
use proxy_ipc::{PeerIdentity, ProgressSink};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use zeroize::Zeroizing;

use super::{ActorControl, ActorMsg};
use crate::state::InnerState;

const SHUTDOWN_BUDGET: Duration = Duration::from_secs(3);

/// Cloneable front to the actor mailbox and status cache.
#[derive(Clone)]
pub struct ServiceHandle {
    pub(super) tx: mpsc::Sender<ActorControl>,
    pub(super) status: watch::Receiver<StatusSnapshot>,
    pub(super) vk_auth_status: watch::Receiver<VkAuthStatus>,
    pub(super) vk_auth_token: watch::Receiver<Option<Zeroizing<String>>>,
    pub(super) xray_error_log_path: Arc<PathBuf>,
    pub(super) cancel: watch::Sender<bool>,
    /// Disconnect generation: bumped on every Disconnect; each queued Enable
    /// carries the value seen when it was sent.
    pub(super) abort: watch::Sender<u64>,
    pub(super) shutdown_done: Arc<AtomicBool>,
    pub(super) task: Arc<Mutex<Option<JoinHandle<()>>>>,
    pub(super) wakeups: Arc<AtomicU64>,
}

impl ServiceHandle {
    pub fn status(&self) -> StatusSnapshot {
        self.status.borrow().clone()
    }

    pub fn vk_auth_status(&self) -> VkAuthStatus {
        self.vk_auth_status.borrow().clone()
    }

    pub(crate) fn vk_auth_token(&self) -> Option<Zeroizing<String>> {
        self.vk_auth_token.borrow().clone()
    }

    /// Actor loop iterations so far; an idle actor must not advance this.
    #[doc(hidden)]
    pub fn wakeups(&self) -> u64 {
        self.wakeups.load(Ordering::Relaxed)
    }

    pub fn xray_error_log_path(&self) -> &PathBuf {
        &self.xray_error_log_path
    }

    pub fn shutdown_done_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.shutdown_done)
    }

    pub async fn call(&self, cmd: IpcCommand, peer: PeerIdentity) -> Vec<IpcResponse> {
        self.call_with_progress(cmd, peer, None).await
    }

    pub async fn call_with_progress(
        &self,
        cmd: IpcCommand,
        peer: PeerIdentity,
        progress: Option<ProgressSink>,
    ) -> Vec<IpcResponse> {
        // Wakes a carousel in flight before the command waits in the mailbox behind it.
        // The generation is read at send time (amend1 R6): an Enable queued behind a
        // busy actor is aborted by a Disconnect that arrives after it was sent.
        if matches!(cmd, IpcCommand::DisableProxy | IpcCommand::Disconnect) {
            self.abort.send_modify(|generation| *generation += 1);
        }
        let abort_gen = *self.abort.borrow();
        let (reply, rx) = oneshot::channel();
        if self
            .tx
            .send(ActorControl::Command(Box::new(ActorMsg {
                cmd,
                peer,
                reply,
                progress,
                abort_gen,
            })))
            .await
            .is_err()
        {
            return vec![IpcResponse::err(ProxyError::new(
                IpcErrorKind::Internal,
                "service.stopped",
                "Service actor is not running",
            ))];
        }
        rx.await.unwrap_or_else(|_| {
            vec![IpcResponse::err(ProxyError::new(
                IpcErrorKind::Internal,
                "service.stopped",
                "Service actor dropped the reply",
            ))]
        })
    }

    /// Cancels in-flight long ops, then asks the actor to restore the OS proxy.
    /// The whole exchange (send included) is bounded by [`SHUTDOWN_BUDGET`]; on
    /// timeout the actor task is aborted so it cannot race the exit guard.
    pub async fn shutdown(&self) {
        let _ = self.cancel.send(true);
        let (reply, rx) = oneshot::channel();
        let tx = self.tx.clone();
        let graceful = tokio::time::timeout(SHUTDOWN_BUDGET, async move {
            tx.send(ActorControl::Shutdown { reply }).await.ok()?;
            rx.await.ok()
        })
        .await;
        if matches!(graceful, Ok(Some(()))) {
            return;
        }
        let task = self.task.lock().ok().and_then(|mut slot| slot.take());
        if let Some(task) = task {
            task.abort();
            let _ = task.await;
        }
    }

    /// Raises the quality-collapse event as the actor's own poll would.
    #[cfg(any(test, feature = "test-hooks"))]
    #[doc(hidden)]
    pub async fn inject_quality_collapse(&self) {
        self.inject_collapse(false).await;
    }

    /// Same, with the re-probe cooldown treated as elapsed (cap tests).
    #[cfg(any(test, feature = "test-hooks"))]
    #[doc(hidden)]
    pub async fn inject_quality_collapse_after_cooldown(&self) {
        self.inject_collapse(true).await;
    }

    #[cfg(any(test, feature = "test-hooks"))]
    async fn inject_collapse(&self, cooldown_elapsed: bool) {
        let (done, done_rx) = oneshot::channel();
        let op = super::op::ActorOp::ConnectQualityCollapsed { cooldown_elapsed };
        if self
            .tx
            .send(ActorControl::Internal { op, done })
            .await
            .is_ok()
        {
            let _ = done_rx.await;
        }
    }

    pub async fn with_state<R, F>(&self, f: F) -> R
    where
        F: FnOnce(&mut InnerState) -> R + Send + 'static,
        R: Send + 'static,
    {
        let (result_tx, result_rx) = oneshot::channel();
        let (done_tx, done_rx) = oneshot::channel();
        let op = Box::new(move |state: &mut InnerState| {
            let _ = result_tx.send(f(state));
        });
        if self
            .tx
            .send(ActorControl::WithState { op, done: done_tx })
            .await
            .is_err()
        {
            panic!("service actor is not running");
        }
        let _ = done_rx.await;
        result_rx.await.expect("with_state result")
    }
}
