//! Subscription lifecycle. The network is touched only by Install/Update ([`fetch`]);
//! every other path builds from the persisted [`cache`] and writes via [`apply`].

pub mod apply;
pub mod cache;
pub(crate) mod discovery;
pub mod fetch;

use std::{fs, io::ErrorKind};

use chrono::Utc;
use proxy_core::profile::features::SelectedProfileResolution;
use proxy_core::protocol::subscription_body::parse_subscription;
use proxy_core::xray::config::{build_xray_config_with_server_auto, XrayBuildResult};
use proxy_core::xray::connect::profile_identity;
use proxy_core::{
    apply_runtime_capability_gates, resolve_selected_profile_tag, validate_profile_selection,
    IpcErrorKind, IpcResponse, ProxyError, SubscriptionMetadata, SubscriptionProgress,
    SubscriptionProgressPhase, SubscriptionSource,
};
use proxy_ipc::ProgressSink;

use crate::config::store;
use crate::error::{engine_error, store_error};
use crate::state::InnerState;
use apply::{
    build_xray_config_from_links, regenerate_xray_config_with_rules, write_config, xray_build_input,
};

#[cfg(test)]
mod tests;

/// Live progress channel for Install/Update; frames are written to the client as produced.
#[derive(Clone, Default)]
pub struct Progress(Option<ProgressSink>);

impl Progress {
    pub fn new(sink: Option<ProgressSink>) -> Self {
        Self(sink)
    }

    #[cfg(test)]
    pub fn none() -> Self {
        Self(None)
    }

    pub(crate) fn emit(&self, phase: SubscriptionProgressPhase, message: impl Into<String>) {
        if let Some(sink) = &self.0 {
            let _ = sink.send(IpcResponse::Progress {
                progress: SubscriptionProgress {
                    phase,
                    message: Some(message.into()),
                },
            });
        }
    }
}

fn source_is_valid(source: &SubscriptionSource) -> bool {
    match source {
        SubscriptionSource::Url { url } => !url.trim().is_empty(),
        SubscriptionSource::LocalFile { path } => !path.trim().is_empty(),
        SubscriptionSource::Inline { body } => !body.trim().is_empty(),
    }
}

/// Install/Update failure: surfaces on the progress stream and as the terminal error.
fn flow_error(progress: &Progress, error: ProxyError) -> Vec<IpcResponse> {
    progress.emit(SubscriptionProgressPhase::Error, error.user_message.clone());
    vec![IpcResponse::err(error)]
}

fn record_subscription_error(
    state: &mut InnerState,
    progress: &Progress,
    error: ProxyError,
) -> Vec<IpcResponse> {
    tracing::error!(
        code = %error.code,
        debug_context = error.debug_context.as_deref().unwrap_or(""),
        "subscription flow failed: {}",
        error.user_message
    );

    state.config.subscription_metadata.last_error = Some(error.user_message.clone());
    state.last_error = Some(error.clone());
    let _ = store::save(&state.config_path, &state.config).map_err(store_error);
    flow_error(progress, error)
}

/// A restart after a successful Install/Update/Select failed: the UI must see
/// it in `subscription_metadata.last_error`, and the stream ends with `Error`.
pub(crate) fn record_restart_failure(
    state: &mut InnerState,
    progress: &Progress,
    error: &ProxyError,
) {
    state.config.subscription_metadata.last_error = Some(error.user_message.clone());
    if let Err(save_error) = store::save(&state.config_path, &state.config) {
        tracing::error!(error = %save_error, "failed to persist restart failure");
    }
    progress.emit(SubscriptionProgressPhase::Error, error.user_message.clone());
}

async fn resolve_refreshed_profile(
    state: &mut InnerState,
    result: &XrayBuildResult,
    old_tag: Option<&str>,
) -> SelectedProfileResolution {
    let capabilities = &result.capabilities;
    let default = result.server_auto_profile_tag();
    let normal = || resolve_selected_profile_tag(capabilities, old_tag.or(default));
    let Some(tag) = old_tag.filter(|tag| Some(*tag) != default) else {
        return normal();
    };
    let Some(links) = cache::cached_links(state).await else {
        return normal();
    };
    let Ok(previous) = build_xray_config_from_links(state, &links, None) else {
        return normal();
    };
    let identity = previous.config["outbounds"]
        .as_array()
        .and_then(|outbounds| {
            outbounds
                .iter()
                .find(|o| o["tag"].as_str() == Some(tag))
                .and_then(profile_identity)
        });
    let Some(identity) = identity else {
        return normal();
    };
    let new_tag = result.config["outbounds"].as_array().and_then(|outbounds| {
        outbounds
            .iter()
            .find(|o| profile_identity(o).as_ref() == Some(&identity))
            .and_then(|o| o["tag"].as_str())
    });
    if let Some(new_tag) = new_tag {
        return resolve_selected_profile_tag(capabilities, Some(new_tag));
    }
    let mut selection = resolve_selected_profile_tag(capabilities, default);
    selection.fallback_applied = true;
    selection.notice = Some(format!(
        "Selected endpoint is no longer available; switched to {}",
        selection.tag
    ));
    selection
}

