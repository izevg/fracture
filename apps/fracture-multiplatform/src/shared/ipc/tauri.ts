import { addPluginListener, invoke, isTauri } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

import { DESKTOP_UPDATE_NOTICE_EVENT } from "@/shared/constants";

import type {
  AndroidVpnStatus,
  AppConfig,
  AppSurface,
  ApplySummary,
  AndroidConfigPreview,
  AndroidRouting,
  AndroidStoredSubscriptionView,
  SaveAndroidRoutingResult,
  AndroidSubscriptionInstallResult,
  AndroidPermissionStatus,
  AndroidSettingsAction,
  DeviceProfile,
  DesktopUpdate,
  DesktopPermissionsStatus,
  OpenSettingsResult,
  LogCursor,
  LogLevel,
  LogSource,
  LogTailResponse,
  MacosDaemonRegistrationView,
  MacosSettingsPane,
  BuildInfo,
  MacosServiceFreshnessView,
  MobileRuntimeView,
  OnboardingPersistence,
  PrepareAndroidVpnResponse,
  AndroidVpnMetricsSample,
  RuntimeMetricsSnapshot,
  RulesView,
  StatusView,
  SubscriptionMetadata,
  SubscriptionProgress,
  SubscriptionResult,
  TransportPathsSnapshot,
  TransportTuningConfig,
  TvPairingMode,
  TvPairingReceivedPayload,
  TvPairingSession,
  UpdateProgressEvent,
  VkAuthStatus,
  VkTurnTestResult,
  XrayConfigPreviewView,
} from "@/types";

const ANDROID_VPN_PLUGIN = "android-vpn";
const ANDROID_SETTINGS_PLUGIN = "android-settings";

function useMockIpc(): boolean {
  // DEV + define gate: prod build folds both to false so Rollup can DCE the import.
  return import.meta.env.DEV && Boolean(__MOCK_IPC__) && !isTauri();
}

function wrapListener<T>(
  name: string,
  handler: (payload: T) => void,
): (payload: T) => void {
  return (payload) => {
    try {
      handler(payload);
    } catch (error) {
      console.warn(`[fracture] ${name} handler failed`, error);
    }
  };
}

async function mockApi() {
  if (!(import.meta.env.DEV && __MOCK_IPC__)) {
    throw new Error("Mock IPC is disabled outside vite serve");
  }
  return import("./mock");
}

export async function getAppSurface(): Promise<AppSurface> {
  if (useMockIpc()) {
    return (await mockApi()).getAppSurface();
  }
  return invoke<AppSurface>("get_app_surface");
}

export async function getMobileRuntimeStatus(): Promise<MobileRuntimeView> {
  if (useMockIpc()) {
    return (await mockApi()).getMobileRuntimeStatus();
  }
  return invoke<MobileRuntimeView>("get_mobile_runtime_status");
}

export async function getMobileOnboarding(): Promise<OnboardingPersistence> {
  if (useMockIpc()) {
    return (await mockApi()).getMobileOnboarding();
  }
  return invoke<OnboardingPersistence>("get_mobile_onboarding");
}

export async function saveMobileOnboarding(
  state: OnboardingPersistence,
): Promise<void> {
  if (useMockIpc()) {
    return (await mockApi()).saveMobileOnboarding(state);
  }
  return invoke("save_mobile_onboarding", { state });
}

export async function getAndroidPermissionStatus(): Promise<AndroidPermissionStatus> {
  if (useMockIpc()) {
    return (await mockApi()).getAndroidPermissionStatus();
  }
  return invoke<AndroidPermissionStatus>("get_android_permission_status");
}

export async function openMacosSettings(pane: MacosSettingsPane): Promise<void> {
  if (useMockIpc()) return (await mockApi()).openMacosSettings(pane);
  return invoke("open_macos_settings", { pane });
}

export async function getDesktopPermissionsStatus(): Promise<DesktopPermissionsStatus> {
  if (useMockIpc()) return (await mockApi()).getDesktopPermissionsStatus();
  return invoke<DesktopPermissionsStatus>("get_desktop_permissions_status");
}

