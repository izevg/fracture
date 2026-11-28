use proxy_core::{
    apply_runtime_capability_gates, validate_bypass, validate_profile_selection,
    validate_transport_tuning_full, validate_whitelist, AppConfig, BypassEntry, IpcErrorKind,
    IpcResponse, ProxyError, SubscriptionSource, WhitelistEntry,
};

use crate::config::store;
use crate::error::store_error;
use crate::ops::connection;
use crate::state::InnerState;
use crate::subscription::apply::{build_xray_config_from_links, regenerate_xray_config_with_rules};
use crate::subscription::cache;

pub fn rules_changed(previous: &AppConfig, next: &AppConfig) -> bool {
    previous.local_port != next.local_port
        || previous.whitelist != next.whitelist
        || previous.bypass != next.bypass
        || previous.transport_tuning != next.transport_tuning
        || previous.selected_profile_tag != next.selected_profile_tag
}

pub fn redact_config_for_ui(mut config: AppConfig) -> AppConfig {
    if let Some(SubscriptionSource::Url { ref mut url }) = config.subscription_source {
        url.clear();
    }
    if let Some(SubscriptionSource::LocalFile { ref mut path }) = config.subscription_source {
        path.clear();
    }
    if let Some(SubscriptionSource::Inline { ref mut body }) = config.subscription_source {
        body.clear();
    }
    config
}

pub fn merge_preserved_subscription_source(existing: &AppConfig, incoming: &mut AppConfig) {
    let Some(existing_source) = existing.subscription_source.as_ref() else {
        return;
    };

    match incoming.subscription_source.as_ref() {
        None => {
            incoming.subscription_source = Some(existing_source.clone());
        }
        Some(incoming_source) => match (existing_source, incoming_source) {
            (
                SubscriptionSource::Url { url: existing_url },
                SubscriptionSource::Url { url: incoming_url },
            ) if incoming_url.trim().is_empty() && !existing_url.trim().is_empty() => {
                incoming.subscription_source = Some(SubscriptionSource::Url {
                    url: existing_url.clone(),
                });
            }
            (
                SubscriptionSource::Inline {
                    body: existing_body,
                },
                SubscriptionSource::Inline {
                    body: incoming_body,
                },
            ) if incoming_body.trim().is_empty() && !existing_body.trim().is_empty() => {
                incoming.subscription_source = Some(SubscriptionSource::Inline {
                    body: existing_body.clone(),
                });
            }
            _ => {}
        },
    }
}

fn source_change_error() -> ProxyError {
    ProxyError::with_kind(
        proxy_core::IpcErrorKind::InvalidInput,
        "subscription.source_change_requires_install",
        "The subscription source can only be changed by installing a subscription.",
    )
}

