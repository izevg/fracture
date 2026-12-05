import { DIRECT_PATH_LABEL, ICE_SIGNALING_LABEL, WEBRTC_SIGNALING_LABEL } from "@/shared/constants";
import {
  getDesktopFixture,
  resolveMockScenario,
  type MockScenario,
} from "@/shared/ipc/fixtures/desktop";
import { getMobileFixture } from "@/shared/ipc/fixtures/mobile";
import type {
  AndroidConfigPreview,
  DesktopPermissionsStatus,
  DesktopUpdate,
  MacosSettingsPane,
  TvPairingMode,
  TvPairingReceivedPayload,
  TvPairingSession,
  UpdateProgressEvent,
  AndroidPermissionStatus,
  AndroidSettingsAction,
  DeviceProfile,
  OpenSettingsResult,
  OpenSettingsTarget,
  AndroidRouting,
  AndroidStoredSubscriptionView,
  SaveAndroidRoutingResult,
  AndroidSubscriptionInstallResult,
  AndroidVpnStatus,
  AppConfig,
  ConnectionMode,
  TunnelStatus,
  AppSurface,
  ApplySummary,
  LogCursor,
  LogLevel,
  LogSource,
  LogTailResponse,
  MacosDaemonRegistrationView,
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
  VkAuthStatus,
  VkTurnTestResult,
  XrayConfigPreviewView,
} from "@/types";

/** Local unlisten handle — keep mock free of `@tauri-apps/api`. */
type UnlistenFn = () => void;

const STORAGE_KEY = "fracture_mock_state";
const SURFACE_KEY = "fracture_surface";

type SettingsWindowVisibilityPayload = { visible: boolean };

type MockEventMap = {
  "status-updated": StatusView;
  "subscription-progress": SubscriptionProgress;
  vpnStatusChanged: AndroidVpnStatus;
  vpnMetricsSample: AndroidVpnMetricsSample;
  permissionStatusChanged: AndroidPermissionStatus;
  "settings-window-visibility": SettingsWindowVisibilityPayload;
  "system-did-wake": void;
  "tv-pairing-received": TvPairingReceivedPayload;
  "desktop-update-progress": UpdateProgressEvent;
};

type Handler<T> = (payload: T) => void;

interface PersistedMockSlice {
  /** Scenario that produced this slice; ignored when URL/init scenario differs. */
  scenario: MockScenario;
  subscriptionSource: AppConfig["subscription_source"];
  subscriptionMetadata: SubscriptionMetadata;
  selectedProfileTag: string | null;
  onboarding: OnboardingPersistence;
  mobileOnboarding: OnboardingPersistence;
  storedAndroid: AndroidStoredSubscriptionView | null;
}

interface MockState {
  scenario: MockScenario;
  surface: AppSurface;
  config: AppConfig;
  status: StatusView;
  rules: RulesView;
  mobileRuntime: MobileRuntimeView;
  mobileOnboarding: OnboardingPersistence;
  permissionStatus: AndroidPermissionStatus;
  vpnStatus: AndroidVpnStatus;
  storedAndroid: AndroidStoredSubscriptionView | null;
}

const listeners: {
  [K in keyof MockEventMap]: Set<Handler<MockEventMap[K]>>;
} = {
  "status-updated": new Set(),
  "subscription-progress": new Set(),
  vpnStatusChanged: new Set(),
  vpnMetricsSample: new Set(),
  permissionStatusChanged: new Set(),
  "settings-window-visibility": new Set(),
  "system-did-wake": new Set(),
  "tv-pairing-received": new Set(),
  "desktop-update-progress": new Set(),
};

let state: MockState | null = null;
let metricsPumpId: ReturnType<typeof setInterval> | null = null;
let metricsSeq = 0;
let statusSeq = 0;
let vpnSeq = 0;
let mockSessionId = "mock-session";
let forceMockDelays = false;
let reconnectingBlip = false;
/** Platform fact the mock reports as `StatusSnapshot.supported_modes`. */
let mockSupportedModes: ConnectionMode[] = ["proxy", "tunnel"];
/** When set, `connect()` rejects with this typed IPC error kind and nothing starts. */
let mockConnectFailure: string | null = null;
let mockAllowRelayFallback = false;

const PREPARE_MS = 300;
const CONNECTING_MS = 800;
const DISCONNECTING_MS = 400;

function nextStatusSeq(): number {
  statusSeq += 1;
  return statusSeq;
}

function nextVpnSeq(): number {
  vpnSeq += 1;
  return vpnSeq;
}

function shouldDelayTransitions(): boolean {
  return forceMockDelays || import.meta.env.MODE !== "test";
}

function transitionDelay(ms: number): Promise<void> {
  if (!shouldDelayTransitions()) {
    return Promise.resolve();
  }
  return new Promise((resolve) => {
    window.setTimeout(resolve, ms);
  });
}

function readScenarioFromUrl(): MockScenario {
  if (typeof window === "undefined") {
    return "connected";
  }
  return resolveMockScenario(
    new URLSearchParams(window.location.search).get("scenario"),
  );
}

function readSurfaceFromStorage(): AppSurface {
  if (typeof window === "undefined") {
    return "desktop";
  }
  const fromUrl = new URLSearchParams(window.location.search).get("surface");
  if (fromUrl === "mobile" || fromUrl === "desktop") {
    return fromUrl;
  }
  const stored = window.localStorage.getItem(SURFACE_KEY);
  return stored === "mobile" ? "mobile" : "desktop";
}

function readPersisted(): Partial<PersistedMockSlice> | null {
  if (typeof window === "undefined") {
    return null;
  }
  try {
    const raw = window.localStorage.getItem(STORAGE_KEY);
    if (!raw) {
      return null;
    }
    return JSON.parse(raw) as Partial<PersistedMockSlice>;
  } catch {
    return null;
  }
}

function writePersisted(slice: PersistedMockSlice): void {
  if (typeof window === "undefined") {
    return;
  }
  try {
    window.localStorage.setItem(STORAGE_KEY, JSON.stringify(slice));
  } catch {
    // Ignore quota / private mode.
  }
}

function clearPersisted(): void {
  if (typeof window === "undefined") {
    return;
  }
  try {
    window.localStorage.removeItem(STORAGE_KEY);
  } catch {
    // Ignore private mode.
  }
}

function persistFromState(current: MockState): void {
  writePersisted({
    scenario: current.scenario,
    subscriptionSource: current.config.subscription_source,
    subscriptionMetadata: current.config.subscription_metadata,
    selectedProfileTag: current.config.selected_profile_tag ?? null,
    onboarding: current.config.onboarding ?? {},
    mobileOnboarding: current.mobileOnboarding,
    storedAndroid: current.storedAndroid,
  });
}

