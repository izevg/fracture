import type {
  AndroidVpnStatus,
  MobileRuntimeView,
  StatusSnapshot,
  StatusView,
} from "@/types";

export type ConnectionPhase =
  | "idle"
  | "preparing"
  | "connecting"
  | "connected"
  | "reconnecting"
  | "disconnecting"
  | "error"
  | "blocked";

export interface DesktopPhaseInput {
  status: StatusView | null;
  hasSubscription: boolean;
  hasValidatedProfile: boolean;
}

export interface AndroidPhaseInput {
  vpnStatus: AndroidVpnStatus | null;
  runtime: MobileRuntimeView | null;
  hasSubscription: boolean;
  hasValidatedProfile: boolean;
}

export type ToggleIntent = "start" | "stop";

export interface TogglePolicy {
  disabled: boolean;
  intent: ToggleIntent;
}

const PHASE_LABELS: Record<ConnectionPhase, string> = {
  idle: "Отключено",
  preparing: "Подготовка…",
  connecting: "Подключение…",
  connected: "Подключено",
  reconnecting: "Переподключение…",
  disconnecting: "Отключение…",
  error: "Ошибка",
  blocked: "Недоступно",
};

const ANDROID_BLOCKED_STATES = new Set([
  // Permission and subscription statuses can outlive the condition that produced
  // them. With a valid profile, the next connect attempt can request consent.
  "another_vpn_active",
  "xray_runtime_missing",
]);

export function connectionPhaseLabel(phase: ConnectionPhase): string {
  return PHASE_LABELS[phase];
}

export function isTelemetryActive(phase: ConnectionPhase): boolean {
  return phase === "connected" || phase === "reconnecting";
}

/**
 * True while a session exists or is being set up/torn down. A mode write in
 * any of these phases needs confirmation (or must wait, see `disconnecting`).
 */
export function isConnectionActivePhase(phase: ConnectionPhase): boolean {
  return (
    phase === "preparing" ||
    phase === "connecting" ||
    phase === "connected" ||
    phase === "reconnecting" ||
    phase === "disconnecting"
  );
}

export function isConnectingVisual(phase: ConnectionPhase): boolean {
  return (
    phase === "preparing" ||
    phase === "connecting" ||
    phase === "reconnecting" ||
    phase === "disconnecting"
  );
}

export function togglePolicy(
  phase: ConnectionPhase,
  proxyEnabled = false,
): TogglePolicy {
  switch (phase) {
    case "disconnecting":
      return { disabled: true, intent: "stop" };
    case "preparing":
    case "connecting":
    case "reconnecting":
    case "connected":
      return { disabled: false, intent: "stop" };
    case "error":
      return proxyEnabled
        ? { disabled: false, intent: "stop" }
        : { disabled: false, intent: "start" };
    case "blocked":
      return proxyEnabled
        ? { disabled: false, intent: "stop" }
        : { disabled: true, intent: "start" };
    case "idle":
      return { disabled: false, intent: "start" };
  }
}

export function desktopConnectionPhase({
  status,
  hasSubscription,
  hasValidatedProfile,
}: DesktopPhaseInput): ConnectionPhase {
  if (status) {
    const snapshot = status.snapshot;
    if (status.recovery_hint === "recovering") {
      return "reconnecting";
    }
    if (status.label === "connected" || isDesktopConnected(snapshot)) {
      return "connected";
    }
    if (status.label === "error") {
      return "error";
    }

    const { engine, proxy } = snapshot;
    if (engine.running && !engine.listening) {
      return "connecting";
    }
    // Proxy applied but engine gone without an error: service is auto-restarting
    // it. Stop must stay enabled, so this is `reconnecting`, never `disconnecting`
    // (that phase comes only from the local overlay).
    // Only while the binary exists and the service has not given up.
    if (
      !engine.running &&
      proxy.enabled &&
      engine.xray_bin_found !== false
    ) {
      return "reconnecting";
    }
    // Steady stale state (user wants on, proxy off, engine stopped, no busy
    // overlay) falls through to idle/blocked — never a permanent "Подготовка…".
  }

  if (
    !hasSubscription ||
    !hasValidatedProfile ||
    status?.snapshot.engine.xray_bin_found === false
  ) {
    return "blocked";
  }
  return "idle";
}

export function androidConnectionPhase({
  vpnStatus,
  runtime,
  hasSubscription,
  hasValidatedProfile,
}: AndroidPhaseInput): ConnectionPhase {
  if (runtime?.vpn_phase === "not_available") {
    return "blocked";
  }
  if (vpnStatus) {
    switch (vpnStatus.state) {
      case "preparing":
        return "preparing";
      case "connecting":
        return "connecting";
      case "connected":
        return "connected";
      case "reconnecting":
        return "reconnecting";
      case "disconnecting":
        return "disconnecting";
      case "error":
        return "error";
      default:
        if (ANDROID_BLOCKED_STATES.has(vpnStatus.state)) {
          return "blocked";
        }
        break;
    }
  }
  if (!hasSubscription || !hasValidatedProfile) {
    return "blocked";
  }
  return "idle";
}

export function mergePhaseOverlay(
  base: ConnectionPhase,
  overlay: ConnectionPhase | null,
): ConnectionPhase {
  if (overlay == null) {
    return base;
  }
  if (overlay === "disconnecting") {
    if (base === "idle" || base === "blocked") {
      return base;
    }
    return "disconnecting";
  }
  if (overlay === "preparing" || overlay === "connecting") {
    if (
      base === "connected" ||
      base === "reconnecting" ||
      base === "error" ||
      base === "blocked" ||
      base === "connecting" ||
      base === "preparing"
    ) {
      return base;
    }
    return overlay;
  }
  return base;
}

function isDesktopConnected(snapshot: StatusSnapshot): boolean {
  return snapshot.proxy.enabled && snapshot.engine.listening && snapshot.engine.running;
}