pub async fn persist_config_changes(
    state: &mut InnerState,
    mut new_config: AppConfig,
    refresh_adapter: bool,
) -> Result<bool, ProxyError> {
    new_config.xray_config_path = state.config.xray_config_path.clone();
    new_config.subscription_url_path = state.config.subscription_url_path.clone();
    if matches!(
        new_config.subscription_source,
        Some(SubscriptionSource::LocalFile { .. })
    ) {
        new_config.subscription_source = None;
    }
    merge_preserved_subscription_source(&state.config, &mut new_config);
    // Install/Update are the only way to change a configured source: the cached
    // links, metadata and xray config all belong to the current one.
    if state.config.subscription_source.is_some()
        && new_config.subscription_source != state.config.subscription_source
    {
        return Err(source_change_error());
    }

    validate_whitelist(&new_config.whitelist)?;
    validate_bypass(&new_config.bypass)?;

    let xray_version = state.xray_engine.cached_version().map(str::to_owned);

    // Built once from the cached links (no network except the one-time upgrade fetch).
    let preview_build = if state.config.subscription_source.is_some() {
        Some(match cache::ensure_links(state).await {
            Ok(links) => build_xray_config_from_links(state, &links, None).map(|r| (links, r)),
            Err(error) => Err(error),
        })
    } else {
        None
    };
    let subscription_capabilities = match &preview_build {
        Some(Ok((_, result))) => Some(result.capabilities.clone()),
        _ => None,
    };

    validate_transport_tuning_full(
        &new_config.transport_tuning,
        xray_version.as_deref(),
        subscription_capabilities.as_ref(),
    )?;

    if new_config.transport_tuning.profile != proxy_core::xray::tuning::TransportTuningProfile::Off
        && new_config.subscription_source.is_none()
    {
        return Err(ProxyError::new(
            IpcErrorKind::NotFound,
            "tuning.subscription_required",
            "Install a subscription before applying transport tuning presets.",
        ));
    }

    if new_config.subscription_source.is_none() && new_config.selected_profile_tag.is_some() {
        return Err(ProxyError::new(
            IpcErrorKind::NotFound,
            "profile.no_subscription",
            "Clear profile selection before saving without a subscription.",
        ));
    }

    if let Some(tag) = new_config.selected_profile_tag.as_deref() {
        match &preview_build {
            Some(Ok((_, build_result))) => {
                validate_profile_selection(&build_result.capabilities, tag)?
            }
            Some(Err(error)) => return Err(error.clone()),
            None => {
                return Err(ProxyError::new(
                    IpcErrorKind::NotFound,
                    "subscription.not_installed",
                    "No subscription is installed",
                ))
            }
        }
    }

    let needs_regen =
        state.config.subscription_source.is_some() && rules_changed(&state.config, &new_config);
    let was_running = state.xray_engine.is_running();

    let build_result = if let (true, Some(Ok((links, _)))) = (needs_regen, &preview_build) {
        Some(
            regenerate_xray_config_with_rules(
                state,
                links,
                new_config.local_port,
                &new_config.whitelist,
                &new_config.bypass,
                &new_config.transport_tuning,
                new_config.selected_profile_tag.as_deref(),
            )
            .await?,
        )
    } else if needs_regen {
        // Source configured but links unavailable: surface the real cause.
        return Err(match preview_build {
            Some(Err(error)) => error,
            _ => ProxyError::new(
                IpcErrorKind::NotFound,
                "subscription.not_installed",
                "No subscription is installed",
            ),
        });
    } else {
        None
    };

    state.config = new_config;

    if let Some(mut build_result) = build_result {
        apply_runtime_capability_gates(&mut build_result.capabilities, xray_version.as_deref());
        state.config.subscription_metadata.profile_count = build_result.profile_count;
        state.config.subscription_metadata.capabilities = build_result.capabilities;
        state.config.subscription_metadata.last_update = Some(chrono::Utc::now());
        state.config.subscription_metadata.last_error = None;
    }

    if refresh_adapter {
        state.refresh_proxy_adapter();
    }

    if let Err(error) = store::save(&state.config_path, &state.config).map_err(store_error) {
        state.last_error = Some(error.clone());
        return Err(error);
    }

    if was_running {
        state.engine_restart_requested = true;
    }

    state.last_error = None;
    Ok(was_running)
}

pub async fn save_config(state: &mut InnerState, config: AppConfig) -> Vec<IpcResponse> {
    let refresh_adapter = state.config.managed_network_services != config.managed_network_services
        || state.config.manage_winhttp != config.manage_winhttp;
    // A connected proxy is swapped over under one gate hold after the config is
    // saved; otherwise the adapter is simply rebuilt.
    let swap = refresh_adapter
        && state.proxy_enabled
        && !state.xray_runtime.is_tunnel()
        && !state.strategy().requires_desktop_session();
    match persist_config_changes(state, config, refresh_adapter && !swap).await {
        Ok(_) if swap => swap_connected_adapter(state).await,
        Ok(_) => vec![IpcResponse::ok()],
        Err(error) => vec![IpcResponse::err(error)],
    }
}