function disconnectedVpnStatus(): AndroidVpnStatus {
  return {
    state: "disconnected",
    message: null,
    active_outbound: null,
    listening: false,
    seq: nextVpnSeq(),
    session_id: mockSessionId,
  };
}

function emitVpnStatus(status: AndroidVpnStatus): AndroidVpnStatus {
  const current = ensureState();
  current.vpnStatus = status;
  emitMockEvent("vpnStatusChanged", status);
  return status;
}

export function __setMockSupportedModes(modes: ConnectionMode[]): void {
  mockSupportedModes = [...modes];
  emitDesktopStatus(ensureState().status);
}

/** Test helper: next `connect()` throws `{ kind, message }` and starts nothing. */
export function __setMockConnectFailure(kind: string | null): void {
  mockConnectFailure = kind;
}

function unsupportedModeError(): {
  kind: "unsupported";
  code: string;
  user_message: string;
} {
  return {
    kind: "unsupported",
    code: "connect.mode_unsupported_on_platform",
    user_message: "The selected connection mode is not supported on this platform",
  };
}

function withStatusSeq(view: StatusView): StatusView {
  return {
    ...view,
    snapshot: {
      ...view.snapshot,
      seq: nextStatusSeq(),
      generated_at_ms: Date.now(),
      supported_modes: [...mockSupportedModes],
    },
  };
}

function emitDesktopStatus(view: StatusView): StatusView {
  const current = ensureState();
  current.status = withStatusSeq(view);
  emitMockEvent("status-updated", current.status);
  return current.status;
}

function desktopPhaseStatus(
  phase: "preparing" | "connecting" | "connected" | "disconnecting" | "idle" | "reconnecting",
): StatusView {
  const connected = getDesktopFixture("connected").status;
  const base = ensureState().status;
  if (phase === "connected") {
    const mode = ensureState().config.connection_mode ?? "proxy";
    return {
      ...connected,
      snapshot: {
        ...connected.snapshot,
        mode,
        tunnel: mode === "tunnel" ? mockTunnelStatus() : null,
        service: {
          ...connected.snapshot.service,
          subscription: ensureState().config.subscription_metadata,
        },
      },
    };
  }
  if (phase === "reconnecting") {
    return {
      ...base,
      label: "disabled",
      recovery_hint: "recovering",
      snapshot: {
        ...base.snapshot,
        engine: {
          ...base.snapshot.engine,
          running: true,
          listening: false,
        },
        proxy: {
          ...base.snapshot.proxy,
          enabled: true,
          user_proxy_enabled: true,
        },
      },
    };
  }
  if (phase === "preparing") {
    return {
      ...base,
      label: "disabled",
      recovery_hint: "none",
      snapshot: {
        ...base.snapshot,
        engine: {
          ...base.snapshot.engine,
          running: false,
          listening: false,
        },
        proxy: {
          ...base.snapshot.proxy,
          enabled: false,
          user_proxy_enabled: true,
          winhttp_enabled: false,
        },
      },
    };
  }
  if (phase === "connecting") {
    return {
      ...base,
      label: "disabled",
      recovery_hint: "none",
      snapshot: {
        ...base.snapshot,
        engine: {
          ...base.snapshot.engine,
          running: true,
          listening: false,
        },
        proxy: {
          ...base.snapshot.proxy,
          enabled: true,
          user_proxy_enabled: true,
        },
      },
    };
  }
  if (phase === "disconnecting") {
    return {
      ...base,
      label: "disabled",
      recovery_hint: "none",
      snapshot: {
        ...base.snapshot,
        engine: {
          ...base.snapshot.engine,
          running: false,
          listening: false,
          active_outbound: null,
        },
        proxy: {
          ...base.snapshot.proxy,
          enabled: true,
          user_proxy_enabled: true,
        },
      },
    };
  }
  return {
    ...base,
    label: "disabled",
    recovery_hint: "none",
    snapshot: {
      ...base.snapshot,
      engine: {
        ...base.snapshot.engine,
        running: false,
        listening: false,
        active_outbound: null,
      },
      proxy: {
        enabled: false,
        user_proxy_enabled: false,
        winhttp_enabled: false,
      },
    },
  };
}

function reconnectBlip(): void {
  reconnectingBlip = !reconnectingBlip;
  if (reconnectingBlip) {
    emitDesktopStatus(desktopPhaseStatus("reconnecting"));
    emitVpnStatus({
      state: "reconnecting",
      message: "Переподключение…",
      active_outbound: ensureState().config.selected_profile_tag ?? "proxy-reality-1",
      listening: false,
      seq: nextVpnSeq(),
      session_id: mockSessionId,
    });
    return;
  }
  emitDesktopStatus(desktopPhaseStatus("connected"));
  emitVpnStatus({
    state: "connected",
    message: null,
    active_outbound: ensureState().config.selected_profile_tag ?? "proxy-reality-1",
    listening: true,
    seq: nextVpnSeq(),
    session_id: mockSessionId,
  });
}

/** Simulates a service process restart: seq counter resets, generated_at advances. */
function serviceRestart(): void {
  statusSeq = 0;
  emitDesktopStatus(ensureState().status);
}

/** Simulates stop -> start: new sampler session id, seq counter back to zero. */
function restartMetricsSession(): void {
  mockSessionId = `mock-session-${Date.now().toString(36)}-${Math.random()
    .toString(36)
    .slice(2, 8)}`;
  metricsSeq = 0;
}

function installMockDebugApi(): void {
  window.__fractureMock = {
    reconnectBlip,
    restartMetricsSession,
    serviceRestart,
    setDelays(enabled: boolean) {
      forceMockDelays = enabled;
    },
  };
}

/**
 * Build mock state from the requested scenario (URL wins).
 * Persist applies only when the stored scenario matches — otherwise hard reset.
 */
