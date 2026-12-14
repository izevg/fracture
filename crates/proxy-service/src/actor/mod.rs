//! Single command actor: serialized mutations, watch-published status.

mod engine_ops;
mod handle;
mod op;

pub use handle::ServiceHandle;

#[cfg(test)]
type RelayResolverHook = Box<dyn FnOnce() -> Option<std::path::PathBuf> + Send>;

#[cfg(test)]
static TEST_RELAY_RESOLVER: Mutex<Option<RelayResolverHook>> = Mutex::new(None);

#[cfg(test)]
pub(crate) static TEST_RELAY_RESOLVER_LOCK: tokio::sync::Mutex<()> =
    tokio::sync::Mutex::const_new(());

#[cfg(test)]
pub(crate) struct TestRelayResolverGuard;

#[cfg(test)]
impl Drop for TestRelayResolverGuard {
    fn drop(&mut self) {
        *TEST_RELAY_RESOLVER
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = None;
    }
}

#[cfg(test)]
pub(crate) fn set_test_relay_resolver<F>(resolver: F) -> TestRelayResolverGuard
where
    F: FnOnce() -> Option<std::path::PathBuf> + Send + 'static,
{
    *TEST_RELAY_RESOLVER
        .lock()
        .unwrap_or_else(|p| p.into_inner()) = Some(Box::new(resolver));
    TestRelayResolverGuard
}

fn resolve_relay_executable_entry() -> Option<std::path::PathBuf> {
    #[cfg(test)]
    if let Some(resolver) = TEST_RELAY_RESOLVER
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .take()
    {
        return resolver();
    }
    engine_ops::relay_executable()
}

pub(crate) async fn desktop_relay_executable() -> Option<std::path::PathBuf> {
    tokio::task::spawn_blocking(resolve_relay_executable_entry)
        .await
        .ok()
        .flatten()
}

pub(crate) async fn relay_executable_available() -> bool {
    desktop_relay_executable().await.is_some()
}

use op::{ActorOp, ActorRequest};

use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use proxy_core::{
    apply_runtime_capability_gates, IpcCommand, IpcErrorKind, IpcResponse, ProxyError, ProxyStatus,
    StatusSnapshot, SubscriptionProgressPhase, VkAuthStatus,
};
use proxy_ipc::{PeerIdentity, ProgressSink};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::{interval, MissedTickBehavior};
use zeroize::Zeroizing;

use crate::ops::{config_ops, status::cached_proxy_status};
use crate::runtime::supervisor::{SupervisorConfig, XraySupervisor};
use crate::state::InnerState;
use crate::subscription::fetch::{cancelled_error, wait_cancelled};
use crate::subscription::Progress;
use crate::telemetry::metrics::refresh_active_outbound;

const LISTEN_POLL: Duration = Duration::from_millis(200);
const LISTEN_BUDGET: Duration = Duration::from_secs(5);

pub struct ActorMsg {
    pub cmd: IpcCommand,
    pub peer: PeerIdentity,
    pub reply: oneshot::Sender<Vec<IpcResponse>>,
    /// Live frames (subscription progress) streamed to the client before `reply`.
    pub progress: Option<ProgressSink>,
    /// Disconnect generation observed when the sender queued this message.
    pub abort_gen: u64,
}

/// Runs a (possibly slow, network-fetching) operation until it finishes or
/// shutdown cancels it. The single cancellation point for all such commands.
async fn cancellable<T>(
    mut cancel: watch::Receiver<bool>,
    operation: impl Future<Output = T>,
    on_cancel: impl FnOnce() -> T,
) -> T {
    tokio::select! {
        biased;
        _ = wait_cancelled(&mut cancel) => on_cancel(),
        output = operation => output,
    }
}

async fn desktop_detached(signal: Option<watch::Receiver<bool>>) {
    match signal {
        Some(mut receiver) => wait_cancelled(&mut receiver).await,
        None => std::future::pending().await,
    }
}

fn cancelled_responses() -> Vec<IpcResponse> {
    vec![IpcResponse::err(cancelled_error())]
}

enum ActorControl {
    Command(Box<ActorMsg>),
    Shutdown {
        reply: oneshot::Sender<()>,
    },
    WithState {
        op: Box<dyn FnOnce(&mut InnerState) + Send>,
        done: oneshot::Sender<()>,
    },
    /// Actor-internal event delivered through the mailbox (tests inject it).
    #[cfg(any(test, feature = "test-hooks"))]
    Internal {
        op: ActorOp,
        done: oneshot::Sender<()>,
    },
}