export async function startTvPairing(mode: TvPairingMode): Promise<TvPairingSession> {
  if (useMockIpc()) return (await mockApi()).startTvPairing(mode);
  return invoke<TvPairingSession>("start_tv_pairing", { mode });
}

export async function stopTvPairing(): Promise<void> {
  if (useMockIpc()) return (await mockApi()).stopTvPairing();
  return invoke("stop_tv_pairing");
}

export async function getTvPairingStatus(): Promise<TvPairingSession | null> {
  if (useMockIpc()) return (await mockApi()).getTvPairingStatus();
  return invoke<TvPairingSession | null>("get_tv_pairing_status");
}

export async function onTvPairingReceived(
  cb: (payload: TvPairingReceivedPayload) => void,
): Promise<UnlistenFn> {
  const event = "tv-pairing-received";
  const handler = wrapListener(event, cb);
  if (useMockIpc()) return (await mockApi()).onTvPairingReceived(handler);
  return listen<TvPairingReceivedPayload>(event, ({ payload }) => handler(payload));
}

export async function openAndroidSettings(
  action: AndroidSettingsAction,
): Promise<OpenSettingsResult> {
  if (useMockIpc()) {
    return (await mockApi()).openAndroidSettings(action);
  }
  return invoke<OpenSettingsResult>("open_android_settings", { action });
}

export async function getDeviceProfile(): Promise<DeviceProfile> {
  if (useMockIpc()) {
    return (await mockApi()).getDeviceProfile();
  }
  return invoke<DeviceProfile>("get_device_profile");
}

export async function listenAndroidPermissionStatusChanged(
  handler: (status: AndroidPermissionStatus) => void,
): Promise<UnlistenFn> {
  if (useMockIpc()) {
    return (await mockApi()).listenAndroidPermissionStatusChanged(handler);
  }
  try {
    const listener = await addPluginListener<AndroidPermissionStatus>(
      ANDROID_SETTINGS_PLUGIN,
      "permissionStatusChanged",
      wrapListener("permissionStatusChanged", handler),
    );
    return () => {
      void listener.unregister();
    };
  } catch (error) {
    console.warn(
      "[fracture] android-settings permissionStatusChanged listener failed",
      error,
    );
    return () => {};
  }
}

export async function previewAndroidXrayConfig(args: {
  subscriptionBody?: string;
  subscriptionUrl?: string;
  port?: number;
}): Promise<AndroidConfigPreview> {
  if (useMockIpc()) {
    return (await mockApi()).previewAndroidXrayConfig(args);
  }
  return invoke<AndroidConfigPreview>("preview_android_xray_config", args);
}

export async function installAndroidSubscription(args: {
  subscriptionBody?: string;
  subscriptionUrl?: string;
  port?: number;
}): Promise<AndroidSubscriptionInstallResult> {
  if (useMockIpc()) {
    return (await mockApi()).installAndroidSubscription(args);
  }
  return invoke<AndroidSubscriptionInstallResult>(
    "install_android_subscription",
    args,
  );
}

export async function getStoredAndroidSubscription(): Promise<AndroidStoredSubscriptionView | null> {
  if (useMockIpc()) {
    return (await mockApi()).getStoredAndroidSubscription();
  }
  return invoke<AndroidStoredSubscriptionView | null>(
    "get_stored_android_subscription",
  );
}

/** Passive consent check — never shows the system dialog. */
export async function checkAndroidVpnPermission(): Promise<PrepareAndroidVpnResponse> {
  if (useMockIpc()) {
    return (await mockApi()).checkAndroidVpnPermission();
  }
  return invoke<PrepareAndroidVpnResponse>("check_android_vpn_permission");
}

export async function getAndroidRouting(): Promise<AndroidRouting> {
  if (useMockIpc()) {
    return (await mockApi()).getAndroidRouting();
  }
  return invoke<AndroidRouting>("get_android_routing");
}