function buildState(scenario: MockScenario = readScenarioFromUrl()): MockState {
  const desktop = getDesktopFixture(scenario);
  const mobile = getMobileFixture(scenario);
  const persisted = readPersisted();
  const usePersist = persisted?.scenario === scenario;

  if (persisted && !usePersist) {
    clearPersisted();
  }

  const config: AppConfig = {
    ...desktop.config,
    subscription_source:
      usePersist && persisted?.subscriptionSource !== undefined
        ? persisted.subscriptionSource
        : desktop.config.subscription_source,
    subscription_metadata:
      usePersist && persisted?.subscriptionMetadata
        ? persisted.subscriptionMetadata
        : desktop.config.subscription_metadata,
    selected_profile_tag:
      usePersist && persisted?.selectedProfileTag !== undefined
        ? persisted.selectedProfileTag
        : desktop.config.selected_profile_tag,
    onboarding:
      usePersist && persisted?.onboarding
        ? persisted.onboarding
        : desktop.config.onboarding,
  };

  return {
    scenario,
    surface: readSurfaceFromStorage(),
    config,
    status: desktop.status,
    rules: {
      whitelist: config.whitelist,
      bypass: config.bypass,
    },
    mobileRuntime: mobile.runtime,
    mobileOnboarding:
      usePersist && persisted?.mobileOnboarding
        ? persisted.mobileOnboarding
        : mobile.onboarding,
    permissionStatus: { installer_source: "sideload", can_install_packages: false, ...mobile.permissionStatus },
    vpnStatus: mobile.vpnStatus,
    storedAndroid:
      usePersist && persisted?.storedAndroid !== undefined
        ? persisted.storedAndroid
        : mobile.storedSubscription,
  };
}

function ensureState(): MockState {
  if (!state) {
    state = buildState();
  }
  return state;
}

function stopMockMetricsPump(): void {
  if (metricsPumpId != null) {
    clearInterval(metricsPumpId);
    metricsPumpId = null;
  }
}

let mockConnectedSinceMs = Date.now() - 180_000;
let mockLastComparedAt: number | null = null;

function startMockMetricsPump(): void {
  if (metricsPumpId != null) {
    return;
  }
  mockConnectedSinceMs = Date.now();
  metricsPumpId = setInterval(() => {
    emitMockEvent("vpnMetricsSample", liveMetrics(Date.now(), "process_counters"));
  }, 1_000);
}

/** Test helper: reset in-memory mock + optional scenario. */
export function __resetMockState(scenario?: MockScenario): void {
  mockDesktopUpdateInstalled = false;
  mockUpdateAttempt = null;
  mockTvPairing = null;
  mockAutomaticUpdateChecks = false;
  stopMockMetricsPump();
  metricsSeq = 0;
  statusSeq = 0;
  vpnSeq = 0;
  mockSessionId = "mock-session";
  mockConnectedSinceMs = Date.now() - 180_000;
  mockLastComparedAt = null;
  reconnectingBlip = false;
  mockConnectFailure = null;
  mockAllowRelayFallback = false;
  mockVkAuthStatus = { connected: false };
  mockVpnConsent = "granted";
  mockVpnDialogShown = 0;
  mockSupportedModes = ["proxy", "tunnel"];
  macosServiceKnobs = { ...DEFAULT_MACOS_SERVICE_KNOBS };
  mockAndroidRouting = {
    whitelist: [],
    bypass: [],
    transport_tuning: { profile: "off" },
  };
  state = buildState(scenario ?? readScenarioFromUrl());
  for (const set of Object.values(listeners)) {
    set.clear();
  }
  installMockDebugApi();
}

export function emitMockEvent<K extends keyof MockEventMap>(
  event: K,
  payload: MockEventMap[K],
): void {
  for (const handler of listeners[event]) {
    handler(payload);
  }
}

function subscribe<K extends keyof MockEventMap>(
  event: K,
  handler: Handler<MockEventMap[K]>,
): UnlistenFn {
  listeners[event].add(handler);
  return () => {
    listeners[event].delete(handler);
  };
}

function androidPreviewFromConfig(config: AppConfig): AndroidConfigPreview {
  return {
    profile_count: config.subscription_metadata.profile_count,
    inbound_tag: "socks-in",
    inbound_protocol: "socks",
    skipped_errors: [],
    capabilities: config.subscription_metadata.capabilities,
    selected_profile_tag: config.selected_profile_tag ?? null,
    profile_selection_notice:
      config.subscription_metadata.profile_selection_notice ?? null,
  };
}

function emptyLogs(): LogTailResponse {
  return { events: [], next_cursor: null };
}

function emptyMetrics(): AndroidVpnMetricsSample {
  return {
    ping_ms: null,
    ping_sampled_at: null,
    rx_bytes_total: 0,
    tx_bytes_total: 0,
    rx_bps: null,
    tx_bps: null,
    sampled_at: 0,
    source: "unavailable",
    stale: true,
    connected_since: null,
    session_id: mockSessionId,
    seq: metricsSeq,
  };
}

function liveMetrics(
  sampledAt = Date.now(),
  source: "xray_stats" | "process_counters" = "xray_stats",
): AndroidVpnMetricsSample {
  metricsSeq += 1;
  const rxBytesPerSec = 2_400_000 + ((metricsSeq * 310_000) % 2_600_000);
  const txBytesPerSec = 420_000 + ((metricsSeq * 140_000) % 680_000);
  return {
    ping_ms: 28 + (metricsSeq % 18),
    ping_sampled_at: sampledAt,
    rx_bytes_total: metricsSeq * 2_850_000,
    tx_bytes_total: metricsSeq * 540_000,
    rx_bps: rxBytesPerSec,
    tx_bps: txBytesPerSec,
    sampled_at: sampledAt,
    source,
    stale: false,
    connected_since: mockConnectedSinceMs,
    session_id: mockSessionId,
    seq: metricsSeq,
  };
}

