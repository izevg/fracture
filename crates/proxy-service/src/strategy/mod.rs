//! How the device is attached to the xray engine: OS system proxy or full tunnel.
//!
//! The actor owns the xray child and the sequencing; a [`ConnectionStrategy`] owns
//! the OS side (what to change, the snapshot it restores from). Methods are
//! blocking and `&self` so the actor runs them on the blocking pool and the exit
//! guard can call them from `Drop`.

mod platform;
mod system_proxy;
mod tunnel;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use proxy_core::config::model::TunnelSettings;
use proxy_core::state::status::TunnelStatus;
use proxy_core::{AppConfig, ConnectionMode, IpcErrorKind, ProxyError, XrayInboundProfile};

pub use platform::supported_modes;

use crate::ops::connection::enabled_bypass_values;
use crate::state::SharedAdapter;

pub use system_proxy::SystemProxy;
pub use tunnel::{InterfaceProbe, OsInterfaceProbe, Tunnel, TUN_UP_BUDGET};

/// Tunnel snapshot file inside the state dir.
pub const TUNNEL_SNAPSHOT_FILE: &str = proxy_os::TUNNEL_SNAPSHOT_FILENAME;
/// System proxy snapshot file inside the state dir.
pub const PROXY_SNAPSHOT_FILE: &str = "proxy-snapshot.json";

/// What the generated xray config must look like for the active strategy.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct XrayRuntime {
    pub profile: XrayInboundProfile,
    /// Physical interface every outbound binds to (tunnel only).
    pub bind_interface: Option<String>,
    /// Carousel winner baked into every build of this session (`None` = profile as-is).
    pub connect_overlay: Option<crate::connect::ActiveOverlay>,
}

impl XrayRuntime {
    pub fn is_tunnel(&self) -> bool {
        matches!(self.profile, XrayInboundProfile::DesktopTun { .. })
    }
}

/// A detected physical default-route move (interface or gateway change) and the xray
/// runtime that binds to it. Nothing is recorded until [`ConnectionStrategy::commit_physical`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhysicalChange {
    pub physical: proxy_os::PhysicalRoute,
    pub runtime: XrayRuntime,
}

/// Inbound profile whose stats tag carries the user traffic of `mode`.
pub fn metrics_inbound_tag(mode: ConnectionMode) -> &'static str {
    match mode {
        ConnectionMode::Proxy => proxy_core::consts::net::MIXED_INBOUND_TAG,
        ConnectionMode::Tunnel => proxy_core::consts::net::TUNNEL_INBOUND_TAG,
    }
}

/// Owned copy of the config a strategy call needs (the actor state is not `Sync`-borrowed
/// across `spawn_blocking`).
#[derive(Debug, Clone)]
pub struct StrategyEnv {
    pub state_dir: PathBuf,
    pub local_port: u16,
    pub proxy_bypass: Vec<String>,
    pub managed_services: Vec<String>,
    pub tunnel: TunnelSettings,
}

impl StrategyEnv {
    pub fn new(config: &AppConfig, state_dir: PathBuf) -> Self {
        Self {
            state_dir,
            local_port: config.local_port,
            proxy_bypass: enabled_bypass_values(&config.bypass),
            managed_services: config.managed_network_services.clone(),
            tunnel: config.tunnel.clone(),
        }
    }

    pub fn proxy_snapshot_path(&self) -> PathBuf {
        self.state_dir.join(PROXY_SNAPSHOT_FILE)
    }

    pub fn tunnel_snapshot_path(&self) -> PathBuf {
        self.state_dir.join(TUNNEL_SNAPSHOT_FILE)
    }
}

/// Result of the OS-side connect step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectProgress {
    Ready,
    /// The tun device is not up yet; the actor polls again until its budget ends.
    WaitingForInterface,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ConnectError {
    /// Shutdown began before (or while) the OS was touched.
    Cancelled,
    Failed(ProxyError),
}

impl ConnectError {
    pub fn into_failed(self) -> Option<ProxyError> {
        match self {
            Self::Failed(error) => Some(error),
            Self::Cancelled => None,
        }
    }
}

/// Outcome of a startup reconcile that did not fail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reconciled {
    Clean,
    Restored,
}

#[derive(Debug)]
pub struct ReconcileError {
    pub error: ProxyError,
    /// The snapshot failed too often and was set aside; it will not be retried.
    pub quarantined: bool,
}

pub trait ConnectionStrategy: Send + Sync {
    fn mode(&self) -> ConnectionMode;
    fn requires_desktop_session(&self) -> bool {
        false
    }
    fn check_peer(&self, _peer: &proxy_ipc::PeerIdentity) -> Result<(), ProxyError> {
        Ok(())
    }
    fn bind_peer(&self, _peer: &proxy_ipc::PeerIdentity) -> Result<(), ProxyError> {
        Ok(())
    }
    fn detached_signal(&self) -> Option<tokio::sync::watch::Receiver<bool>> {
        None
    }

    /// Before xray starts: decides the config shape (`links` are the subscription links).
    fn prepare(&self, env: &StrategyEnv, links: &[String]) -> Result<XrayRuntime, ProxyError>;

    /// After xray listens: changes the OS. Records its snapshot before mutating.
    fn connect(&self, env: &StrategyEnv) -> Result<ConnectProgress, ConnectError>;

    /// The single idempotent restore (disconnect, shutdown, crash, give-up, exit guard).
    /// `wait` bounds how long a stuck in-flight OS call may delay it.
    fn disconnect(&self, env: &StrategyEnv, wait: Option<Duration>) -> Result<(), ProxyError>;

