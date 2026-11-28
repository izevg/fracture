//! Subscription-wide capability aggregation, profile selection, and runtime gates.

use super::*;

/// Aggregates per-profile descriptors into subscription-wide capabilities.
pub fn aggregate_subscription_capabilities(
    profiles: Vec<ProfileDescriptor>,
    skipped_errors: Vec<String>,
) -> SubscriptionCapabilities {
    let supported_profile_count = profiles.iter().filter(|p| p.supported).count() as u32;
    let unsupported_profile_count = profiles.len() as u32 - supported_profile_count;

    let supported_profiles: Vec<&ProfileDescriptor> =
        profiles.iter().filter(|p| p.supported).collect();

    let profile_feature_set = |feature: ProfileFeature| -> bool {
        supported_profiles
            .iter()
            .any(|profile| profile.features.contains(&feature))
    };

    let has_supported_profiles = !supported_profiles.is_empty();

    let aggregate_features: Vec<FeatureAvailability> = ProfileFeature::ALL
        .iter()
        .map(|&feature| {
            aggregate_feature_availability(feature, profile_feature_set, has_supported_profiles)
        })
        .collect();

    let available_tuning_profiles =
        available_tuning_profiles_for_aggregate(&aggregate_features, has_supported_profiles);

    SubscriptionCapabilities {
        profiles,
        supported_profile_count,
        unsupported_profile_count,
        aggregate_features,
        available_tuning_profiles,
        skipped_errors,
    }
}

/// Returns tags of all supported profiles in stable catalog order.
pub fn supported_profile_tags(capabilities: &SubscriptionCapabilities) -> Vec<String> {
    capabilities
        .profiles
        .iter()
        .filter(|profile| profile.supported)
        .map(|profile| profile.tag.clone())
        .collect()
}

/// Returns the preferred supported profile tag: Reality first, else first supported.
pub fn preferred_supported_profile_tag(capabilities: &SubscriptionCapabilities) -> Option<String> {
    let supported: Vec<&ProfileDescriptor> = capabilities
        .profiles
        .iter()
        .filter(|profile| profile.supported)
        .collect();

    supported
        .iter()
        .find(|profile| profile.tag.starts_with("proxy-reality-"))
        .or_else(|| supported.first())
        .map(|profile| profile.tag.clone())
}

/// Validates that `tag` refers to a supported profile in `capabilities`.
pub fn validate_profile_selection(
    capabilities: &SubscriptionCapabilities,
    tag: &str,
) -> Result<(), ProxyError> {
    match capabilities
        .profiles
        .iter()
        .find(|profile| profile.tag == tag)
    {
        None => Err(ProxyError::new(
            IpcErrorKind::NotFound,
            "profile.not_found",
            "Selected profile was not found in the subscription",
        )),
        Some(profile) if !profile.supported => Err(ProxyError::new(
            IpcErrorKind::Unsupported,
            "profile.unsupported",
            "Selected profile is not supported on this platform",
        )),
        Some(_) => Ok(()),
    }
}

/// Resolves the effective profile tag from an optional user selection.
pub fn resolve_selected_profile_tag(
    capabilities: &SubscriptionCapabilities,
    requested: Option<&str>,
) -> SelectedProfileResolution {
    if let Some(tag) = requested {
        if validate_profile_selection(capabilities, tag).is_ok() {
            return SelectedProfileResolution {
                tag: tag.to_string(),
                fallback_applied: false,
                notice: None,
            };
        }
    }

    let tag = preferred_supported_profile_tag(capabilities).unwrap_or_default();
    let notice =
        requested.map(|_| format!("Selected profile is no longer available; switched to {tag}"));

    SelectedProfileResolution {
        tag,
        fallback_applied: true,
        notice,
    }
}