function buildMockTransportPaths(
  connected: boolean,
  allowRelayFallback?: boolean,
  compared = false,
): TransportPathsSnapshot {
  const allowed = allowRelayFallback ?? mockAllowRelayFallback;
  const now = Date.now();
  const measuredAt = compared ? now : mockLastComparedAt;
  const hasMeasurements = measuredAt != null;
  if (compared) {
    mockLastComparedAt = now;
  }

  return {
    relay_fallback_allowed: allowed,
    active_path_id: connected ? "direct" : null,
    active_kind: connected ? "direct" : null,
    comparing: false,
    last_compared_at: measuredAt,
    recommended_path_id: hasMeasurements ? "direct" : null,
    paths: [
      {
        id: "direct",
        kind: "direct",
        label: DIRECT_PATH_LABEL,
        availability: "ready",
        active: connected,
        state: hasMeasurements ? "reachable" : "untested",
        prepare_ms: null,
        ping_ms: hasMeasurements ? 34 : null,
        download_bps: hasMeasurements ? 4_600_000 : null,
        bulk_bytes: hasMeasurements ? 262_144 : null,
        bulk_elapsed_ms: hasMeasurements ? 57 : null,
        targets_ok: hasMeasurements ? 4 : 0,
        targets_total: hasMeasurements ? 4 : 0,
        measured_at: measuredAt,
        expires_at: null,
        error_code: null,
      },
      {
        id: "ice-signaling-1",
        kind: "vk_turn",
        label: ICE_SIGNALING_LABEL,
        availability: allowed ? "ready" : "consent_required",
        active: false,
        state: hasMeasurements && allowed ? "reachable" : "untested",
        prepare_ms: hasMeasurements && allowed ? 1_420 : null,
        ping_ms: hasMeasurements && allowed ? 78 : null,
        download_bps: hasMeasurements && allowed ? 1_850_000 : null,
        bulk_bytes: hasMeasurements && allowed ? 262_144 : null,
        bulk_elapsed_ms: hasMeasurements && allowed ? 142 : null,
        targets_ok: hasMeasurements && allowed ? 4 : 0,
        targets_total: hasMeasurements && allowed ? 4 : 0,
        measured_at: allowed ? measuredAt : null,
        expires_at: Math.floor(now / 1_000) + 3_600,
        error_code: null,
      },
      {
        id: "webrtc-signaling-1",
        kind: "telemost_sfu",
        label: WEBRTC_SIGNALING_LABEL,
        availability: allowed ? "ready" : "consent_required",
        active: false,
        state: hasMeasurements && allowed ? "reachable" : "untested",
        prepare_ms: hasMeasurements && allowed ? 4_850 : null,
        ping_ms: hasMeasurements && allowed ? 148 : null,
        download_bps: hasMeasurements && allowed ? 920_000 : null,
        bulk_bytes: hasMeasurements && allowed ? 262_144 : null,
        bulk_elapsed_ms: hasMeasurements && allowed ? 285 : null,
        targets_ok: hasMeasurements && allowed ? 3 : 0,
        targets_total: hasMeasurements && allowed ? 3 : 0,
        measured_at: allowed ? measuredAt : null,
        expires_at: Math.floor(now / 1_000) + 3_600,
        error_code: null,
      },
    ],
  };
}

/** Apply connected-fixture subscription fields without clobbering onboarding. */
function applyConnectedSubscriptionFields(
  current: AppConfig,
  args: {
    url?: string | null;
    localFile?: string | null;
    port?: number;
  },
): AppConfig {
  const connected = getDesktopFixture("connected").config;
  let subscription_source = current.subscription_source ?? connected.subscription_source;
  if (args.url) {
    subscription_source = { type: "url", url: args.url };
  } else if (args.localFile) {
    subscription_source = { type: "local_file", path: args.localFile };
  }
  return {
    ...current,
    local_port: args.port ?? current.local_port,
    subscription_source,
    subscription_metadata: connected.subscription_metadata,
    selected_profile_tag: connected.selected_profile_tag,
    // Preserve caller onboarding (including unset completed_at).
    onboarding: current.onboarding,
  };
}

export async function getAppSurface(): Promise<AppSurface> {
  return ensureState().surface;
}

export async function getAllowRelayFallback(): Promise<boolean> {
  return mockAllowRelayFallback;
}

export async function setAllowRelayFallback(enabled: boolean): Promise<void> {
  mockAllowRelayFallback = enabled;
}

export async function getMobileRuntimeStatus(): Promise<MobileRuntimeView> {
  return ensureState().mobileRuntime;
}

export async function getMobileOnboarding(): Promise<OnboardingPersistence> {
  return { ...ensureState().mobileOnboarding };
}

export async function saveMobileOnboarding(
  next: OnboardingPersistence,
): Promise<void> {
  const current = ensureState();
  current.mobileOnboarding = { ...next };
  current.config = { ...current.config, onboarding: { ...next } };
  persistFromState(current);
}

export async function getAndroidPermissionStatus(): Promise<AndroidPermissionStatus> {
  return ensureState().permissionStatus;
}

function openedTargetFor(action: AndroidSettingsAction): OpenSettingsTarget {
  switch (action) {
    case "app_notifications":
    case "request_notifications_permission":
      return "app_notifications";
    case "battery_optimization_request":
      return "battery_request";
    case "battery_optimization_settings":
      return "battery_settings";
    case "vpn_settings":
      return "vpn_settings";
    case "install_unknown_apps":
      return "install_unknown_apps";
    case "app_details":
    case "manual":
      return "app_details";
  }
}

export async function openAndroidSettings(
  action: AndroidSettingsAction,
): Promise<OpenSettingsResult> {
  const current = ensureState();
  // Simulate Activity.onResume after returning from Settings.
  await transitionDelay(PREPARE_MS);
  if (current !== ensureState()) return { opened: "none", fallback_used: false };
  current.permissionStatus = {
    ...current.permissionStatus,
    ...(action === "install_unknown_apps"
      ? { can_install_packages: true }
      : { notifications_enabled: true, battery_optimization_ignored: true }),
  };
  emitMockEvent("permissionStatusChanged", current.permissionStatus);
  return { opened: openedTargetFor(action), fallback_used: false };
}

export async function getDeviceProfile(): Promise<DeviceProfile> {
  return {
    is_tv: false,
    has_touchscreen: true,
    sdk_int: 34,
  };
}

export async function listenAndroidPermissionStatusChanged(
  handler: (status: AndroidPermissionStatus) => void,
): Promise<UnlistenFn> {
  return subscribe("permissionStatusChanged", handler);
}

export async function previewAndroidXrayConfig(args: {
  subscriptionBody?: string;
  subscriptionUrl?: string;
  port?: number;
}): Promise<AndroidConfigPreview> {
  const current = ensureState();
  const hasInput = Boolean(
    args.subscriptionUrl?.trim() || args.subscriptionBody?.trim(),
  );
  // Empty scenarios (wizard-first-run / no-subscription) have empty capabilities.
  // Mirror install success path for a meaningful preview without persisting storage.
  if (!hasInput) {
    return androidPreviewFromConfig(current.config);
  }
  let previewConfig = applyConnectedSubscriptionFields(current.config, {
    url: args.subscriptionUrl,
    port: args.port,
  });
  if (!args.subscriptionUrl && args.subscriptionBody) {
    previewConfig = {
      ...previewConfig,
      subscription_source: previewConfig.subscription_source ?? {
        type: "url",
        url: "https://example.com/sub",
      },
    };
  }
  return androidPreviewFromConfig(previewConfig);
}