export async function saveAndroidRouting(
  routing: AndroidRouting,
): Promise<SaveAndroidRoutingResult> {
  if (useMockIpc()) {
    return (await mockApi()).saveAndroidRouting(routing);
  }
  return invoke<SaveAndroidRoutingResult>("save_android_routing", { routing });
}

/** Launches the system consent dialog — explicit user tap only. */
export async function prepareAndroidVpn(): Promise<PrepareAndroidVpnResponse> {
  if (useMockIpc()) {
    return (await mockApi()).prepareAndroidVpn();
  }
  return invoke<PrepareAndroidVpnResponse>("prepare_android_vpn");
}

export async function startAndroidVpn(
  allowRelayFallback?: boolean,
): Promise<AndroidVpnStatus> {
  if (useMockIpc()) {
    return (await mockApi()).startAndroidVpn();
  }
  return allowRelayFallback === undefined
    ? invoke<AndroidVpnStatus>("start_android_vpn")
    : invoke<AndroidVpnStatus>("start_android_vpn", { allowRelayFallback });
}

export async function stopAndroidVpn(): Promise<AndroidVpnStatus> {
  if (useMockIpc()) {
    return (await mockApi()).stopAndroidVpn();
  }
  return invoke<AndroidVpnStatus>("stop_android_vpn");
}

export async function getAndroidVpnStatus(): Promise<AndroidVpnStatus> {
  if (useMockIpc()) {
    return (await mockApi()).getAndroidVpnStatus();
  }
  return invoke<AndroidVpnStatus>("get_android_vpn_status");
}

export async function listenAndroidVpnStatusChanged(
  handler: (status: AndroidVpnStatus) => void,
): Promise<UnlistenFn> {
  if (useMockIpc()) {
    return (await mockApi()).listenAndroidVpnStatusChanged(handler);
  }
  try {
    const listener = await addPluginListener<AndroidVpnStatus>(
      ANDROID_VPN_PLUGIN,
      "vpnStatusChanged",
      wrapListener("vpnStatusChanged", handler),
    );
    return () => {
      void listener.unregister();
    };
  } catch (error) {
    console.warn(
      "[fracture] android-vpn vpnStatusChanged listener failed",
      error,
    );
    return () => {};
  }
}

export async function onAndroidVpnMetrics(
  handler: (sample: AndroidVpnMetricsSample) => void,
): Promise<UnlistenFn> {
  if (useMockIpc()) {
    return (await mockApi()).onAndroidVpnMetrics(handler);
  }
  try {
    const listener = await addPluginListener<AndroidVpnMetricsSample>(
      ANDROID_VPN_PLUGIN,
      "vpnMetricsSample",
      wrapListener("vpnMetricsSample", handler),
    );
    return () => {
      void listener.unregister();
    };
  } catch (error) {
    console.warn(
      "[fracture] android-vpn vpnMetricsSample listener failed",
      error,
    );
    throw error;
  }
}

export async function previewXrayConfig(
  transportTuning?: TransportTuningConfig,
): Promise<XrayConfigPreviewView> {
  if (useMockIpc()) {
    return (await mockApi()).previewXrayConfig(transportTuning);
  }
  return invoke<XrayConfigPreviewView>("preview_xray_config", {
    transportTuning,
  });
}

export async function getStatus(): Promise<StatusView> {
  if (useMockIpc()) {
    return (await mockApi()).getStatus();
  }
  return invoke<StatusView>("get_status");
}

export async function disableProxy(): Promise<void> {
  if (useMockIpc()) {
    return (await mockApi()).disableProxy();
  }
  return invoke("disable_proxy");
}

/**
 * Start the configured connection mode with the optional consent for relay fallback.
 * Unsupported modes reject with a typed `unsupported` error.
 */