    /// Restores a snapshot left by a previous process.
    fn reconcile_on_startup(&self, env: &StrategyEnv) -> Result<Reconciled, ReconcileError>;

    fn status(&self) -> Option<TunnelStatus>;

    /// Tunnel only: the physical default route moved to another interface.
    /// Read-only: must not change [`TunnelStatus::physical_interface`], so a failed
    /// rebind is detected again by the next poll.
    fn physical_change(&self) -> Option<PhysicalChange> {
        None
    }

    /// Tunnel only: records that routes and the xray bind now sit on `physical`.
    /// Called after the old routes were restored successfully; keeps
    /// `TunnelStatus::physical_interface` and the tracked gateways equal to the route
    /// actually bound.
    fn commit_physical(&self, _physical: &proxy_os::PhysicalRoute) {}

    /// The user no longer wants this session (disconnect, shutdown, give-up): forget
    /// per-session state. Not called for crash backoff or a physical-route change.
    fn end_session(&self) {}

    /// After this, `connect` refuses to touch the OS.
    fn begin_shutdown(&self) {}
}

/// Both strategies plus which one is active. The inactive one only serves startup
/// reconcile and the exit guard (a snapshot may outlive a mode change).
#[derive(Clone)]
pub struct StrategySet {
    pub proxy: Arc<dyn ConnectionStrategy>,
    pub tunnel: Arc<dyn ConnectionStrategy>,
    active: ConnectionMode,
    supported: Vec<ConnectionMode>,
}

impl StrategySet {
    pub fn new(
        proxy: Arc<dyn ConnectionStrategy>,
        tunnel: Arc<dyn ConnectionStrategy>,
        active: ConnectionMode,
    ) -> Self {
        Self {
            proxy,
            tunnel,
            active,
            supported: vec![ConnectionMode::Proxy, ConnectionMode::Tunnel],
        }
    }

    /// Restricts which modes `Connect` may start (the platform fact, see [`supported_modes`]).
    #[must_use]
    pub fn with_supported(mut self, supported: Vec<ConnectionMode>) -> Self {
        self.supported = supported;
        self
    }

    pub fn supported_modes(&self) -> &[ConnectionMode] {
        &self.supported
    }

    /// Typed refusal when `mode` cannot be started here; nothing is switched or persisted.
    pub fn ensure_supported(&self, mode: ConnectionMode) -> Result<(), ProxyError> {
        platform::ensure_in(&self.supported, mode)
    }

    pub fn active_mode(&self) -> ConnectionMode {
        self.active
    }

    pub fn set_active(&mut self, mode: ConnectionMode) {
        self.active = mode;
    }

    pub fn active(&self) -> Arc<dyn ConnectionStrategy> {
        self.for_mode(self.active)
    }

    pub fn for_mode(&self, mode: ConnectionMode) -> Arc<dyn ConnectionStrategy> {
        match mode {
            ConnectionMode::Proxy => Arc::clone(&self.proxy),
            ConnectionMode::Tunnel => Arc::clone(&self.tunnel),
        }
    }

    pub fn both(&self) -> [Arc<dyn ConnectionStrategy>; 2] {
        [Arc::clone(&self.proxy), Arc::clone(&self.tunnel)]
    }
}

/// Builds the real strategies around the shared proxy adapter holder.
pub type StrategyFactory = Arc<dyn Fn(&SharedAdapter, ConnectionMode) -> StrategySet + Send + Sync>;

pub fn default_strategy_factory(dns_backend: proxy_os::TunnelDnsBackend) -> StrategyFactory {
    Arc::new(move |holder, active| {
        StrategySet::new(
            Arc::new(SystemProxy::new(Arc::clone(holder))),
            Arc::new(Tunnel::new(
                Arc::from(proxy_os::create_tunnel_route_adapter(dns_backend)),
                Arc::new(OsInterfaceProbe),
            )),
            active,
        )
        .with_supported(supported_modes())
    })
}

/// Runs a blocking strategy call on the blocking pool.
pub async fn run_blocking<T: Send + 'static>(
    strategy: Arc<dyn ConnectionStrategy>,
    env: StrategyEnv,
    call: impl FnOnce(&dyn ConnectionStrategy, &StrategyEnv) -> T + Send + 'static,
) -> Result<T, ProxyError> {
    tokio::task::spawn_blocking(move || call(strategy.as_ref(), &env))
        .await
        .map_err(|_| {
            ProxyError::new(
                IpcErrorKind::Internal,
                "strategy.worker_failed",
                "Connection strategy worker failed",
            )
        })
}

/// Restores the active strategy (subscription delete).
pub async fn restore_active(state: &crate::state::InnerState) -> Result<(), ProxyError> {
    run_blocking(state.strategy(), state.strategy_env(), |s, e| {
        s.disconnect(e, None)
    })
    .await?
}

/// Last-resort restore of every strategy (exit guard, shutdown).
pub fn restore_all_blocking(
    strategies: &StrategySet,
    env: &StrategyEnv,
    wait: Option<Duration>,
) -> Result<(), ProxyError> {
    let mut first_error = None;
    for strategy in strategies.both() {
        if let Err(error) = strategy.disconnect(env, wait) {
            tracing::error!(mode = ?strategy.mode(), error = %error.user_message, "restore failed");
            first_error.get_or_insert(error);
        }
    }
    first_error.map_or(Ok(()), Err)
}