export async function installAndroidSubscription(args: {
  subscriptionBody?: string;
  subscriptionUrl?: string;
  port?: number;
}): Promise<AndroidSubscriptionInstallResult> {
  const current = ensureState();
  current.config = applyConnectedSubscriptionFields(current.config, {
    url: args.subscriptionUrl,
    port: args.port,
  });
  if (!args.subscriptionUrl && args.subscriptionBody) {
    current.config = {
      ...current.config,
      subscription_source: current.config.subscription_source ?? {
        type: "url",
        url: "https://example.com/sub",
      },
    };
  }
  const preview = androidPreviewFromConfig(current.config);
  current.storedAndroid = {
    preview,
    port: current.config.local_port,
    source_kind: args.subscriptionBody ? "body" : "url",
    capabilities: preview.capabilities,
    selected_profile_tag: preview.selected_profile_tag,
    profile_selection_notice: preview.profile_selection_notice,
    stored: true,
  };
  persistFromState(current);
  emitMockEvent("subscription-progress", {
    phase: "done",
    message: "Подписка установлена (mock)",
  });
  return {
    preview,
    stored: true,
    source_kind: args.subscriptionBody ? "body" : "url",
  };
}

export async function getStoredAndroidSubscription(): Promise<AndroidStoredSubscriptionView | null> {
  return ensureState().storedAndroid;
}

let mockVpnConsent: "granted" | "denied" = "granted";
let mockVpnDialogShown = 0;

export function __setMockVpnConsent(value: "granted" | "denied"): void {
  mockVpnConsent = value;
  mockVpnDialogShown = 0;
}

export function __mockVpnDialogCount(): number {
  return mockVpnDialogShown;
}

export async function checkAndroidVpnPermission(): Promise<PrepareAndroidVpnResponse> {
  const granted = mockVpnConsent === "granted";
  return { granted, needs_user_action: !granted };
}

let mockAndroidRouting: AndroidRouting = {
  whitelist: [],
  bypass: [],
  transport_tuning: { profile: "off" },
};

export async function getAndroidRouting(): Promise<AndroidRouting> {
  return structuredClone(mockAndroidRouting);
}

export async function saveAndroidRouting(
  routing: AndroidRouting,
): Promise<SaveAndroidRoutingResult> {
  const geo = [...routing.whitelist, ...routing.bypass].find((value) =>
    /^geo(site|ip):/i.test(value.trim()),
  );
  if (geo) {
    throw new Error(`Правила geo не поддерживаются: ${geo}`);
  }
  mockAndroidRouting = structuredClone(routing);
  const state = ensureState().vpnStatus.state;
  return {
    requires_reconnect:
      state === "connected" || state === "connecting" || state === "reconnecting",
  };
}

export async function prepareAndroidVpn(): Promise<PrepareAndroidVpnResponse> {
  mockVpnDialogShown += 1;
  // Kotlin parity: a finished dialog (granted or denied) returns
  // needs_user_action=false; only a launched-but-unanswered dialog returns true.
  return { granted: mockVpnConsent === "granted", needs_user_action: false };
}

export async function startAndroidVpn(): Promise<AndroidVpnStatus> {
  const outbound = ensureState().config.selected_profile_tag ?? "proxy-reality-1";
  emitVpnStatus({
    state: "preparing",
    message: "Подготовка…",
    active_outbound: outbound,
    listening: false,
    seq: nextVpnSeq(),
    session_id: mockSessionId,
  });
  await transitionDelay(PREPARE_MS);
  emitVpnStatus({
    state: "connecting",
    message: "Подключение…",
    active_outbound: outbound,
    listening: false,
    seq: nextVpnSeq(),
    session_id: mockSessionId,
  });
  await transitionDelay(CONNECTING_MS);
  const connected = emitVpnStatus({
    state: "connected",
    message: null,
    active_outbound: outbound,
    listening: true,
    seq: nextVpnSeq(),
    session_id: mockSessionId,
  });
  startMockMetricsPump();
  return connected;
}

export async function stopAndroidVpn(): Promise<AndroidVpnStatus> {
  emitVpnStatus({
    state: "disconnecting",
    message: "Отключение…",
    active_outbound: ensureState().vpnStatus.active_outbound ?? null,
    listening: false,
    seq: nextVpnSeq(),
    session_id: mockSessionId,
  });
  await transitionDelay(DISCONNECTING_MS);
  stopMockMetricsPump();
  return emitVpnStatus(disconnectedVpnStatus());
}

export async function getAndroidVpnStatus(): Promise<AndroidVpnStatus> {
  return ensureState().vpnStatus;
}

export async function listenAndroidVpnStatusChanged(
  handler: (status: AndroidVpnStatus) => void,
): Promise<UnlistenFn> {
  return subscribe("vpnStatusChanged", handler);
}

export async function onAndroidVpnMetrics(
  handler: (sample: AndroidVpnMetricsSample) => void,
): Promise<UnlistenFn> {
  if (ensureState().vpnStatus.state === "connected") {
    startMockMetricsPump();
  }
  return subscribe("vpnMetricsSample", handler);
}

export async function previewXrayConfig(
  _transportTuning?: TransportTuningConfig,
): Promise<XrayConfigPreviewView> {
  const current = ensureState();
  return {
    config: { mock: true },
    capabilities: current.config.subscription_metadata.capabilities ?? {
      profiles: [],
      supported_profile_count: 0,
      unsupported_profile_count: 0,
    },
    selected_profile_tag: current.config.selected_profile_tag ?? null,
  };
}

export async function getStatus(): Promise<StatusView> {
  assertMockServiceReachable();
  const { status } = ensureState();
  return {
    ...status,
    snapshot: { ...status.snapshot, supported_modes: [...mockSupportedModes] },
  };
}

function mockTunnelStatus(): TunnelStatus {
  return {
    interface: "utun7",
    routes_applied: true,
    dns_overridden: true,
    physical_interface: "en0",
    last_error: null,
    dns_degraded: null,
  };
}

export async function connect(
  _allowRelayFallback?: boolean,
  _preferredBindingId?: string | null,
): Promise<void> {
  // Mirrors Connect{mode:None}: the service starts the saved mode and never rewrites it.
  // A typed failure leaves status untouched (nothing started).
  if (mockConnectFailure) {
    throw { kind: mockConnectFailure, message: "connect failed" };
  }
  const mode = ensureState().config.connection_mode ?? "proxy";
  if (!mockSupportedModes.includes(mode)) {
    throw unsupportedModeError();
  }
  emitDesktopStatus(desktopPhaseStatus("preparing"));
  await transitionDelay(PREPARE_MS);
  emitDesktopStatus(desktopPhaseStatus("connecting"));
  await transitionDelay(CONNECTING_MS);
  emitDesktopStatus(desktopPhaseStatus("connected"));
  startMockMetricsPump();
}

export async function disableProxy(): Promise<void> {
  emitDesktopStatus(desktopPhaseStatus("disconnecting"));
  await transitionDelay(DISCONNECTING_MS);
  stopMockMetricsPump();
  emitDesktopStatus(desktopPhaseStatus("idle"));
}

export async function disconnect(): Promise<void> {
  return disableProxy();
}