export async function connect(
  allowRelayFallback?: boolean,
  preferredBindingId?: string | null,
): Promise<void> {
  if (useMockIpc()) {
    return (await mockApi()).connect(allowRelayFallback, preferredBindingId);
  }
  const payload: {
    allowRelayFallback?: boolean;
    preferredBindingId?: string | null;
  } = {};
  if (allowRelayFallback !== undefined) {
    payload.allowRelayFallback = allowRelayFallback;
  }
  if (preferredBindingId !== undefined) {
    payload.preferredBindingId = preferredBindingId;
  }
  return Object.keys(payload).length === 0
    ? invoke("connect")
    : invoke("connect", payload);
}

export async function getAllowRelayFallback(): Promise<boolean> {
  if (useMockIpc()) {
    return (await mockApi()).getAllowRelayFallback();
  }
  return invoke("get_allow_relay_fallback");
}

export async function setAllowRelayFallback(enabled: boolean): Promise<void> {
  if (useMockIpc()) {
    return (await mockApi()).setAllowRelayFallback(enabled);
  }
  return invoke("set_allow_relay_fallback", { enabled });
}

export async function disconnect(): Promise<void> {
  if (useMockIpc()) {
    return (await mockApi()).disconnect();
  }
  return invoke("disable_proxy");
}

export async function getConfig(): Promise<AppConfig> {
  if (useMockIpc()) {
    return (await mockApi()).getConfig();
  }
  return invoke<AppConfig>("get_config");
}

export async function saveConfig(config: AppConfig): Promise<void> {
  if (useMockIpc()) {
    return (await mockApi()).saveConfig(config);
  }
  return invoke("save_config", { config });
}

export async function getRules(): Promise<RulesView> {
  if (useMockIpc()) {
    return (await mockApi()).getRules();
  }
  return invoke<RulesView>("get_rules");
}

export async function saveRules(
  whitelist: RulesView["whitelist"],
  bypass: RulesView["bypass"],
): Promise<void> {
  if (useMockIpc()) {
    return (await mockApi()).saveRules(whitelist, bypass);
  }
  return invoke("save_rules", { whitelist, bypass });
}

export async function installSubscription(args: {
  url?: string | null;
  localFile?: string | null;
}): Promise<SubscriptionResult> {
  if (useMockIpc()) {
    return (await mockApi()).installSubscription(args);
  }
  return invoke<SubscriptionResult>("install_subscription", args);
}

export async function updateSubscription(): Promise<SubscriptionResult> {
  if (useMockIpc()) {
    return (await mockApi()).updateSubscription();
  }
  return invoke<SubscriptionResult>("update_subscription");
}

export async function selectProfile(tag: string): Promise<SubscriptionMetadata> {
  if (useMockIpc()) {
    return (await mockApi()).selectProfile(tag);
  }
  return invoke<SubscriptionMetadata>("select_profile", { tag });
}

export async function selectAndroidProfile(
  tag: string,
): Promise<AndroidConfigPreview> {
  if (useMockIpc()) {
    return (await mockApi()).selectAndroidProfile(tag);
  }
  return invoke<AndroidConfigPreview>("select_android_profile", { tag });
}

export async function deleteSubscription(): Promise<void> {
  if (useMockIpc()) {
    return (await mockApi()).deleteSubscription();
  }
  return invoke("delete_subscription");
}

export async function deleteAndroidSubscription(): Promise<void> {
  if (useMockIpc()) {
    return (await mockApi()).deleteAndroidSubscription();
  }
  return invoke("delete_android_subscription");
}

export async function updateAndroidSubscription(): Promise<AndroidSubscriptionInstallResult> {
  if (useMockIpc()) {
    return (await mockApi()).updateAndroidSubscription();
  }
  return invoke<AndroidSubscriptionInstallResult>("update_android_subscription");
}

export async function computeApplySummary(
  current: RulesView,
  proposed: RulesView,
): Promise<ApplySummary> {
  if (useMockIpc()) {
    return (await mockApi()).computeApplySummary(current, proposed);
  }
  return invoke<ApplySummary>("compute_apply_summary", { current, proposed });
}

export async function openLogs(): Promise<void> {
  if (useMockIpc()) {
    return (await mockApi()).openLogs();
  }
  return invoke("open_logs");
}

