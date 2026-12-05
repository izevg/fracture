use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::{Duration, Instant};

use proxy_core::{AppConfig, ConnectionMode, ProxyError};
use proxy_ipc::paths::env::{
    read_env, FRACTURE_STATE_DIR, FRACTURE_TUNNEL_DNS_BACKEND, LEGACY_STATE_DIR,
};
use proxy_ipc::paths::product::{default_log_dir, default_state_dir_for_config, legacy_state_dir};
use proxy_os::model::adapter::SystemProxyAdapter;
use proxy_os::TunnelDnsBackend;

use crate::config::writer::ConfigWriter;
use crate::runtime::engine::XrayEngine;
use crate::strategy::{
    default_strategy_factory, ConnectionStrategy, StrategyEnv, StrategyFactory, StrategySet,
    XrayRuntime,
};

/// `FRACTURE_TUNNEL_DNS_BACKEND` was set to something other than
/// `auto|resolvectl|resolv-conf`; the service refuses to start.
#[derive(Debug, thiserror::Error)]
#[error("invalid {FRACTURE_TUNNEL_DNS_BACKEND}={value} (expected auto|resolvectl|resolv-conf)")]
pub struct TunnelDnsBackendError {
    pub value: String,
}

/// Pure parsing seam: unset => `Auto`, anything unparsable (including empty) => error.
pub fn tunnel_dns_backend_from(
    raw: Option<&str>,
) -> Result<TunnelDnsBackend, TunnelDnsBackendError> {
    match raw {
        None => Ok(TunnelDnsBackend::Auto),
        Some(value) => value.parse().map_err(|_| TunnelDnsBackendError {
            value: value.to_owned(),
        }),
    }
}

/// Resolves the DNS backend once at service startup. A non-unicode value is
/// reported as invalid rather than treated as unset.
pub fn resolve_tunnel_dns_backend() -> Result<TunnelDnsBackend, TunnelDnsBackendError> {
    match std::env::var(FRACTURE_TUNNEL_DNS_BACKEND) {
        Ok(value) => tunnel_dns_backend_from(Some(&value)),
        Err(std::env::VarError::NotPresent) => tunnel_dns_backend_from(None),
        Err(std::env::VarError::NotUnicode(raw)) => Err(TunnelDnsBackendError {
            value: raw.to_string_lossy().into_owned(),
        }),
    }
}

/// The xray config path for `config` (explicit or next to `config_path`), recorded back into `config`.
fn ensure_xray_config_path(config: &mut AppConfig, config_path: &std::path::Path) -> PathBuf {
    let xray_config_path = config
        .xray_config_path
        .as_ref()
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            config_path
                .parent()
                .map(ConfigWriter::default_xray_config_path)
                .unwrap_or_else(|| PathBuf::from("xray-config.json"))
        });
    if config.xray_config_path.is_none() {
        config.xray_config_path = Some(xray_config_path.to_string_lossy().into_owned());
    }
    xray_config_path
}

fn resolve_state_dir(config_path: &std::path::Path) -> PathBuf {
    if let Some(dir) = read_env(FRACTURE_STATE_DIR, LEGACY_STATE_DIR) {
        return PathBuf::from(dir);
    }

    let state_dir = default_state_dir_for_config(config_path);
    let _ =
        crate::config::migration::migrate_dir_contents_if_needed(&state_dir, &legacy_state_dir());

    state_dir
}

/// Owner of the current OS proxy adapter and the gate that serializes every
/// OS mutation (enable / restore / exit guard), including blocking work that
/// outlives an aborted actor task.
pub struct AdapterHolder {
    current: Mutex<Arc<dyn SystemProxyAdapter>>,
    gate: Mutex<()>,
    shutting_down: AtomicBool,
    /// `host:port` Fracture last pointed the OS proxy at and has not undone.
    owned: Mutex<Option<(String, u16)>>,
}

/// Shared handle so the exit guard always sees the adapter the actor uses.
pub type SharedAdapter = Arc<AdapterHolder>;