async fn run_subscription_flow(
    state: &mut InnerState,
    source: SubscriptionSource,
    progress: &Progress,
) -> Vec<IpcResponse> {
    if !source_is_valid(&source) {
        return flow_error(
            progress,
            ProxyError::new(
                IpcErrorKind::InvalidInput,
                "subscription.invalid_source",
                "Subscription source must not be empty",
            ),
        );
    }

    progress.emit(
        SubscriptionProgressPhase::Downloading,
        "Downloading subscription",
    );
    let download = match discovery::download(state, &source).await {
        Ok(download) => download,
        Err(error) => return record_subscription_error(state, progress, error),
    };

    progress.emit(
        SubscriptionProgressPhase::Generating,
        "Generating Xray configuration",
    );

    let port = state.config.local_port;
    let whitelist = state.config.whitelist.clone();
    let bypass = state.config.bypass.clone();
    let transport_tuning = state.config.transport_tuning.clone();
    let existing_selected_tag = state.config.selected_profile_tag.clone();

    let (links, server_auto) = parse_subscription(&download.body);
    let runtime = state.xray_runtime.clone();

    let probe_input = xray_build_input(
        &transport_tuning,
        port,
        links.clone(),
        &whitelist,
        &bypass,
        None,
        &runtime,
    );
    let probe_result = match build_xray_config_with_server_auto(&probe_input, server_auto.as_ref())
    {
        Ok(result) => result,
        Err(error) => return record_subscription_error(state, progress, error),
    };

    let resolution =
        resolve_refreshed_profile(state, &probe_result, existing_selected_tag.as_deref()).await;

    let selected_input = xray_build_input(
        &transport_tuning,
        port,
        links.clone(),
        &whitelist,
        &bypass,
        Some(resolution.tag.as_str()),
        &runtime,
    );
    let build_result =
        match build_xray_config_with_server_auto(&selected_input, server_auto.as_ref()) {
            Ok(result) => result,
            Err(error) => return record_subscription_error(state, progress, error),
        };

    progress.emit(
        SubscriptionProgressPhase::Validating,
        "Validating configuration",
    );
    if let Err(error) = write_config(state, build_result.config).await {
        return record_subscription_error(state, progress, error);
    }

    progress.emit(
        SubscriptionProgressPhase::Applying,
        "Applying configuration",
    );

    let was_running = state.xray_engine.is_running();

    cache::store(state, &source, links, server_auto);
    state.config.subscription_source = Some(source);
    state.config.selected_profile_tag = Some(resolution.tag);
    let mut capabilities = build_result.capabilities.clone();
    apply_runtime_capability_gates(
        &mut capabilities,
        state
            .xray_engine
            .cached_version()
            .map(str::to_owned)
            .as_deref(),
    );
    state.config.subscription_metadata = SubscriptionMetadata {
        last_update: Some(Utc::now()),
        profile_count: build_result.profile_count,
        last_error: None,
        capabilities,
        profile_selection_notice: resolution.notice,
    };

    if let Err(error) = store::save(&state.config_path, &state.config).map_err(store_error) {
        state.config.subscription_metadata.last_error = Some(error.user_message.clone());
        state.last_error = Some(error.clone());
        return flow_error(progress, error);
    }

    discovery::commit(state, download.announcement, &download.body);
    state.last_error = None;
    let metadata = state.config.subscription_metadata.clone();

    if was_running {
        state.engine_restart_requested = true;
    }

    // The terminal `Done` frame is sent by the actor once any post-command
    // restart has succeeded.
    vec![IpcResponse::Subscription { metadata }]
}

/// Installs a subscription from the given source (the only fetch besides Update).
pub async fn install_subscription(
    state: &mut InnerState,
    source: SubscriptionSource,
    progress: &Progress,
) -> Vec<IpcResponse> {
    run_subscription_flow(state, source, progress).await
}