function buildLogTailInvokeArgs(args?: {
  afterId?: LogCursor | null;
  limit?: number;
  sources?: LogSource[];
  levels?: LogLevel[];
}) {
  const payload: {
    afterId?: LogCursor;
    limit?: number;
    sources?: LogSource[];
    levels?: LogLevel[];
  } = {};

  if (args?.afterId != null) {
    payload.afterId = args.afterId;
  }
  if (typeof args?.limit === "number") {
    payload.limit = args.limit;
  }
  if (args?.sources && args.sources.length > 0) {
    payload.sources = args.sources;
  }
  if (args?.levels && args.levels.length > 0) {
    payload.levels = args.levels;
  }

  return payload;
}

export async function tailLogs(args?: {
  afterId?: LogCursor | null;
  limit?: number;
  sources?: LogSource[];
  levels?: LogLevel[];
}): Promise<LogTailResponse> {
  if (useMockIpc()) {
    return (await mockApi()).tailLogs(args);
  }
  return invoke<LogTailResponse>("tail_logs", buildLogTailInvokeArgs(args));
}

export async function getAndroidVpnLogs(args?: {
  afterId?: LogCursor | null;
  limit?: number;
  sources?: LogSource[];
  levels?: LogLevel[];
}): Promise<LogTailResponse> {
  if (useMockIpc()) {
    return (await mockApi()).getAndroidVpnLogs(args);
  }
  return invoke<LogTailResponse>(
    "get_android_vpn_logs",
    buildLogTailInvokeArgs(args),
  );
}

export async function getMetrics(): Promise<RuntimeMetricsSnapshot> {
  if (useMockIpc()) {
    return (await mockApi()).getMetrics();
  }
  return invoke<RuntimeMetricsSnapshot>("get_metrics");
}

export async function getMetricsHistory(): Promise<RuntimeMetricsSnapshot[]> {
  if (useMockIpc()) {
    return (await mockApi()).getMetricsHistory();
  }
  return invoke<RuntimeMetricsSnapshot[]>("get_metrics_history");
}

export async function getTransportPaths(
  allowRelayFallback?: boolean,
): Promise<TransportPathsSnapshot> {
  if (useMockIpc()) {
    return (await mockApi()).getTransportPaths(allowRelayFallback);
  }
  return invoke<TransportPathsSnapshot>(
    "get_transport_paths",
    allowRelayFallback === undefined ? undefined : { allowRelayFallback },
  );
}

export async function compareTransportPaths(
  allowRelayFallback?: boolean,
): Promise<TransportPathsSnapshot> {
  if (useMockIpc()) {
    return (await mockApi()).compareTransportPaths(allowRelayFallback);
  }
  return invoke<TransportPathsSnapshot>(
    "compare_transport_paths",
    allowRelayFallback === undefined ? undefined : { allowRelayFallback },
  );
}

export async function getAndroidVpnMetrics(): Promise<RuntimeMetricsSnapshot> {
  if (useMockIpc()) {
    return (await mockApi()).getAndroidVpnMetrics();
  }
  return invoke<RuntimeMetricsSnapshot>("get_android_vpn_metrics");
}

/** Plugin ring of recent samples (oldest first); seeds the chart on mount. */
export async function getAndroidVpnMetricsHistory(): Promise<
  AndroidVpnMetricsSample[]
> {
  if (useMockIpc()) {
    return (await mockApi()).getAndroidVpnMetricsHistory();
  }
  return invoke<AndroidVpnMetricsSample[]>("get_android_vpn_metrics_history");
}

export async function getAndroidTransportPaths(
  allowRelayFallback?: boolean,
): Promise<TransportPathsSnapshot> {
  if (useMockIpc()) {
    return (await mockApi()).getAndroidTransportPaths(allowRelayFallback);
  }
  return invoke<TransportPathsSnapshot>(
    "get_android_transport_paths",
    allowRelayFallback === undefined ? undefined : { allowRelayFallback },
  );
}