export async function getConfig(): Promise<AppConfig> {
  assertMockServiceReachable();
  return structuredClone(ensureState().config);
}

export async function saveConfig(config: AppConfig): Promise<void> {
  const current = ensureState();
  const installed = current.config.subscription_source;
  if (
    installed &&
    JSON.stringify(installed) !== JSON.stringify(config.subscription_source ?? null)
  ) {
    throw {
      kind: "invalid_input",
      code: "subscription.source_change_requires_install",
      user_message:
        "The subscription source can only be changed by installing a subscription.",
    };
  }
  // Mirror the service: only a mode CHANGE into an unsupported mode is rejected.
  if (
    config.connection_mode &&
    config.connection_mode !== current.config.connection_mode &&
    !mockSupportedModes.includes(config.connection_mode)
  ) {
    throw unsupportedModeError();
  }
  current.config = structuredClone(config);
  current.rules = {
    whitelist: config.whitelist,
    bypass: config.bypass,
  };
  persistFromState(current);
}

export async function getRules(): Promise<RulesView> {
  const current = ensureState();
  return structuredClone(current.rules);
}

export async function saveRules(
  whitelist: RulesView["whitelist"],
  bypass: RulesView["bypass"],
): Promise<void> {
  const current = ensureState();
  current.rules = { whitelist, bypass };
  current.config = {
    ...current.config,
    whitelist,
    bypass,
  };
  persistFromState(current);
}

export async function installSubscription(args: {
  url?: string | null;
  localFile?: string | null;
}): Promise<SubscriptionResult> {
  const current = ensureState();
  current.config = applyConnectedSubscriptionFields(current.config, {
    url: args.url,
    localFile: args.localFile,
  });
  persistFromState(current);
  const phases: SubscriptionProgress[] = [
    { phase: "downloading", message: "mock download" },
    { phase: "done", message: "готово" },
  ];
  for (const phase of phases) {
    emitMockEvent("subscription-progress", phase);
  }
  return {
    metadata: current.config.subscription_metadata,
    phases,
  };
}

export async function updateSubscription(): Promise<SubscriptionResult> {
  return installSubscription({});
}

export async function selectProfile(tag: string): Promise<SubscriptionMetadata> {
  const current = ensureState();
  current.config = { ...current.config, selected_profile_tag: tag };
  persistFromState(current);
  return current.config.subscription_metadata;
}

export async function selectAndroidProfile(
  tag: string,
): Promise<AndroidConfigPreview> {
  const current = ensureState();
  current.config = { ...current.config, selected_profile_tag: tag };
  if (current.storedAndroid) {
    current.storedAndroid = {
      ...current.storedAndroid,
      selected_profile_tag: tag,
      preview: {
        ...current.storedAndroid.preview,
        selected_profile_tag: tag,
      },
    };
  }
  persistFromState(current);
  return androidPreviewFromConfig(current.config);
}

export async function deleteSubscription(): Promise<void> {
  const current = ensureState();
  const empty = getDesktopFixture("no-subscription");
  current.config = empty.config;
  current.status = empty.status;
  persistFromState(current);
  emitMockEvent("status-updated", current.status);
}

export async function deleteAndroidSubscription(): Promise<void> {
  const current = ensureState();
  current.storedAndroid = null;
  current.vpnStatus = disconnectedVpnStatus();
  persistFromState(current);
  emitMockEvent("vpnStatusChanged", current.vpnStatus);
}

export async function updateAndroidSubscription(): Promise<AndroidSubscriptionInstallResult> {
  return installAndroidSubscription({});
}

export async function computeApplySummary(
  current: RulesView,
  proposed: RulesView,
): Promise<ApplySummary> {
  return {
    whitelist: {
      added: Math.max(0, proposed.whitelist.length - current.whitelist.length),
      modified: 0,
      removed: Math.max(0, current.whitelist.length - proposed.whitelist.length),
    },
    bypass: {
      added: Math.max(0, proposed.bypass.length - current.bypass.length),
      modified: 0,
      removed: Math.max(0, current.bypass.length - proposed.bypass.length),
    },
    needs_xray_restart: true,
    updates_os_bypass: true,
  };
}

export async function openLogs(): Promise<void> {
  // no-op
}

export async function tailLogs(_args?: {
  afterId?: LogCursor | null;
  limit?: number;
  sources?: LogSource[];
  levels?: LogLevel[];
}): Promise<LogTailResponse> {
  return emptyLogs();
}

export async function getAndroidVpnLogs(_args?: {
  afterId?: LogCursor | null;
  limit?: number;
  sources?: LogSource[];
  levels?: LogLevel[];
}): Promise<LogTailResponse> {
  return emptyLogs();
}

export async function getMetrics(): Promise<RuntimeMetricsSnapshot> {
  const current = ensureState();
  if (
    current.status.snapshot.engine.listening ||
    current.status.recovery_hint === "recovering"
  ) {
    return liveMetrics(Date.now(), "xray_stats");
  }
  return emptyMetrics();
}

export async function getMetricsHistory(): Promise<RuntimeMetricsSnapshot[]> {
  const current = ensureState();
  if (
    !current.status.snapshot.engine.listening &&
    current.status.recovery_hint !== "recovering"
  ) {
    return [];
  }
  const now = Date.now();
  return [
    liveMetrics(now - 9_000, "xray_stats"),
    liveMetrics(now - 6_000, "xray_stats"),
    liveMetrics(now - 3_000, "xray_stats"),
    liveMetrics(now, "xray_stats"),
  ];
}

export async function getTransportPaths(
  allowRelayFallback?: boolean,
): Promise<TransportPathsSnapshot> {
  const connected = ensureState().status.snapshot.engine.listening;
  return buildMockTransportPaths(connected, allowRelayFallback, false);
}

export async function compareTransportPaths(
  allowRelayFallback?: boolean,
): Promise<TransportPathsSnapshot> {
  const connected = ensureState().status.snapshot.engine.listening;
  return buildMockTransportPaths(connected, allowRelayFallback, true);
}

export async function getAndroidVpnMetrics(): Promise<RuntimeMetricsSnapshot> {
  const state = ensureState().vpnStatus.state;
  if (state === "connected" || state === "reconnecting") {
    return liveMetrics(Date.now(), "process_counters");
  }
  return emptyMetrics();
}

export async function getAndroidVpnMetricsHistory(): Promise<
  AndroidVpnMetricsSample[]
> {
  const state = ensureState().vpnStatus.state;
  if (state !== "connected" && state !== "reconnecting") {
    return [];
  }
  const now = Date.now();
  return [
    liveMetrics(now - 2_000, "process_counters"),
    liveMetrics(now - 1_000, "process_counters"),
    liveMetrics(now, "process_counters"),
  ];
}

