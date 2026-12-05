//! Actor command routing: which [`IpcCommand`]s mutate actor-owned state.

use proxy_core::{ConnectionMode, IpcCommand};

/// Commands that mutate or read actor-owned state. `GetStatus`, `GetMetrics`
/// and `TailLogs` are served by the handler from the status watch and never
/// reach the actor, so they are unrepresentable here.
pub(super) enum ActorOp {
    Disable,
    RestartEngine,
    InstallSubscription {
        source: proxy_core::SubscriptionSource,
    },
    UpdateSubscription,
    SelectProfile {
        tag: String,
    },
    DeleteSubscription,
    GetConfig,
    SaveConfig {
        config: Box<proxy_core::AppConfig>,
    },
    GetRules,
    SaveRules {
        whitelist: Vec<proxy_core::WhitelistEntry>,
        bypass: Vec<proxy_core::BypassEntry>,
    },
    PreviewXrayConfig {
        transport_tuning: Option<proxy_core::TransportTuningConfig>,
    },
    SaveVkAuthToken {
        access_token: String,
        user_id: Option<String>,
        expires_in_secs: Option<u64>,
    },
    ClearVkAuthToken,
    /// Internal: the session's quality collapsed (canon.connect-carousel C7).
    /// Raised only by the test hook; the actor's own poll calls the handler directly.
    #[cfg(any(test, feature = "test-hooks"))]
    ConnectQualityCollapsed {
        /// Skip the 5 minute cooldown (the per-session cap still applies).
        cooldown_elapsed: bool,
    },
}

/// Enable parks its reply until xray listens, so it is not a plain [`ActorOp`].
pub(super) enum ActorRequest {
    /// `None` = the configured connection mode; `EnableProxy` is always `Proxy`.
    Enable {
        mode: Option<ConnectionMode>,
        allow_relay_fallback: bool,
        preferred_binding_id: Option<String>,
    },
    Op(ActorOp),
}

impl TryFrom<IpcCommand> for ActorRequest {
    type Error = IpcCommand;

    fn try_from(command: IpcCommand) -> Result<Self, IpcCommand> {
        match command {
            IpcCommand::EnableProxy => Ok(Self::Enable {
                mode: Some(ConnectionMode::Proxy),
                allow_relay_fallback: false,
                preferred_binding_id: None,
            }),
            IpcCommand::Connect {
                mode,
                allow_relay_fallback,
                preferred_binding_id,
            } => Ok(Self::Enable {
                mode,
                allow_relay_fallback: allow_relay_fallback.unwrap_or_default()
                    || preferred_binding_id.is_some(),
                preferred_binding_id: preferred_binding_id
                    .map(|id| id.trim().to_owned())
                    .filter(|id| !id.is_empty()),
            }),
            other => ActorOp::try_from(other).map(Self::Op),
        }
    }
}

impl TryFrom<IpcCommand> for ActorOp {
    type Error = IpcCommand;

    fn try_from(command: IpcCommand) -> Result<Self, IpcCommand> {
        Ok(match command {
            IpcCommand::DisableProxy | IpcCommand::Disconnect => Self::Disable,
            IpcCommand::RestartEngine => Self::RestartEngine,
            IpcCommand::InstallSubscription { source } => Self::InstallSubscription { source },
            IpcCommand::UpdateSubscription => Self::UpdateSubscription,
            IpcCommand::SelectProfile { tag } => Self::SelectProfile { tag },
            IpcCommand::DeleteSubscription => Self::DeleteSubscription,
            IpcCommand::GetConfig => Self::GetConfig,
            IpcCommand::SaveConfig { config } => Self::SaveConfig {
                config: Box::new(config),
            },
            IpcCommand::GetRules => Self::GetRules,
            IpcCommand::SaveRules { whitelist, bypass } => Self::SaveRules { whitelist, bypass },
            IpcCommand::PreviewXrayConfig { transport_tuning } => {
                Self::PreviewXrayConfig { transport_tuning }
            }
            IpcCommand::SaveVkAuthToken {
                access_token,
                user_id,
                expires_in_secs,
            } => Self::SaveVkAuthToken {
                access_token,
                user_id,
                expires_in_secs,
            },
            IpcCommand::ClearVkAuthToken => Self::ClearVkAuthToken,
            other @ (IpcCommand::GetStatus
            | IpcCommand::GetMetrics
            | IpcCommand::GetMetricsHistory
            | IpcCommand::GetTransportPaths { .. }
            | IpcCommand::CompareTransportPaths { .. }
            | IpcCommand::TailLogs { .. }
            | IpcCommand::GetVkAuthStatus
            | IpcCommand::TestVkTurnCredentials
            | IpcCommand::EnableProxy
            | IpcCommand::Connect { .. }) => return Err(other),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enable_options(command: IpcCommand) -> (Option<ConnectionMode>, bool, Option<String>) {
        match ActorRequest::try_from(command) {
            Ok(ActorRequest::Enable {
                mode,
                allow_relay_fallback,
                preferred_binding_id,
            }) => (mode, allow_relay_fallback, preferred_binding_id),
            _ => panic!("expected an Enable request"),
        }
    }

    #[test]
    fn connect_without_mode_keeps_the_persisted_mode() {
        assert_eq!(
            enable_options(IpcCommand::Connect {
                mode: None,
                allow_relay_fallback: None,
                preferred_binding_id: None,
            }),
            (None, false, None),
        );
    }

    #[test]
    fn legacy_enable_proxy_is_always_proxy() {
        assert_eq!(
            enable_options(IpcCommand::EnableProxy),
            (Some(ConnectionMode::Proxy), false, None),
        );
    }

    #[test]
    fn connect_honors_explicit_relay_consent_for_the_requested_mode() {
        let command = IpcCommand::Connect {
            mode: Some(ConnectionMode::Proxy),
            allow_relay_fallback: Some(true),
            preferred_binding_id: Some("vk-turn-fvds1".to_string()),
        };

        let options = enable_options(command);

        assert_eq!(
            options,
            (
                Some(ConnectionMode::Proxy),
                true,
                Some("vk-turn-fvds1".to_string())
            )
        );
    }
}