export async function compareAndroidTransportPaths(
  allowRelayFallback?: boolean,
): Promise<TransportPathsSnapshot> {
  if (useMockIpc()) {
    return (await mockApi()).compareAndroidTransportPaths(allowRelayFallback);
  }
  return invoke<TransportPathsSnapshot>(
    "compare_android_transport_paths",
    allowRelayFallback === undefined ? undefined : { allowRelayFallback },
  );
}

export async function getMacosDaemonStatus(): Promise<MacosDaemonRegistrationView> {
  if (useMockIpc()) {
    return (await mockApi()).getMacosDaemonStatus();
  }
  return invoke<MacosDaemonRegistrationView>("get_macos_daemon_status");
}

export async function upgradeMacosService(): Promise<boolean> {
  if (useMockIpc()) {
    return (await mockApi()).upgradeMacosService();
  }
  const reconnected = await invoke<unknown>("upgrade_macos_service");
  if (typeof reconnected !== "boolean") {
    throw new Error("Invalid service upgrade response");
  }
  return reconnected;
}

export async function getMacosServiceFreshness(): Promise<MacosServiceFreshnessView> {
  if (useMockIpc()) {
    return (await mockApi()).getMacosServiceFreshness();
  }
  return invoke<MacosServiceFreshnessView>("get_macos_service_freshness");
}

/** Build identity of this tray app. Failure degrades to `null` (shown as unavailable). */
export async function getAppBuild(): Promise<BuildInfo | null> {
  if (useMockIpc()) {
    return (await mockApi()).getAppBuild();
  }
  try {
    return await invoke<BuildInfo>("get_app_build");
  } catch (err) {
    console.warn("[fracture] get_app_build failed; build shown as unavailable", err);
    return null;
  }
}

export async function restartEngine(): Promise<void> {
  if (useMockIpc()) {
    return (await mockApi()).restartEngine();
  }
  return invoke("restart_engine");
}

export async function registerMacosDaemon(): Promise<MacosDaemonRegistrationView> {
  if (useMockIpc()) {
    return (await mockApi()).registerMacosDaemon();
  }
  return invoke<MacosDaemonRegistrationView>("register_macos_daemon");
}

export async function installUnsignedMacosDaemon(): Promise<MacosDaemonRegistrationView> {
  if (useMockIpc()) {
    return (await mockApi()).installUnsignedMacosDaemon();
  }
  return invoke<MacosDaemonRegistrationView>("install_unsigned_macos_daemon");
}

export async function unregisterMacosDaemon(): Promise<void> {
  if (useMockIpc()) {
    return (await mockApi()).unregisterMacosDaemon();
  }
  return invoke("unregister_macos_daemon");
}

export async function openMacosLoginItemsSettings(): Promise<void> {
  if (useMockIpc()) {
    return (await mockApi()).openMacosLoginItemsSettings();
  }
  return invoke("open_macos_login_items_settings");
}

export async function openWindowsServices(): Promise<void> {
  if (useMockIpc()) {
    return (await mockApi()).openWindowsServices();
  }
  return invoke("open_windows_services");
}

export async function listenStatusUpdated(
  handler: (status: StatusView) => void,
): Promise<UnlistenFn> {
  if (useMockIpc()) {
    return (await mockApi()).listenStatusUpdated(handler);
  }
  return listen<StatusView>("status-updated", (event) => {
    wrapListener("status-updated", handler)(event.payload);
  });
}

export interface SettingsWindowVisibilityPayload {
  visible: boolean;
}

export async function listenSettingsWindowVisibility(
  handler: (payload: SettingsWindowVisibilityPayload) => void,
): Promise<UnlistenFn> {
  if (useMockIpc()) {
    return (await mockApi()).listenSettingsWindowVisibility(handler);
  }
  return listen<SettingsWindowVisibilityPayload>(
    "settings-window-visibility",
    (event) => {
      wrapListener("settings-window-visibility", handler)(event.payload);
    },
  );
}