fn lock_ignoring_poison<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl AdapterHolder {
    pub fn new(adapter: Arc<dyn SystemProxyAdapter>) -> Self {
        Self {
            current: Mutex::new(adapter),
            gate: Mutex::new(()),
            shutting_down: AtomicBool::new(false),
            owned: Mutex::new(None),
        }
    }

    pub fn current(&self) -> Arc<dyn SystemProxyAdapter> {
        Arc::clone(&lock_ignoring_poison(&self.current))
    }

    /// The only way to replace the adapter.
    pub fn publish(&self, adapter: Arc<dyn SystemProxyAdapter>) {
        *lock_ignoring_poison(&self.current) = adapter;
    }

    /// After this, [`crate::ops::connection::adapter_enable`] refuses to touch the OS.
    pub fn begin_shutdown(&self) {
        self.shutting_down.store(true, Ordering::SeqCst);
    }

    pub fn is_shutting_down(&self) -> bool {
        self.shutting_down.load(Ordering::SeqCst)
    }

    pub fn owned_endpoint(&self) -> Option<(String, u16)> {
        lock_ignoring_poison(&self.owned).clone()
    }

    pub(crate) fn set_owned_endpoint(&self, endpoint: Option<(String, u16)>) {
        *lock_ignoring_poison(&self.owned) = endpoint;
    }

    /// Runs `f` with the gate held. `wait == None` blocks indefinitely; with a
    /// bound, a gate still held after `wait` (stuck OS call) is logged and `f`
    /// proceeds so the exit guard can never hang the process.
    ///
    /// `f` receives whether the gate is actually held. Without it another OS
    /// call may still be in flight, so callers must not forget state that call
    /// could still need.
    pub fn with_gate<T>(&self, wait: Option<Duration>, f: impl FnOnce(bool) -> T) -> T {
        let guard = match wait {
            None => Some(lock_ignoring_poison(&self.gate)),
            Some(wait) => self.lock_gate_bounded(wait),
        };
        f(guard.is_some())
    }

    fn lock_gate_bounded(&self, wait: Duration) -> Option<MutexGuard<'_, ()>> {
        let deadline = Instant::now() + wait;
        loop {
            match self.gate.try_lock() {
                Ok(guard) => return Some(guard),
                Err(TryLockError::Poisoned(poisoned)) => return Some(poisoned.into_inner()),
                Err(TryLockError::WouldBlock) => {}
            }
            if Instant::now() >= deadline {
                tracing::error!(?wait, "adapter gate still held; proceeding without it");
                return None;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

/// Creates the OS adapter for `(config, state_dir)`.
pub type AdapterFactory =
    Arc<dyn Fn(&AppConfig, &std::path::Path) -> Arc<dyn SystemProxyAdapter> + Send + Sync>;

/// Deferred adapter construction, run on the blocking pool under the gate.
pub type AdapterBuild = Box<dyn FnOnce() -> Arc<dyn SystemProxyAdapter> + Send>;

fn default_adapter_factory(
    config: &AppConfig,
    state_dir: &std::path::Path,
) -> Arc<dyn SystemProxyAdapter> {
    Arc::from(proxy_os::create_adapter(
        config.managed_network_services.clone(),
        config.manage_winhttp,
        Some(state_dir.to_path_buf()),
    ))
}

/// Mutable service runtime state. Owned by [`crate::actor::ServiceActor`].
pub struct InnerState {
    pub config: AppConfig,
    pub config_path: PathBuf,
    pub state_dir: PathBuf,
    pub xray_config_path: PathBuf,
    pub xray_error_log_path: PathBuf,
    pub xray_engine: XrayEngine,
    /// True while the active strategy has changed the OS (system proxy or tunnel routes).
    pub proxy_enabled: bool,
    /// Config shape the next xray config build must produce.
    pub xray_runtime: XrayRuntime,
    strategies: StrategySet,
    strategy_factory: StrategyFactory,
    pub last_error: Option<ProxyError>,
    shared_adapter: SharedAdapter,
    /// Set by config/subscription mutations that need the running child
    /// restarted; the actor performs it through the supervisor.
    #[doc(hidden)]
    pub engine_restart_requested: bool,
    /// Monotonic `StatusSnapshot.seq` counter for this service process.
    pub status_seq: AtomicU64,
    /// Builds the OS adapter for a config; replaceable so tests never touch the real OS.
    adapter_factory: AdapterFactory,
    /// Parsed subscription links; see [`crate::subscription::cache`].
    pub subscription_cache: Option<crate::subscription::cache::SubscriptionCache>,
    /// Accepted capability advertisement for this actor's subscription source.
    pub(crate) relay_announcement: Option<crate::subscription::discovery::Announcement>,
    #[cfg(feature = "test-hooks")]
    discovery_root: Option<reqwest::Certificate>,
    /// Read-only carousel status for the UI; `None` until the first connect decided one.
    pub connect_status: Option<proxy_core::xray::connect::ConnectMethodStatus>,
    /// Runs the carousel; replaceable so tests need no xray or network.
    carousel_driver: Arc<dyn crate::connect::CarouselDriver>,
    egress_gate: Arc<dyn crate::connect::EgressGate>,
    /// Overall budget of one carousel resolution (canon amend1 R5 / D3).
    connect_resolve_deadline: std::time::Duration,
}

impl InnerState {
    /// Uses `TunnelDnsBackend::Auto`; the daemon calls [`Self::with_dns_backend`].
    pub fn new(config: AppConfig, config_path: PathBuf) -> Self {
        Self::with_dns_backend(config, config_path, TunnelDnsBackend::Auto)
    }

    pub fn with_dns_backend(
        mut config: AppConfig,
        config_path: PathBuf,
        dns_backend: TunnelDnsBackend,
    ) -> Self {
        let xray_config_path = ensure_xray_config_path(&mut config, &config_path);
        let xray_engine = XrayEngine::from_default_resolution(xray_config_path);
        let state_dir = resolve_state_dir(&config_path);
        Self::assemble(config, config_path, xray_engine, state_dir, dns_backend)
    }

    /// Test/embedding constructor: no env reads, no migration; adapter bound to `state_dir`;
    /// dns backend is `TunnelDnsBackend::Auto`.
    #[doc(hidden)]
    pub fn with_paths(
        config: AppConfig,
        config_path: PathBuf,
        xray_engine: XrayEngine,
        state_dir: PathBuf,
    ) -> Self {
        Self::assemble(
            config,
            config_path,
            xray_engine,
            state_dir,
            TunnelDnsBackend::Auto,
        )
    }

    fn assemble(
        mut config: AppConfig,
        config_path: PathBuf,
        xray_engine: XrayEngine,
        state_dir: PathBuf,
        dns_backend: TunnelDnsBackend,
    ) -> Self {
        let xray_config_path = ensure_xray_config_path(&mut config, &config_path);
        let log_dir = std::env::var_os("FRACTURE_LOG_DIR")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(default_log_dir);
        let xray_error_log_path = log_dir.join("xray-error.log");

        let proxy_adapter: Arc<dyn SystemProxyAdapter> = Arc::from(proxy_os::create_adapter(
            config.managed_network_services.clone(),
            config.manage_winhttp,
            Some(state_dir.clone()),
        ));
        let shared_adapter = Arc::new(AdapterHolder::new(proxy_adapter));
        let strategy_factory = default_strategy_factory(dns_backend);
        let strategies = strategy_factory(&shared_adapter, config.connection_mode);

        Self {
            config,
            config_path,
            state_dir,
            xray_config_path,
            xray_error_log_path,
            xray_engine,
            proxy_enabled: false,
            xray_runtime: XrayRuntime::default(),
            strategies,
            strategy_factory,
            last_error: None,
            shared_adapter,
            engine_restart_requested: false,
            status_seq: AtomicU64::new(0),
            adapter_factory: Arc::new(default_adapter_factory),
            subscription_cache: None,
            relay_announcement: None,
            #[cfg(feature = "test-hooks")]
            discovery_root: None,
            connect_status: None,
            carousel_driver: Arc::new(crate::connect::ProductionDriver),
            egress_gate: Arc::new(crate::connect::ProbeEgressGate),
            connect_resolve_deadline: std::time::Duration::from_millis(u64::from(
                proxy_core::consts::service::CONNECT_RESOLVE_DEADLINE_MS,
            )),
        }
    }

    /// A new adapter for the current config (not yet published).
    pub fn build_proxy_adapter(&self) -> AdapterBuild {
        let factory = Arc::clone(&self.adapter_factory);
        let config = self.config.clone();
        let state_dir = self.state_dir.clone();
        Box::new(move || factory(&config, &state_dir))
    }

    /// Replaces the carousel driver (tests; the default runs the real probe core).
    #[doc(hidden)]
    pub fn set_carousel_driver(&mut self, driver: Arc<dyn crate::connect::CarouselDriver>) {
        self.carousel_driver = driver;
    }

    /// Shortens the carousel deadline (tests; production uses the shared const).
    #[doc(hidden)]
    pub fn set_connect_resolve_deadline(&mut self, deadline: std::time::Duration) {
        self.connect_resolve_deadline = deadline;
    }

    pub fn connect_resolve_deadline(&self) -> std::time::Duration {
        self.connect_resolve_deadline
    }

    pub fn set_egress_gate(&mut self, gate: Arc<dyn crate::connect::EgressGate>) {
        self.egress_gate = gate;
    }

    /// Trusts a canary CA only within this service instance's discovery client.
    #[cfg(feature = "test-hooks")]
    #[doc(hidden)]
    pub fn set_discovery_root(&mut self, pem: &[u8]) -> Result<(), reqwest::Error> {
        self.discovery_root = Some(reqwest::Certificate::from_pem(pem)?);
        Ok(())
    }

    pub(crate) fn discovery_root(&self) -> Option<&reqwest::Certificate> {
        #[cfg(feature = "test-hooks")]
        {
            self.discovery_root.as_ref()
        }
        #[cfg(not(feature = "test-hooks"))]
        {
            None
        }
    }

    pub fn egress_gate(&self) -> Arc<dyn crate::connect::EgressGate> {
        Arc::clone(&self.egress_gate)
    }

    pub fn carousel_driver(&self) -> Arc<dyn crate::connect::CarouselDriver> {
        Arc::clone(&self.carousel_driver)
    }

    pub fn set_adapter_factory(&mut self, factory: AdapterFactory) {
        self.adapter_factory = factory;
    }

    pub fn refresh_proxy_adapter(&mut self) {
        let adapter = (self.adapter_factory)(&self.config, &self.state_dir);
        self.set_adapter(adapter);
    }

    /// The adapter the actor and the exit guard both use.
    pub fn adapter(&self) -> Arc<dyn SystemProxyAdapter> {
        self.shared_adapter.current()
    }

    pub fn set_adapter(&self, adapter: Arc<dyn SystemProxyAdapter>) {
        self.shared_adapter.publish(adapter);
    }

    /// Handle for the gate / exit guard.
    pub fn adapter_holder(&self) -> SharedAdapter {
        Arc::clone(&self.shared_adapter)
    }

    /// The strategy for the configured connection mode.
    pub fn strategy(&self) -> Arc<dyn ConnectionStrategy> {
        self.strategies.active()
    }

    pub fn strategies(&self) -> &StrategySet {
        &self.strategies
    }

    pub fn strategy_env(&self) -> StrategyEnv {
        StrategyEnv::new(&self.config, self.state_dir.clone())
    }

    /// Replaces how strategies are built (tests keep the OS untouched) and rebuilds them.
    pub fn set_strategy_factory(&mut self, factory: StrategyFactory) {
        self.strategy_factory = factory;
        self.strategies =
            (self.strategy_factory)(&self.shared_adapter, self.config.connection_mode);
    }

    /// Makes `mode` the configured and active mode. The caller has already restored the OS.
    pub fn set_connection_mode(&mut self, mode: ConnectionMode) {
        self.config.connection_mode = mode;
        self.strategies.set_active(mode);
    }

    pub fn proxy_snapshot_path(&self) -> PathBuf {
        self.state_dir.join("proxy-snapshot.json")
    }
}

#[cfg(test)]
mod dns_backend_tests {
    use super::*;

    #[test]
    fn unset_is_auto() {
        assert_eq!(
            tunnel_dns_backend_from(None).unwrap(),
            TunnelDnsBackend::Auto
        );
    }

    #[test]
    fn valid_values_parse() {
        assert_eq!(
            tunnel_dns_backend_from(Some("auto")).unwrap(),
            TunnelDnsBackend::Auto
        );
        assert_eq!(
            tunnel_dns_backend_from(Some("resolvectl")).unwrap(),
            TunnelDnsBackend::Resolvectl
        );
        assert_eq!(
            tunnel_dns_backend_from(Some("resolv-conf")).unwrap(),
            TunnelDnsBackend::ResolvConf
        );
    }

    #[test]
    fn invalid_and_empty_are_errors_naming_var_and_value() {
        let err = tunnel_dns_backend_from(Some("x")).unwrap_err();
        assert_eq!(
            err.to_string(),
            "invalid FRACTURE_TUNNEL_DNS_BACKEND=x (expected auto|resolvectl|resolv-conf)"
        );
        assert!(tunnel_dns_backend_from(Some("")).is_err());
        assert!(tunnel_dns_backend_from(Some("resolv_conf")).is_err());
    }
}

#[cfg(test)]
mod with_paths_tests {
    use super::*;

    #[test]
    fn with_paths_binds_to_given_state_dir_and_skips_legacy() {
        let dir = tempfile::tempdir().expect("tmp");
        let state_dir = dir.path().join("state");
        let config_path = dir.path().join("config.toml");
        let legacy = legacy_state_dir();
        let legacy_existed = legacy.exists();
        let engine = XrayEngine::new(dir.path().join("xray"), dir.path().join("xray.json"));
        let inner =
            InnerState::with_paths(AppConfig::default(), config_path, engine, state_dir.clone());
        assert_eq!(inner.state_dir, state_dir);
        assert_eq!(
            inner.state_dir.join("proxy-snapshot.json").parent(),
            Some(state_dir.as_path())
        );
        assert_eq!(legacy.exists(), legacy_existed, "legacy dir untouched");
    }
}