struct ServiceActor {
    state: InnerState,
    rx: mpsc::Receiver<ActorControl>,
    status_tx: watch::Sender<StatusSnapshot>,
    vk_auth: crate::relay_auth::VkAuthStore,
    vk_auth_status_tx: watch::Sender<VkAuthStatus>,
    vk_auth_token_tx: watch::Sender<Option<Zeroizing<String>>>,
    supervisor: XraySupervisor,
    listening: bool,
    active_outbound: Option<String>,
    cached_proxy: ProxyStatus,
    enable_started_at: Option<Instant>,
    enable_reply: Option<oneshot::Sender<Vec<IpcResponse>>>,
    restart_at: Option<Instant>,
    /// Consecutive failed inbound probes while connected.
    health_misses: u8,
    /// Carousel counters, timers and the parked warning (see `engine_ops::carousel`).
    carousel: crate::connect::CarouselState,
    /// The next Ready follows an engine-only restart: the OS side is still applied.
    engine_swap: bool,
    relay: Option<engine_ops::RelaySession>,
    allow_relay_fallback: bool,
    preferred_binding_id: Option<String>,
    /// Bumped by the handle on every Disconnect; aborts a carousel in flight.
    abort_rx: watch::Receiver<u64>,
    /// Disconnect generation this connect/re-probe belongs to; a later bump aborts it.
    connect_gen: u64,
    exit_rx: watch::Receiver<Option<Option<i32>>>,
    cancel_rx: watch::Receiver<bool>,
    shutdown_done: Arc<AtomicBool>,
    wakeups: Arc<AtomicU64>,
}

impl ServiceActor {
    #[cfg(test)]
    pub(in crate::actor) fn new_test_actor(
        state: InnerState,
    ) -> (Self, watch::Sender<u64>, watch::Sender<bool>) {
        let (_tx, rx) = mpsc::channel(4);
        let (status_tx, _status_rx) = watch::channel(StatusSnapshot::default());
        let vk_auth = crate::relay_auth::VkAuthStore::load_from_state_dir(&state.state_dir);
        let (vk_auth_status_tx, _) = watch::channel(vk_auth.status());
        let (vk_auth_token_tx, _) = watch::channel(vk_auth.access_token());
        let exit_rx = state.xray_engine.subscribe_exit();
        let (cancel_tx, cancel_rx) = watch::channel(false);
        let (abort_tx, abort_rx) = watch::channel(0u64);
        let actor = Self {
            cached_proxy: cached_proxy_status(&state),
            state,
            rx,
            status_tx,
            vk_auth,
            vk_auth_status_tx,
            vk_auth_token_tx,
            supervisor: XraySupervisor::new(SupervisorConfig::default()),
            listening: false,
            active_outbound: None,
            enable_started_at: None,
            enable_reply: None,
            restart_at: None,
            health_misses: 0,
            carousel: crate::connect::CarouselState::default(),
            engine_swap: false,
            relay: None,
            allow_relay_fallback: true,
            preferred_binding_id: None,
            abort_rx,
            connect_gen: 0,
            exit_rx,
            cancel_rx,
            shutdown_done: Arc::new(AtomicBool::new(false)),
            wakeups: Arc::new(AtomicU64::new(0)),
        };
        (actor, abort_tx, cancel_tx)
    }

    async fn run(mut self) {
        self.reconcile_startup().await;
        let _ = crate::subscription::cache::cached_links(&mut self.state).await;
        self.active_outbound = refresh_active_outbound(
            &self.state.xray_config_path,
            self.state.config.selected_profile_tag.as_deref(),
        );
        self.publish();

        let mut listen_ticks = interval(LISTEN_POLL);
        listen_ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut physical_ticks = interval(self.supervisor.config.physical_poll);
        physical_ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut health_ticks = interval(self.supervisor.config.health_poll);
        health_ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);

