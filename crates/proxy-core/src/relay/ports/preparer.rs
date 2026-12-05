//! Outbound port for provider-specific binding preparation and session resource cleanup.
//!
//! Providers that need runtime authorization or room/call allocation before handing
//! a [`BindingV1`] to the Go relay adapter implement [`BindingPreparer`] and return
//! an opaque [`SessionResource`] handle. Service/mobile orchestration owns only
//! `Option<Box<dyn SessionResource>>` — never concrete provider handles like
//! `ActiveVkCall`.

use std::future::Future;
use std::pin::Pin;

use crate::error::ProxyError;
use crate::relay::{BindingV1, RelayProvider};

/// Heap-allocated `Send` future so `proxy-core` stays dependency-free.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Opaque external resource tied to a prepared relay binding (e.g. an active VK
/// Calls conference room). Calling [`Self::release`] cleans it up deterministically.
pub trait SessionResource: Send + Sync {
    /// Short provider/resource identifier for structured logs (never contains secrets).
    fn kind(&self) -> &'static str;

    /// Best-effort async teardown of the external resource.
    fn release(self: Box<Self>) -> BoxFuture<'static, ()>;
}

/// Result of preparing a [`BindingV1`] for launch by a relay adapter.
pub struct PreparedBinding {
    /// Effective binding (possibly upgraded in-memory with ephemeral credentials).
    pub binding: BindingV1,
    /// Optional external resource that must be released when the session ends or fails.
    pub resource: Option<Box<dyn SessionResource>>,
}

/// Outbound port implemented by provider adapters that enrich/authorize bindings
/// prior to handing them to the relay transport runtime.
pub trait BindingPreparer: Send + Sync {
    /// Provider this preparer handles.
    fn provider(&self) -> RelayProvider;

    /// Prepares `binding` for launch, optionally returning an external [`SessionResource`].
    fn prepare<'a>(
        &'a self,
        binding: &'a BindingV1,
    ) -> BoxFuture<'a, Result<PreparedBinding, ProxyError>>;
}

/// Pass-through preparer for providers whose manifest bindings require no extra
/// runtime credential minting (e.g. `TelemostSfu`).
#[derive(Debug, Clone, Copy)]
pub struct NoopPreparer {
    provider: RelayProvider,
}

impl NoopPreparer {
    #[must_use]
    pub const fn new(provider: RelayProvider) -> Self {
        Self { provider }
    }
}

impl BindingPreparer for NoopPreparer {
    fn provider(&self) -> RelayProvider {
        self.provider
    }

    fn prepare<'a>(
        &'a self,
        binding: &'a BindingV1,
    ) -> BoxFuture<'a, Result<PreparedBinding, ProxyError>> {
        let cloned = binding.clone();
        Box::pin(async move {
            Ok(PreparedBinding {
                binding: cloned,
                resource: None,
            })
        })
    }
}