/// Re-fetches the installed subscription from the stored source and refreshes the cache.
pub async fn update_subscription(state: &mut InnerState, progress: &Progress) -> Vec<IpcResponse> {
    let source = match state.config.subscription_source.clone() {
        Some(source) => source,
        None => {
            return vec![IpcResponse::err(ProxyError::new(
                IpcErrorKind::NotFound,
                "subscription.not_installed",
                "No subscription is installed",
            ))];
        }
    };

    run_subscription_flow(state, source, progress).await
}

/// Selects the active outbound profile tag and regenerates Xray config from the cache.
pub async fn select_profile(state: &mut InnerState, tag: String) -> Vec<IpcResponse> {
    if state.config.subscription_source.is_none() {
        return vec![IpcResponse::err(ProxyError::new(
            IpcErrorKind::NotFound,
            "subscription.not_installed",
            "No subscription is installed",
        ))];
    }
    let links = match cache::ensure_links(state).await {
        Ok(links) => links,
        Err(error) => return vec![IpcResponse::err(error)],
    };
    let build_result = match build_xray_config_from_links(state, &links, None) {
        Ok(result) => result,
        Err(error) => return vec![IpcResponse::err(error)],
    };

    if let Err(error) = validate_profile_selection(&build_result.capabilities, &tag) {
        return vec![IpcResponse::err(error)];
    }

    let was_running = state.xray_engine.is_running();

    let regen_result = match regenerate_xray_config_with_rules(
        state,
        &links,
        state.config.local_port,
        &state.config.whitelist,
        &state.config.bypass,
        &state.config.transport_tuning,
        Some(tag.as_str()),
    )
    .await
    {
        Ok(result) => result,
        Err(error) => return vec![IpcResponse::err(error)],
    };

    let xray_version = state.xray_engine.cached_version().map(str::to_owned);
    let mut capabilities = regen_result.capabilities;
    apply_runtime_capability_gates(&mut capabilities, xray_version.as_deref());

    state.config.selected_profile_tag = Some(tag);
    state.config.subscription_metadata.profile_count = regen_result.profile_count;
    state.config.subscription_metadata.capabilities = capabilities;
    state.config.subscription_metadata.profile_selection_notice = None;
    state.config.subscription_metadata.last_error = None;
    state.last_error = None;
    if let Err(error) = store::save(&state.config_path, &state.config).map_err(store_error) {
        state.config.subscription_metadata.last_error = Some(error.user_message.clone());
        state.last_error = Some(error.clone());
        return vec![IpcResponse::err(error)];
    }
    let metadata = state.config.subscription_metadata.clone();

    if was_running {
        state.engine_restart_requested = true;
    }

    vec![IpcResponse::Subscription { metadata }]
}

/// Removes the installed subscription, stops the engine, and disables system proxy.
pub async fn delete_subscription(state: &mut InnerState) -> Vec<IpcResponse> {
    if let Err(error) = crate::strategy::restore_active(state).await {
        state.last_error = Some(error.clone());
        return vec![IpcResponse::err(error)];
    }

    if state.xray_engine.is_running() || state.xray_engine.has_child_watch() {
        if let Err(error) = state.xray_engine.stop().await {
            let proxy_error = engine_error(error);
            state.last_error = Some(proxy_error.clone());
            return vec![IpcResponse::err(proxy_error)];
        }
        state.xray_engine.reap_if_exited();
    }

    if let Err(error) = fs::remove_file(&state.xray_config_path) {
        if error.kind() != ErrorKind::NotFound {
            let proxy_error = ProxyError::with_debug(
                IpcErrorKind::Internal,
                "config.cleanup_failed",
                "Failed to remove stale Xray configuration after deleting subscription",
                error.to_string(),
            );
            state.last_error = Some(proxy_error.clone());
            return vec![IpcResponse::err(proxy_error)];
        }
    }

    state.proxy_enabled = if state.strategy().mode() == proxy_core::ConnectionMode::Proxy {
        crate::ops::status::adapter_status(state.adapter())
            .await
            .map(|report| report.enabled)
            .unwrap_or(false)
    } else {
        false
    };
    state.config.clear_subscription();
    state.last_error = None;
    cache::clear(state);
    state.relay_announcement = None;

    if let Err(error) = store::save(&state.config_path, &state.config).map_err(store_error) {
        state.last_error = Some(error.clone());
        return vec![IpcResponse::err(error)];
    }

    vec![IpcResponse::ok()]
}