        loop {
            self.wakeups.fetch_add(1, Ordering::Relaxed);
            self.supervisor.maybe_stabilize();
            let wait_restart = self
                .restart_at
                .map(|at| at.saturating_duration_since(Instant::now()));

            let desktop_signal = self.state.strategy().detached_signal();
            tokio::select! {
                biased;
                _ = desktop_detached(desktop_signal) => {
                    let _ = self.disable().await;
                    self.end_session();
                    self.state.proxy_enabled = false;
                    self.state.last_error = Some(ProxyError::new(
                        IpcErrorKind::OsAdapter,
                        "linux.proxy_session_lost",
                        "The desktop proxy session closed",
                    ));
                    self.cached_proxy = cached_proxy_status(&self.state);
                    self.publish();
                }
                msg = self.rx.recv() => {
                    match msg {
                        Some(ActorControl::Command(msg)) => self.on_command(*msg).await,
                        Some(ActorControl::Shutdown { reply }) => {
                            self.perform_shutdown().await;
                            let _ = reply.send(());
                            break;
                        }
                        Some(ActorControl::WithState { op, done }) => {
                            op(&mut self.state);
                            self.sync_exit_watch();
                            self.publish();
                            let _ = done.send(());
                        }
                        #[cfg(any(test, feature = "test-hooks"))]
                        Some(ActorControl::Internal { op, done }) => {
                            let progress = Progress::new(None);
                            self.dispatch(op, &progress, &PeerIdentity::privileged_test()).await;
                            self.sync_exit_watch();
                            self.publish();
                            let _ = done.send(());
                        }
                        None => {
                            self.perform_shutdown().await;
                            break;
                        }
                    }
                }
                changed = self.exit_rx.changed(), if self.exit_watch_armed() => {
                    if changed.is_err() {
                        // Sender gone without a recorded exit: the watch task ended.
                        self.state.xray_engine.drop_child_watch();
                        self.sync_exit_watch();
                        self.on_child_exit(None).await;
                        continue;
                    }
                    let code = *self.exit_rx.borrow();
                    if let Some(code) = code {
                        self.on_child_exit(code).await;
                    }
                }
                error = engine_ops::RelaySession::wait_for_loss(self.relay.as_mut()) => {
                    self.on_relay_loss(error).await;
                }
                _ = listen_ticks.tick(), if self.enable_reply.is_some()
                    || matches!(self.supervisor.state, crate::runtime::supervisor::EngineState::Starting) => {
                    self.poll_listen().await;
                }
                _ = health_ticks.tick(), if self.health_poll_armed() => {
                    self.poll_inbound_health().await;
                }
                _ = physical_ticks.tick(), if self.physical_poll_armed() => {
                    self.poll_physical_route().await;
                }
                _ = sleep_opt(wait_restart), if self.restart_at.is_some() => {
                    self.restart_at = None;
                    self.run_scheduled_restart().await;
                }
            }
        }
    }

    fn sync_exit_watch(&mut self) {
        self.exit_rx = self.state.xray_engine.subscribe_exit();
    }

    /// Arm while a child watch exists (running or exited-but-not-reaped).
    /// Idle/closed senders must not be polled: `changed()` is then immediately
    /// `Err` and a biased select busy-loops (63a5133).
    fn exit_watch_armed(&self) -> bool {
        self.state.xray_engine.has_child_watch()
    }

    async fn on_command(&mut self, msg: ActorMsg) {
        let ActorMsg {
            cmd,
            peer,
            reply,
            progress,
            abort_gen,
        } = msg;
        let request = match ActorRequest::try_from(cmd) {
            Ok(request) => request,
            Err(_) => {
                let _ = reply.send(vec![IpcResponse::err(ProxyError::new(
                    IpcErrorKind::Internal,
                    "service.internal",
                    "Command must be handled outside the actor mutation path",
                ))]);
                return;
            }
        };
        let op = match request {
            ActorRequest::Enable {
                mode,
                allow_relay_fallback,
                preferred_binding_id,
            } => {
                self.start_enable(
                    mode,
                    allow_relay_fallback,
                    preferred_binding_id,
                    abort_gen,
                    reply,
                    &peer,
                )
                .await;
                return;
            }
            ActorRequest::Op(op) => op,
        };
        let progress = Progress::new(progress);
        let subscription_op = matches!(
            op,
            ActorOp::InstallSubscription { .. }
                | ActorOp::UpdateSubscription
                | ActorOp::SelectProfile { .. }
        );
        let streams_done = matches!(
            op,
            ActorOp::InstallSubscription { .. } | ActorOp::UpdateSubscription
        );
        let mut responses = self.dispatch(op, &progress, &peer).await;
        let restart_failure = self.apply_pending_restart(&mut responses).await;
        self.reconcile_relay_announcement().await;
        match restart_failure {
            Some(error) if subscription_op => {
                crate::subscription::record_restart_failure(&mut self.state, &progress, &error);
                self.publish();
            }
            None if streams_done
                && matches!(responses.last(), Some(IpcResponse::Subscription { .. })) =>
            {
                progress.emit(SubscriptionProgressPhase::Done, "Subscription installed");
            }
            _ => {}
        }
        let _ = reply.send(responses);
    }

    async fn dispatch(
        &mut self,
        op: ActorOp,
        progress: &Progress,
        peer: &PeerIdentity,
    ) -> Vec<IpcResponse> {
        let cancel = self.cancel_rx.clone();
        match op {
            ActorOp::Disable => self.disable().await,
            ActorOp::RestartEngine => self.restart_engine().await,
            ActorOp::InstallSubscription { source } => {
                let responses = cancellable(
                    cancel,
                    crate::subscription::install_subscription(&mut self.state, source, progress),
                    cancelled_responses,
                )
                .await;
                self.after_subscription_mutation();
                responses
            }
            ActorOp::UpdateSubscription => {
                let responses = cancellable(
                    cancel,
                    crate::subscription::update_subscription(&mut self.state, progress),
                    cancelled_responses,
                )
                .await;
                self.after_subscription_mutation();
                responses
            }
            ActorOp::SelectProfile { tag } => {
                let responses = cancellable(
                    cancel,
                    crate::subscription::select_profile(&mut self.state, tag),
                    cancelled_responses,
                )
                .await;
                self.after_subscription_mutation();
                responses
            }
            ActorOp::DeleteSubscription => {
                let responses = cancellable(
                    cancel,
                    crate::subscription::delete_subscription(&mut self.state),
                    cancelled_responses,
                )
                .await;
                if !responses_have_error(&responses) {
                    self.clear_connection_intent().await;
                }
                self.after_subscription_mutation();
                responses
            }
            ActorOp::GetConfig => {
                let mut config = config_ops::redact_config_for_ui(self.state.config.clone());
                let xray_version = self.state.xray_engine.cached_version().map(str::to_owned);
                apply_runtime_capability_gates(
                    &mut config.subscription_metadata.capabilities,
                    xray_version.as_deref(),
                );
                vec![IpcResponse::Config { config }]
            }
            ActorOp::SaveConfig { config } => {
                // Reject before anything is written, but only when the mode CHANGES: an
                // unchanged (even legacy/unsupported) mode saves normally so other fields
                // persist; Connect still fails closed in start_enable.
                if config.connection_mode != self.state.config.connection_mode {
                    if let Err(error) = self
                        .state
                        .strategies()
                        .ensure_supported(config.connection_mode)
                    {
                        return vec![IpcResponse::err(error)];
                    }
                    if let Err(error) = self
                        .state
                        .strategies()
                        .for_mode(config.connection_mode)
                        .check_peer(peer)
                    {
                        return vec![IpcResponse::err(error)];
                    }
                }
                let mut responses = cancellable(
                    cancel,
                    config_ops::save_config(&mut self.state, *config),
                    cancelled_responses,
                )
                .await;
                if !responses_have_error(&responses) {
                    self.follow_saved_mode(&mut responses, peer).await;
                }
                self.sync_exit_watch();
                self.active_outbound = refresh_active_outbound(
                    &self.state.xray_config_path,
                    self.state.config.selected_profile_tag.as_deref(),
                );
                self.publish();
                responses
            }
            ActorOp::GetRules => vec![IpcResponse::Rules {
                whitelist: self.state.config.whitelist.clone(),
                bypass: self.state.config.bypass.clone(),
            }],
            ActorOp::SaveRules { whitelist, bypass } => {
                let responses = cancellable(
                    cancel,
                    config_ops::save_rules(&mut self.state, whitelist, bypass),
                    cancelled_responses,
                )
                .await;
                self.sync_exit_watch();
                self.active_outbound = refresh_active_outbound(
                    &self.state.xray_config_path,
                    self.state.config.selected_profile_tag.as_deref(),
                );
                self.publish();
                responses
            }
            #[cfg(any(test, feature = "test-hooks"))]
            ActorOp::ConnectQualityCollapsed { cooldown_elapsed } => {
                if cooldown_elapsed {
                    self.carousel.reprobe.expire_cooldown();
                }
                self.on_quality_collapsed().await;
                vec![IpcResponse::ok()]
            }
            ActorOp::PreviewXrayConfig { transport_tuning } => {
                cancellable(
                    cancel,
                    config_ops::preview_xray_config(&mut self.state, transport_tuning),
                    cancelled_responses,
                )
                .await
            }
            ActorOp::SaveVkAuthToken {
                access_token,
                user_id,
                expires_in_secs,
            } => match self.vk_auth.save(access_token, user_id, expires_in_secs) {
                Ok(status) => {
                    let _ = self.vk_auth_status_tx.send(status.clone());
                    let _ = self.vk_auth_token_tx.send(self.vk_auth.access_token());
                    vec![IpcResponse::VkAuthStatus { status }]
                }
                Err(error) => vec![IpcResponse::err(error)],
            },
            ActorOp::ClearVkAuthToken => match self.vk_auth.clear() {
                Ok(status) => {
                    let _ = self.vk_auth_status_tx.send(status.clone());
                    let _ = self.vk_auth_token_tx.send(None);
                    vec![IpcResponse::VkAuthStatus { status }]
                }
                Err(error) => vec![IpcResponse::err(error)],
            },
        }
    }

    fn after_subscription_mutation(&mut self) {
        self.sync_exit_watch();
        if self.supervisor.desired_connected
            && self.state.xray_engine.is_running()
            && !self.supervisor.state.is_running()
        {
            self.supervisor.state = crate::runtime::supervisor::EngineState::Starting;
            self.enable_started_at = Some(Instant::now());
        }
        self.active_outbound = refresh_active_outbound(
            &self.state.xray_config_path,
            self.state.config.selected_profile_tag.as_deref(),
        );
        crate::telemetry::paths::clear_measurements();
        self.cached_proxy = cached_proxy_status(&self.state);
        self.publish();
    }

    /// Drops the connection intent after a successful subscription delete
    /// (which already stopped the child); keeps supervisor state consistent.
    async fn clear_connection_intent(&mut self) {
        self.supervisor.desired_connected = false;
        let _ = self
            .supervisor
            .stop_child(&mut self.state.xray_engine)
            .await;
        self.state.xray_engine.reap_if_exited();
        self.sync_exit_watch();
        self.release_relay().await;
        self.listening = false;
        self.restart_at = None;
        if !self.state.proxy_enabled {
            self.end_session();
        }
        self.fail_enable(ProxyError::new(
            IpcErrorKind::Internal,
            "engine.cancelled",
            "Enable cancelled by DeleteSubscription",
        ));
    }
}