export async function getAndroidTransportPaths(
  allowRelayFallback?: boolean,
): Promise<TransportPathsSnapshot> {
  const state = ensureState().vpnStatus.state;
  const connected = state === "connected" || state === "reconnecting";
  return buildMockTransportPaths(connected, allowRelayFallback, false);
}

export async function compareAndroidTransportPaths(
  allowRelayFallback?: boolean,
): Promise<TransportPathsSnapshot> {
  const state = ensureState().vpnStatus.state;
  const connected = state === "connected" || state === "reconnecting";
  if (connected) {
    throw new Error(
      "Отключите VPN перед сравнением путей на Android (ядро Xray работает в одном экземпляре)",
    );
  }
  return buildMockTransportPaths(false, allowRelayFallback, true);
}

export interface MockMacosServiceKnobs {
  daemonStatus: MacosDaemonRegistrationView["status"];
  stale: boolean;
  installKind: MacosServiceFreshnessView["install_kind"];
  /** getStatus/getConfig reject (service unreachable). */
  unreachable: boolean;
  /** Service build relative to the app build: same, different, or not reported. */
  buildScenario: "match" | "mismatch" | "unknown";
}

const DEFAULT_MACOS_SERVICE_KNOBS: MockMacosServiceKnobs = {
  daemonStatus: "enabled",
  stale: false,
  installKind: "signed",
  unreachable: false,
  buildScenario: "match",
};

let macosServiceKnobs: MockMacosServiceKnobs = { ...DEFAULT_MACOS_SERVICE_KNOBS };

/** Test/dev knob: simulate stale, unapproved or unreachable macOS service. */
export function __setMockMacosService(patch: Partial<MockMacosServiceKnobs>): void {
  macosServiceKnobs = { ...macosServiceKnobs, ...patch };
}

export function __resetMockMacosService(): void {
  macosServiceKnobs = { ...DEFAULT_MACOS_SERVICE_KNOBS };
}

function assertMockServiceReachable(): void {
  if (macosServiceKnobs.unreachable) {
    throw new Error("mock: service unreachable");
  }
}

export async function getMacosDaemonStatus(): Promise<MacosDaemonRegistrationView> {
  return {
    status: macosServiceKnobs.daemonStatus,
    plist_name: "io.fracture.client.mock",
    message: `mock daemon ${macosServiceKnobs.daemonStatus}`,
  };
}

const MOCK_APP_BUILD: BuildInfo = { version: "1.0.6", git_sha: "b6eaed8" };

export async function getAppBuild(): Promise<BuildInfo | null> {
  return { ...MOCK_APP_BUILD };
}

export function mockServiceBuild(): BuildInfo | null {
  switch (macosServiceKnobs.buildScenario) {
    case "match":
      return { ...MOCK_APP_BUILD };
    case "mismatch":
      return { version: "1.0.5", git_sha: "5b1e76b" };
    case "unknown":
      return null;
  }
}

export async function upgradeMacosService(): Promise<boolean> {
  const connected = ensureState().status.snapshot.engine.running;
  if (connected) await disconnect();
  __setMockMacosService({ stale: false, unreachable: false, buildScenario: "match" });
  if (connected) await connect();
  return connected;
}

export async function getMacosServiceFreshness(): Promise<MacosServiceFreshnessView> {
  const serviceBuild = mockServiceBuild();
  const differs =
    serviceBuild !== null &&
    (serviceBuild.version !== MOCK_APP_BUILD.version ||
      serviceBuild.git_sha !== MOCK_APP_BUILD.git_sha);
  return {
    bundled_service_mtime_ms: Date.now(),
    installed_service_mtime_ms: Date.now(),
    stale: macosServiceKnobs.stale || differs,
    install_kind: macosServiceKnobs.installKind,
    service_build: serviceBuild,
    app_build: { ...MOCK_APP_BUILD },
  };
}

export async function restartEngine(): Promise<void> {
  const current = ensureState();
  emitMockEvent("status-updated", current.status);
}

export async function registerMacosDaemon(): Promise<MacosDaemonRegistrationView> {
  return getMacosDaemonStatus();
}

export async function installUnsignedMacosDaemon(): Promise<MacosDaemonRegistrationView> {
  return getMacosDaemonStatus();
}

export async function unregisterMacosDaemon(): Promise<void> {
  // no-op
}

export async function openMacosLoginItemsSettings(): Promise<void> {
  // no-op
}

export async function openWindowsServices(): Promise<void> {
  // no-op
}

export async function listenStatusUpdated(
  handler: (status: StatusView) => void,
): Promise<UnlistenFn> {
  return subscribe("status-updated", handler);
}

export async function listenSettingsWindowVisibility(
  _handler: (payload: SettingsWindowVisibilityPayload) => void,
): Promise<UnlistenFn> {
  // Web mock: settings window visibility is a no-op (always visible).
  return () => {};
}

export async function listenSubscriptionProgress(
  handler: (progress: SubscriptionProgress) => void,
): Promise<UnlistenFn> {
  return subscribe("subscription-progress", handler);
}

export async function listenSystemDidWake(
  handler: () => void,
): Promise<UnlistenFn> {
  return subscribe("system-did-wake", handler);
}

export function isTauriRuntime(): boolean {
  return false;
}

installMockDebugApi();

let mockDesktopUpdateInstalled = false;
let mockUpdateAttempt: object | null = null;
let mockTvPairing: TvPairingSession | null = null;
const mockDownloadSize = 48_200_000;

export async function checkDesktopUpdate(): Promise<DesktopUpdate> {
  return mockDesktopUpdateInstalled ? { status: "up_to_date" } : {
    status: "available",
    version: "2.0.0",
    notes: "### Added\n- Сравнение путей подключения.\n\n### Improved\n- Улучшена стабильность соединения.\n\n### Fixed\n- Восстановление подключения после сна.",
    download_size_bytes: mockDownloadSize,
    installer_source: ensureState().surface === "mobile" ? "sideload" : null,
    can_install: true,
    staged: false,
  };
}