fn aggregate_feature_availability(
    feature: ProfileFeature,
    profile_feature_set: impl Fn(ProfileFeature) -> bool,
    has_supported_profiles: bool,
) -> FeatureAvailability {
    match feature {
        ProfileFeature::FlowVision
        | ProfileFeature::TransportXhttp
        | ProfileFeature::TransportWs
        | ProfileFeature::SecurityReality
        | ProfileFeature::SecurityTls => {
            if profile_feature_set(feature) {
                FeatureAvailability {
                    feature,
                    state: FeatureState::Available,
                    reason: None,
                    next_action: None,
                    source: FeatureSource::Profile,
                }
            } else if has_supported_profiles {
                FeatureAvailability {
                    feature,
                    state: FeatureState::RequiresProfile,
                    reason: Some(format!("no supported profile provides {feature:?}")),
                    next_action: Some("select a profile that supports this feature".to_string()),
                    source: FeatureSource::Profile,
                }
            } else {
                FeatureAvailability {
                    feature,
                    state: FeatureState::RequiresProfile,
                    reason: Some("import a subscription with supported profiles".to_string()),
                    next_action: Some("import subscription".to_string()),
                    source: FeatureSource::Subscription,
                }
            }
        }
        ProfileFeature::MaskingFinalmaskRuntime => finalmask_runtime_availability(feature),
        ProfileFeature::ClientFragmentDirect | ProfileFeature::CustomOverlay => {
            if has_supported_profiles {
                FeatureAvailability {
                    feature,
                    state: FeatureState::Available,
                    reason: None,
                    next_action: None,
                    source: FeatureSource::Subscription,
                }
            } else {
                FeatureAvailability {
                    feature,
                    state: FeatureState::RequiresProfile,
                    reason: Some("requires at least one supported profile".to_string()),
                    next_action: Some("import subscription".to_string()),
                    source: FeatureSource::Subscription,
                }
            }
        }
        ProfileFeature::RoutingRules => FeatureAvailability {
            feature,
            state: if has_supported_profiles {
                FeatureState::Available
            } else {
                FeatureState::RequiresProfile
            },
            reason: if has_supported_profiles {
                None
            } else {
                Some("routing rules require an active subscription".to_string())
            },
            next_action: if has_supported_profiles {
                None
            } else {
                Some("import subscription".to_string())
            },
            source: FeatureSource::Subscription,
        },
        ProfileFeature::TunPerApp | ProfileFeature::KillSwitch => FeatureAvailability {
            feature,
            state: FeatureState::RequiresPermission,
            reason: Some("requires platform VPN permission".to_string()),
            next_action: Some("grant vpn permission".to_string()),
            source: FeatureSource::Platform,
        },
    }
}

fn available_tuning_profiles_for_aggregate(
    aggregate_features: &[FeatureAvailability],
    has_supported_profiles: bool,
) -> Vec<String> {
    if !has_supported_profiles {
        return Vec::new();
    }

    let mut profiles = vec!["off".to_string(), "conservative".to_string()];

    if feature_is_available(aggregate_features, ProfileFeature::TransportXhttp) {
        profiles.push("xhttp_stream_up".to_string());
        profiles.push("xhttp_packet_up".to_string());
    }

    if feature_is_available(aggregate_features, ProfileFeature::ClientFragmentDirect) {
        profiles.push("fragment_experimental".to_string());
    }

    if feature_is_available(aggregate_features, ProfileFeature::CustomOverlay) {
        profiles.push("custom_json_overlay".to_string());
    }

    if feature_is_available(aggregate_features, ProfileFeature::MaskingFinalmaskRuntime) {
        profiles.push("finalmask_experimental".to_string());
    }

    profiles
}

fn finalmask_runtime_availability(feature: ProfileFeature) -> FeatureAvailability {
    FeatureAvailability {
        feature,
        state: FeatureState::RequiresRuntime,
        reason: Some(format!(
            "finalmask requires Xray {} or newer",
            crate::xray::tuning::FINALMASK_MIN_XRAY_VERSION
        )),
        next_action: Some("update xray runtime".to_string()),
        source: FeatureSource::Runtime,
    }
}

/// Applies runtime-dependent gates (e.g. finalmask Xray version) to aggregated capabilities.
pub fn apply_runtime_capability_gates(
    capabilities: &mut SubscriptionCapabilities,
    xray_version: Option<&str>,
) {
    if capabilities.supported_profile_count == 0 {
        return;
    }

    if !crate::xray::tuning::supports_finalmask_preset(xray_version) {
        return;
    }

    if let Some(entry) = capabilities
        .aggregate_features
        .iter_mut()
        .find(|entry| entry.feature == ProfileFeature::MaskingFinalmaskRuntime)
    {
        *entry = FeatureAvailability {
            feature: ProfileFeature::MaskingFinalmaskRuntime,
            state: FeatureState::Available,
            reason: None,
            next_action: None,
            source: FeatureSource::Runtime,
        };
    }

    let finalmask = "finalmask_experimental".to_string();
    if !capabilities.available_tuning_profiles.contains(&finalmask) {
        capabilities.available_tuning_profiles.push(finalmask);
    }
}

/// Upgrades platform features that depend on granted VPN permission (mobile).
pub fn apply_platform_vpn_permission_gates(
    capabilities: &mut SubscriptionCapabilities,
    vpn_permission_granted: bool,
) {
    if !vpn_permission_granted || capabilities.supported_profile_count == 0 {
        return;
    }

    for entry in capabilities.aggregate_features.iter_mut() {
        if matches!(
            entry.feature,
            ProfileFeature::TunPerApp | ProfileFeature::KillSwitch
        ) {
            *entry = FeatureAvailability {
                feature: entry.feature,
                state: FeatureState::Available,
                reason: None,
                next_action: None,
                source: FeatureSource::Platform,
            };
        }
    }
}

fn feature_is_available(
    aggregate_features: &[FeatureAvailability],
    feature: ProfileFeature,
) -> bool {
    aggregate_features
        .iter()
        .any(|entry| entry.feature == feature && entry.state == FeatureState::Available)
}