export async function listenSubscriptionProgress(
  handler: (progress: SubscriptionProgress) => void,
): Promise<UnlistenFn> {
  if (useMockIpc()) {
    return (await mockApi()).listenSubscriptionProgress(handler);
  }
  return listen<SubscriptionProgress>("subscription-progress", (event) => {
    wrapListener("subscription-progress", handler)(event.payload);
  });
}

/** macOS NSWorkspaceDidWake → Rust emit; no payload. */
export async function listenSystemDidWake(
  handler: () => void,
): Promise<UnlistenFn> {
  if (useMockIpc()) {
    return (await mockApi()).listenSystemDidWake(handler);
  }
  return listen("system-did-wake", () => {
    wrapListener("system-did-wake", () => {
      handler();
    })(undefined);
  });
}

export function isTauriRuntime(): boolean {
  return isTauri();
}

export async function checkDesktopUpdate(): Promise<DesktopUpdate> {
  if (useMockIpc()) {
    return (await mockApi()).checkDesktopUpdate();
  }
  const update = await invoke<unknown>("check_desktop_update");
  if (!isDesktopUpdate(update)) {
    throw new Error("Invalid update response");
  }
  return update;
}

function isDesktopUpdate(update: unknown): update is DesktopUpdate {
  if (typeof update !== "object" || update === null || !("status" in update)) {
    return false;
  }
  return update.status === "up_to_date" || update.status === "unavailable"
    || (update.status === "available" && "version" in update && typeof update.version === "string"
      && "notes" in update && typeof update.notes === "string"
      && "can_install" in update && typeof update.can_install === "boolean"
      && "staged" in update && typeof update.staged === "boolean"
      && (!("download_size_bytes" in update) || update.download_size_bytes == null
        || (typeof update.download_size_bytes === "number" && Number.isFinite(update.download_size_bytes) && update.download_size_bytes >= 0))
      && (!("build_number" in update) || update.build_number == null || typeof update.build_number === "string")
      && (!("xray_version" in update) || update.xray_version == null || typeof update.xray_version === "string")
      && (!("installer_source" in update) || update.installer_source == null || typeof update.installer_source === "string"));
}

export async function onUpdateProgress(cb: (ev: UpdateProgressEvent) => void): Promise<UnlistenFn> {
  const event = "desktop-update-progress";
  const handler = wrapListener(event, cb);
  if (useMockIpc()) return (await mockApi()).onUpdateProgress(handler);
  return listen<UpdateProgressEvent>(event, ({ payload }) => handler(payload));
}

export async function openExternalUrl(url: string): Promise<void> {
  const destination = new URL(url);
  if (destination.protocol !== "https:" || destination.username || destination.password) {
    throw new Error("Invalid external URL");
  }
  if (useMockIpc()) return (await mockApi()).openExternalUrl(destination.href);
  return invoke("open_external_url", { url: destination.href });
}

export async function installDesktopUpdate(version: string): Promise<void> {
  if (useMockIpc()) {
    return (await mockApi()).installDesktopUpdate(version);
  }
  return invoke("install_desktop_update", { version });
}

export async function openDesktopReleases(): Promise<void> {
  if (useMockIpc()) {
    return (await mockApi()).openDesktopReleases();
  }
  return invoke("open_desktop_releases");
}

export async function getAutomaticUpdateChecks(): Promise<boolean> {
  if (useMockIpc()) {
    return (await mockApi()).getAutomaticUpdateChecks();
  }
  const enabled = await invoke<unknown>("get_automatic_update_checks");
  if (typeof enabled !== "boolean") {
    throw new Error("Invalid automatic update preference");
  }
  return enabled;
}

export async function setAutomaticUpdateChecks(enabled: boolean): Promise<void> {
  if (useMockIpc()) {
    return (await mockApi()).setAutomaticUpdateChecks(enabled);
  }
  return invoke("set_automatic_update_checks", { enabled });
}

export async function getDesktopUpdateNotice(): Promise<DesktopUpdate | null> {
  if (useMockIpc()) {
    return (await mockApi()).getDesktopUpdateNotice();
  }
  const notice = await invoke<unknown>("get_desktop_update_notice");
  if (notice !== null && !isDesktopUpdate(notice)) {
    throw new Error("Invalid update notice");
  }
  return notice;
}

