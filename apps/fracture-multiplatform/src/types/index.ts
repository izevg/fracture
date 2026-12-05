export type {
  AndroidRuntimeConfig,
  AndroidTunStack,
  AppConfig,
  BuildInfo,
  BypassEntry,
  ConnectionMode,
  DesktopUpdate,
  DesktopUpdateError,
  EngineStatus,
  FeatureAvailability,
  FeatureScope,
  FeatureSource,
  FeatureState,
  IpcCommand,
  IpcErrorKind,
  IpcResponse,
  LogEvent,
  LogLevel,
  LogSource,
  LogTailRequest,
  LogTailResponse,
  MetricsSource,
  PathAvailability,
  PathProbeState,
  ProfileDescriptor,
  ProfileFeature,
  ProfileProtocol,
  ProfileSecurity,
  ProfileTransport,
  ProxyError,
  ProxyStatus,
  RuleKind,
  RuntimeMetricsSnapshot,
  ServiceState,
  ServiceStatus,
  StatusSnapshot,
  SubscriptionCapabilities,
  SubscriptionMetadata,
  SubscriptionProgress,
  SubscriptionProgressPhase,
  SubscriptionSource,
  TransportPathKind,
  TransportPathMetrics,
  TransportPathsSnapshot,
  TransportTuningConfig,
  TransportTuningProfile,
  TunnelSettings,
  TunnelDnsDegraded,
  TunnelStatus,
  VkAuthStatus,
  VkTurnTestResult,
  WhitelistEntry,
} from "./generated";

import type { BuildInfo } from "./generated/BuildInfo";
import type { ConnectMethodStatus } from "./generated/ConnectMethodStatus";
import type { RuntimeMetricsSnapshot } from "./generated/RuntimeMetricsSnapshot";
import type { OnboardingPersistence as GeneratedOnboardingPersistence } from "./generated/OnboardingPersistence";

export type {
  DesktopPermissionsStatus,
  FeatureVariant,
  MacosSettingsPane,
  TvPairingMode,
  TvPairingReceivedPayload,
  TvPairingSession,
  UpdateProgressEvent,
} from "./platformFeatures";

export type WizardStepId =
  | "welcome"
  | "permissions"
  | "subscription"
  | "profile"
  | "connect";

/** IPC onboarding fields plus UI-only wizard draft state. */
export type OnboardingPersistence = Omit<
  GeneratedOnboardingPersistence,
  "wizard_step"
> & {
  /** Wire stays `string`; UI narrows to `WizardStepId`. */
  wizard_step?: WizardStepId | (string & {}) | null;
  vpn_disclosure_accepted_at?: string | null;
  draft_subscription_source?: "url" | "body" | null;
  draft_subscription_url?: string | null;
  draft_subscription_body?: string | null;
  draft_port?: number | null;
  draft_pending_profile_tag?: string | null;
};

export type LogCursor = number;

export type MetricFreshness = "no_data" | "measuring" | "live" | "stale";

export interface MetricsHistoryPoint {
  ping_ms: number | null;
  rx_bps: number | null;
  tx_bps: number | null;
  sampled_at: number;
}

export type AndroidVpnMetricsSample = RuntimeMetricsSnapshot & {
  session_id: string;
  seq: number;
};

export type AppSurface = "desktop" | "mobile";

export type OnboardingPhase =
  | "welcome"
  | "permissions"
  | "subscription"
  | "profile"
  | "connect"
  | "complete";

export interface OnboardingReadiness {
  phase: OnboardingPhase;
  blockers: string[];
  recommended: string | null;
  has_subscription: boolean;
  has_supported_profile: boolean;
  permissions_ready: boolean;
  runtime_ready: boolean;
  completed_at?: string | null;
  dismissed_at?: string | null;
}

export type MobileVpnPhase = "not_available" | "experimental";

export type AndroidSettingsAction =
  | "app_details"
  | "app_notifications"
  | "battery_optimization_request"
  | "battery_optimization_settings"
  | "vpn_settings"
  | "request_notifications_permission"
  | "install_unknown_apps"
  | "manual";

export type OpenSettingsTarget =
  | "app_notifications"
  | "app_details"
  | "battery_request"
  | "battery_settings"
  | "vpn_settings"
  | "install_unknown_apps"
  | "system_settings"
  | "none";

export interface OpenSettingsResult {
  opened: OpenSettingsTarget;
  fallback_used: boolean;
}

export interface DeviceProfile {
  is_tv: boolean;
  has_touchscreen: boolean;
  sdk_int: number;
}

export type MobileSetupStepStatus =
  | "complete"
  | "incomplete"
  | "planned"
  | "manual"
  | "unknown";

export interface MobileSetupStep {
  id: string;
  title: string;
  description: string;
  status: MobileSetupStepStatus;
  recommended: boolean;
  action: AndroidSettingsAction | null;
}

export interface AndroidPermissionStatus {
  sdk_version: number;
  notifications_enabled: boolean | null;
  battery_optimization_ignored: boolean | null;
  can_install_packages?: boolean;
  installer_source?: "play_store" | "sideload" | "unknown";
}