/// Restore (old adapter) -> publish new adapter -> re-enable, so services that
/// left the managed set are restored and new ones get a fresh baseline.
async fn swap_connected_adapter(state: &mut InnerState) -> Vec<IpcResponse> {
    let bypass = connection::enabled_bypass_values(&state.config.bypass);
    let result = connection::adapter_swap(
        state.adapter_holder(),
        state.proxy_snapshot_path(),
        state.build_proxy_adapter(),
        proxy_core::consts::net::LOOPBACK_HOST.into(),
        state.config.local_port,
        bypass,
    )
    .await;
    match result {
        Ok(()) => {
            state.proxy_enabled = true;
            vec![IpcResponse::ok()]
        }
        Err(error) => {
            let (os_error, still_enabled) = match error {
                connection::SwapError::Restore(error) => (error, true),
                connection::SwapError::Enable(connection::EnableError::Os(error)) => (error, false),
                connection::SwapError::Enable(connection::EnableError::Cancelled) => {
                    return vec![IpcResponse::err(ProxyError::new(
                        IpcErrorKind::Internal,
                        "engine.cancelled",
                        "Proxy re-enable cancelled by shutdown",
                    ))];
                }
            };
            state.proxy_enabled = still_enabled;
            let proxy_error = crate::error::os_proxy_error(os_error);
            state.last_error = Some(proxy_error.clone());
            vec![IpcResponse::err(proxy_error)]
        }
    }
}

pub async fn save_rules(
    state: &mut InnerState,
    whitelist: Vec<WhitelistEntry>,
    bypass: Vec<BypassEntry>,
) -> Vec<IpcResponse> {
    let mut config = state.config.clone();
    config.whitelist = whitelist;
    config.bypass = bypass;
    match persist_config_changes(state, config, false).await {
        Ok(_) => vec![IpcResponse::ok()],
        Err(error) => vec![IpcResponse::err(error)],
    }
}

pub async fn preview_xray_config(
    state: &mut InnerState,
    transport_tuning: Option<proxy_core::TransportTuningConfig>,
) -> Vec<IpcResponse> {
    let selected_profile_tag = state.config.selected_profile_tag.clone();
    let xray_version = state.xray_engine.cached_version().map(str::to_owned);
    let xray_version = xray_version.as_deref();
    let built = match cache::ensure_links(state).await {
        Ok(links) => build_xray_config_from_links(state, &links, transport_tuning.as_ref()),
        Err(error) => Err(error),
    };
    match built {
        Ok(mut build_result) => {
            apply_runtime_capability_gates(&mut build_result.capabilities, xray_version);
            vec![IpcResponse::XrayConfigPreview {
                config: proxy_core::xray::tuning::redact_xray_config(&build_result.config),
                capabilities: build_result.capabilities,
                selected_profile_tag,
            }]
        }
        Err(error) => {
            if let Some(capabilities) = error.capabilities {
                let mut capabilities = *capabilities;
                apply_runtime_capability_gates(&mut capabilities, xray_version);
                vec![IpcResponse::XrayConfigPreview {
                    config: serde_json::json!({}),
                    capabilities,
                    selected_profile_tag,
                }]
            } else {
                vec![IpcResponse::err(error)]
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redact_clears_inline_body() {
        let config = AppConfig {
            subscription_source: Some(SubscriptionSource::Inline {
                body: "secret".into(),
            }),
            ..Default::default()
        };
        let redacted = redact_config_for_ui(config);
        match redacted.subscription_source {
            Some(SubscriptionSource::Inline { body }) => assert!(body.is_empty()),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn merge_restores_redacted_inline() {
        let existing = AppConfig {
            subscription_source: Some(SubscriptionSource::Inline {
                body: "keep-me".into(),
            }),
            ..Default::default()
        };
        let mut incoming = AppConfig {
            subscription_source: Some(SubscriptionSource::Inline {
                body: String::new(),
            }),
            ..Default::default()
        };
        merge_preserved_subscription_source(&existing, &mut incoming);
        match incoming.subscription_source {
            Some(SubscriptionSource::Inline { body }) => assert_eq!(body, "keep-me"),
            other => panic!("unexpected {other:?}"),
        }
    }
}