export async function installDesktopUpdate(version: string): Promise<void> {
  if (version !== "2.0.0" || mockDesktopUpdateInstalled) {
    throw "release_changed";
  }
  if (mockUpdateAttempt) throw "busy";
  const attempt = {};
  mockUpdateAttempt = attempt;
  const report = (phase: UpdateProgressEvent["phase"], percent: number) => {
    emitMockEvent("desktop-update-progress", {
      phase,
      downloaded_bytes: Math.round(mockDownloadSize * percent / 100),
      total_bytes: mockDownloadSize,
      percent,
    });
  };

  try {
    for (const percent of [0, 20, 45, 70, 100]) {
      if (mockUpdateAttempt !== attempt) return;
      report("downloading", percent);
      await transitionDelay(PREPARE_MS);
    }
    if (mockUpdateAttempt !== attempt) return;
    report("verifying", 100);
    await transitionDelay(CONNECTING_MS);
    if (mockUpdateAttempt !== attempt) return;
    report("installing", 100);
    await transitionDelay(CONNECTING_MS);
    if (mockUpdateAttempt === attempt) mockDesktopUpdateInstalled = true;
  } finally {
    if (mockUpdateAttempt === attempt) mockUpdateAttempt = null;
  }
}

export async function openDesktopReleases(): Promise<void> {
  await Promise.resolve();
}

let mockAutomaticUpdateChecks = false;
const desktopUpdateListeners = new Set<(notice: DesktopUpdate | null) => void>();

export async function getAutomaticUpdateChecks(): Promise<boolean> {
  return mockAutomaticUpdateChecks;
}

export async function setAutomaticUpdateChecks(enabled: boolean): Promise<void> {
  mockAutomaticUpdateChecks = enabled;
  const notice = await getDesktopUpdateNotice();
  desktopUpdateListeners.forEach((listener) => listener(notice));
}

export async function getDesktopUpdateNotice(): Promise<DesktopUpdate | null> {
  if (!mockAutomaticUpdateChecks) return null;
  const check = await checkDesktopUpdate();
  return check.status === "available" ? { ...check, staged: check.can_install } : null;
}

export async function listenDesktopUpdateNotice(
  handler: (notice: DesktopUpdate | null) => void,
): Promise<() => void> {
  desktopUpdateListeners.add(handler);
  return () => { desktopUpdateListeners.delete(handler); };
}

let mockVkAuthStatus: VkAuthStatus = { connected: false };

export async function getVkAuthStatus(): Promise<VkAuthStatus> {
  return { ...mockVkAuthStatus };
}

export async function startVkLogin(): Promise<VkAuthStatus> {
  await transitionDelay(PREPARE_MS);
  mockVkAuthStatus = {
    connected: true,
    user_id: "12345678",
    expires_at: Math.floor(Date.now() / 1000) + 86_400,
  };
  return { ...mockVkAuthStatus };
}

export async function openVkAuthInBrowser(): Promise<string> {
  return "https://oauth.vk.ru/authorize?client_id=7793118&scope=1073737727&redirect_uri=https://oauth.vk.ru/blank.html&display=page&response_type=token&revoke=1&v=5.199";
}

export async function completeVkLoginFromUrl(redirectUrl: string): Promise<VkAuthStatus> {
  await transitionDelay(PREPARE_MS);
  if (!redirectUrl.includes("access_token=")) {
    throw new Error("В вставленной ссылке не найден access_token");
  }
  mockVkAuthStatus = {
    connected: true,
    user_id: "12345678",
    expires_at: Math.floor(Date.now() / 1000) + 86_400,
  };
  return { ...mockVkAuthStatus };
}

export async function logoutVk(): Promise<VkAuthStatus> {
  await transitionDelay(DISCONNECTING_MS);
  mockVkAuthStatus = { connected: false };
  return { ...mockVkAuthStatus };
}

export async function testVkTurnCredentials(): Promise<VkTurnTestResult> {
  await transitionDelay(CONNECTING_MS);
  if (!mockVkAuthStatus.connected) {
    throw new Error("Сначала авторизуйтесь в сигнальном канале");
  }
  return {
    server_count: 2,
    primary_address: "192.0.2.10:3478",
    ttl_secs: 3600,
  };
}

export async function openMacosSettings(pane: MacosSettingsPane): Promise<void> {
  await transitionDelay(PREPARE_MS);
  if (pane === "login_items" && macosServiceKnobs.daemonStatus === "requires_approval") {
    macosServiceKnobs = { ...macosServiceKnobs, daemonStatus: "enabled" };
  }
}

export async function getDesktopPermissionsStatus(): Promise<DesktopPermissionsStatus> {
  const { daemonStatus, buildScenario, installKind, stale } = macosServiceKnobs;
  return {
    platform: "macos",
    service_installed: installKind !== "missing",
    service_needs_approval: daemonStatus === "requires_approval",
    service_version_mismatch: stale || buildScenario === "mismatch",
    tun_capable: mockSupportedModes.includes("tunnel"),
    kill_switch_capable: false,
  };
}

export async function startTvPairing(mode: TvPairingMode): Promise<TvPairingSession> {
  const lan_ip = "192.0.2.10";
  const port = 18765;
  const code = String(crypto.getRandomValues(new Uint32Array(1))[0] ?? 0).slice(-6).padStart(6, "0");
  const token = Array.from(crypto.getRandomValues(new Uint8Array(16)), (byte) => byte.toString(16).padStart(2, "0")).join("");
  mockTvPairing = {
    pair_url: `http://${lan_ip}:${port}/pair?t=${token}`,
    lan_ip,
    port,
    pairing_code: `${code.slice(0, 3)}-${code.slice(3)}`,
    mode,
    expires_at_unix: Math.floor(Date.now() / 1000) + 300,
  };
  return { ...mockTvPairing };
}

export async function stopTvPairing(): Promise<void> {
  mockTvPairing = null;
}

export async function getTvPairingStatus(): Promise<TvPairingSession | null> {
  if (mockTvPairing && mockTvPairing.expires_at_unix * 1000 <= Date.now()) {
    mockTvPairing = null;
  }
  return mockTvPairing && { ...mockTvPairing };
}

export async function onTvPairingReceived(handler: Handler<TvPairingReceivedPayload>): Promise<UnlistenFn> {
  return subscribe("tv-pairing-received", handler);
}

/** Simulate a phone completing the current one-time pairing session. */
export function __receiveMockTvPairing(payload: TvPairingReceivedPayload): boolean {
  if (
    !mockTvPairing || mockTvPairing.mode !== payload.mode
    || mockTvPairing.expires_at_unix * 1000 <= Date.now()
    || (payload.mode === "vk_auth") !== (payload.payload_kind === "vk_token")
  ) return false;
  mockTvPairing = null;
  emitMockEvent("tv-pairing-received", payload);
  return true;
}

export async function onUpdateProgress(handler: Handler<UpdateProgressEvent>): Promise<UnlistenFn> {
  return subscribe("desktop-update-progress", handler);
}

export async function openExternalUrl(url: string): Promise<void> {
  window.open(url, "_blank", "noopener,noreferrer");
}