fn responses_have_error(responses: &[IpcResponse]) -> bool {
    responses
        .iter()
        .any(|response| matches!(response, IpcResponse::Error { .. }))
}

async fn sleep_opt(duration: Option<Duration>) {
    match duration {
        Some(duration) => tokio::time::sleep(duration).await,
        None => std::future::pending::<()>().await,
    }
}

/// Spawns the actor and waits until startup reconcile has published the first snapshot.
pub async fn spawn(state: InnerState) -> ServiceHandle {
    spawn_with_supervisor(state, SupervisorConfig::default()).await
}

pub async fn spawn_with_supervisor(
    state: InnerState,
    supervisor_config: SupervisorConfig,
) -> ServiceHandle {
    let xray_error_log_path = Arc::new(state.xray_error_log_path.clone());
    let (tx, rx) = mpsc::channel(32);
    let initial = StatusSnapshot::default();
    let (status_tx, status_rx) = watch::channel(initial);
    let vk_auth = crate::relay_auth::VkAuthStore::load_from_state_dir(&state.state_dir);
    let (vk_auth_status_tx, vk_auth_status_rx) = watch::channel(vk_auth.status());
    let (vk_auth_token_tx, vk_auth_token_rx) = watch::channel(vk_auth.access_token());
    let exit_rx = state.xray_engine.subscribe_exit();
    let (cancel_tx, cancel_rx) = watch::channel(false);
    let (abort_tx, abort_rx) = watch::channel(0u64);
    let shutdown_done = Arc::new(AtomicBool::new(false));
    let wakeups = Arc::new(AtomicU64::new(0));

    let actor = ServiceActor {
        cached_proxy: cached_proxy_status(&state),
        state,
        rx,
        status_tx,
        vk_auth,
        vk_auth_status_tx,
        vk_auth_token_tx,
        supervisor: XraySupervisor::new(supervisor_config),
        listening: false,
        active_outbound: None,
        enable_started_at: None,
        enable_reply: None,
        restart_at: None,
        health_misses: 0,
        carousel: crate::connect::CarouselState::default(),
        engine_swap: false,
        relay: None,
        allow_relay_fallback: false,
        preferred_binding_id: None,
        abort_rx,
        connect_gen: 0,
        exit_rx,
        cancel_rx,
        shutdown_done: Arc::clone(&shutdown_done),
        wakeups: Arc::clone(&wakeups),
    };

    let task = tokio::spawn(actor.run());

    let handle = ServiceHandle {
        tx,
        status: status_rx,
        vk_auth_status: vk_auth_status_rx,
        vk_auth_token: vk_auth_token_rx,
        xray_error_log_path,
        cancel: cancel_tx,
        abort: abort_tx,
        shutdown_done,
        task: Arc::new(Mutex::new(Some(task))),
        wakeups,
    };
    let mut ready = handle.status.clone();
    let _ = tokio::time::timeout(Duration::from_secs(2), ready.changed()).await;
    handle
}