export async function listenDesktopUpdateNotice(
  handler: (notice: DesktopUpdate | null) => void,
): Promise<UnlistenFn> {
  if (useMockIpc()) {
    return (await mockApi()).listenDesktopUpdateNotice(handler);
  }
  return listen<unknown>(DESKTOP_UPDATE_NOTICE_EVENT, ({ payload }) => {
    if (payload === null || isDesktopUpdate(payload)) {
      wrapListener(DESKTOP_UPDATE_NOTICE_EVENT, handler)(payload);
    }
  });
}

function isVkAuthStatus(value: unknown): value is VkAuthStatus {
  if (typeof value !== "object" || value === null || !("connected" in value)) {
    return false;
  }
  if (typeof value.connected !== "boolean") return false;
  if (
    "user_id" in value &&
    value.user_id !== undefined &&
    value.user_id !== null &&
    typeof value.user_id !== "string"
  ) {
    return false;
  }
  if (
    "expires_at" in value &&
    value.expires_at !== undefined &&
    value.expires_at !== null &&
    typeof value.expires_at !== "number"
  ) {
    return false;
  }
  return true;
}

function isVkTurnTestResult(value: unknown): value is VkTurnTestResult {
  if (
    typeof value !== "object" ||
    value === null ||
    !("server_count" in value) ||
    !("ttl_secs" in value)
  ) {
    return false;
  }
  if (typeof value.server_count !== "number" || typeof value.ttl_secs !== "number") {
    return false;
  }
  if (
    "primary_address" in value &&
    value.primary_address !== undefined &&
    value.primary_address !== null &&
    typeof value.primary_address !== "string"
  ) {
    return false;
  }
  return true;
}

export async function getVkAuthStatus(): Promise<VkAuthStatus> {
  if (useMockIpc()) {
    return (await mockApi()).getVkAuthStatus();
  }
  const value = await invoke<unknown>("get_vk_auth_status");
  if (!isVkAuthStatus(value)) {
    throw new Error("Invalid relay authorization status response");
  }
  return value;
}

export async function startVkLogin(): Promise<VkAuthStatus> {
  if (useMockIpc()) {
    return (await mockApi()).startVkLogin();
  }
  const value = await invoke<unknown>("start_vk_login");
  if (!isVkAuthStatus(value)) {
    throw new Error("Invalid relay login response");
  }
  return value;
}

export async function openVkAuthInBrowser(): Promise<string> {
  if (useMockIpc()) {
    return (await mockApi()).openVkAuthInBrowser();
  }
  const value = await invoke<unknown>("open_vk_auth_in_browser");
  if (typeof value !== "string" || value.trim().length === 0) {
    throw new Error("Invalid relay browser authorization URL response");
  }
  return value;
}

export async function completeVkLoginFromUrl(redirectUrl: string): Promise<VkAuthStatus> {
  if (useMockIpc()) {
    return (await mockApi()).completeVkLoginFromUrl(redirectUrl);
  }
  const value = await invoke<unknown>("complete_vk_login_from_url", {
    redirectUrl,
  });
  if (!isVkAuthStatus(value)) {
    throw new Error("Invalid relay login response");
  }
  return value;
}

export async function logoutVk(): Promise<VkAuthStatus> {
  if (useMockIpc()) {
    return (await mockApi()).logoutVk();
  }
  const value = await invoke<unknown>("logout_vk");
  if (!isVkAuthStatus(value)) {
    throw new Error("Invalid relay logout response");
  }
  return value;
}

export async function testVkTurnCredentials(): Promise<VkTurnTestResult> {
  if (useMockIpc()) {
    return (await mockApi()).testVkTurnCredentials();
  }
  const value = await invoke<unknown>("test_vk_turn_credentials");
  if (!isVkTurnTestResult(value)) {
    throw new Error("Invalid relay channel test response");
  }
  return value;
}