export interface MobileRuntimeView {
  platform: string;
  vpn_phase: MobileVpnPhase;
  xray_integration: string;
  connection_mode?: import("./generated/ConnectionMode").ConnectionMode;
  message: string;
  setup_steps: MobileSetupStep[];
  /** Bundled libXray version when available (Android). */
  xray_version?: string | null;
}

export interface AndroidConfigPreview {
  profile_count: number;
  inbound_tag: string;
  inbound_protocol: string;
  skipped_errors: string[];
  capabilities?: import("./generated/SubscriptionCapabilities").SubscriptionCapabilities;
  selected_profile_tag?: string | null;
  profile_selection_notice?: string | null;
}

export interface AndroidSubscriptionInstallResult {
  preview: AndroidConfigPreview;
  stored: boolean;
  source_kind: "url" | "body";
}

export interface AndroidStoredSubscriptionView {
  preview: AndroidConfigPreview;
  port: number;
  source_kind: "url" | "body";
  capabilities?: import("./generated/SubscriptionCapabilities").SubscriptionCapabilities;
  selected_profile_tag?: string | null;
  profile_selection_notice?: string | null;
  stored: boolean;
}

/** BE-11: Android routing rules (hand-typed; SA follow-up: export via ts-rs). */
export interface AndroidRouting {
  whitelist: string[];
  bypass: string[];
  transport_tuning: import("./generated/TransportTuningConfig").TransportTuningConfig;
}

export interface SaveAndroidRoutingResult {
  requires_reconnect: boolean;
}

export interface XrayConfigPreviewView {
  config: Record<string, unknown>;
  capabilities: import("./generated/SubscriptionCapabilities").SubscriptionCapabilities;
  selected_profile_tag?: string | null;
}

export type AndroidVpnState =
  | "disconnected"
  | "preparing"
  | "connecting"
  | "connected"
  | "reconnecting"
  | "disconnecting"
  | "permission_denied"
  | "permission_required"
  | "revoked"
  | "another_vpn_active"
  | "no_subscription"
  | "xray_runtime_missing"
  | "error";

export interface AndroidVpnStatus {
  state: AndroidVpnState;
  message?: string | null;
  active_outbound?: string | null;
  listening: boolean;
  seq?: number;
  session_id?: string | null;
  connect_method?: ConnectMethodStatus | null;
}

export interface PrepareAndroidVpnResponse {
  granted: boolean;
  needs_user_action: boolean;
}

export type StatusLabel = "connected" | "disabled" | "error";

export type RecoveryHint =
  | "none"
  | "recovering"
  | "restart_engine"
  | "reapply_proxy"
  | "disable_proxy";

export interface StatusView {
  label: StatusLabel;
  snapshot: import("./generated/StatusSnapshot").StatusSnapshot;
  recovery_hint?: RecoveryHint | null;
  recovery_message?: string | null;
}

export interface RulesView {
  whitelist: import("./generated/WhitelistEntry").WhitelistEntry[];
  bypass: import("./generated/BypassEntry").BypassEntry[];
}

export interface RuleDelta {
  added: number;
  modified: number;
  removed: number;
}

export interface ApplySummary {
  whitelist: RuleDelta;
  bypass: RuleDelta;
  needs_xray_restart: boolean;
  updates_os_bypass: boolean;
}

export interface SubscriptionResult {
  metadata: import("./generated/SubscriptionMetadata").SubscriptionMetadata;
  phases: import("./generated/SubscriptionProgress").SubscriptionProgress[];
}

export type MacosDaemonStatus =
  | "not_registered"
  | "enabled"
  | "requires_approval"
  | "not_found"
  | "unsupported_os"
  | "unknown";

export interface MacosDaemonRegistrationView {
  status: MacosDaemonStatus;
  plist_name: string;
  message: string;
  legacy?: LegacyAccessProxyReport | null;
}

export interface MacosServiceFreshnessView {
  bundled_service_mtime_ms: number | null;
  installed_service_mtime_ms: number | null;
  stale: boolean;
  install_kind: MacosServiceInstallKind;
  service_build: BuildInfo | null;
  app_build: BuildInfo;
}

export type MacosServiceInstallKind =
  | "signed"
  | "unsigned_launchd"
  | "missing"
  | "unknown";

export interface LegacyAccessProxyReport {
  detected: boolean;
  launchd_loaded: boolean;
  plist_present: boolean;
  binary_present: boolean;
  socket_present: boolean;
  proxy_disabled_via_ipc: boolean;
  remediation?: string | null;
}

export interface NetworkDraft {
  local_port: number;
  managed_network_services: string[];
  manage_winhttp: boolean;
}

export interface SubscriptionDraft {
  sourceType: "url" | "local_file";
  url: string;
  localFile: string;
}

export type SubscriptionSourceUrl = Extract<
  import("./generated/SubscriptionSource").SubscriptionSource,
  { type: "url" }
>;
export type SubscriptionSourceLocalFile = Extract<
  import("./generated/SubscriptionSource").SubscriptionSource,
  { type: "local_file" }
>;
export type SubscriptionSourceInline = Extract<
  import("./generated/SubscriptionSource").SubscriptionSource,
  { type: "inline" }
>;
