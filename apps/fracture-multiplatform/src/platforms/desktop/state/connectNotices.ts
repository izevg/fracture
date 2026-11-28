import { CONNECTION_MODE_UNSUPPORTED, fallbackSupportedMode } from "@/features/connection";
import { IPC_EXTRA_KIND_COPY, ipcErrorCopy, parseIpcErrorKind } from "@/shared/copy/errorCopy";
import type { ConnectionMode } from "@/types";

/**
 * Inline copy for a failed Connect. Matches on the typed IPC kind only (never message
 * text); kinds without dedicated copy fall back to the generic toast copy.
 */
export function connectErrorMessage(err: unknown, mode: ConnectionMode): string {
  const kind: string | null = parseIpcErrorKind(err);
  switch (kind) {
    case "unsupported":
      return CONNECTION_MODE_UNSUPPORTED[mode];
    case "egress_unreachable":
      return IPC_EXTRA_KIND_COPY.egress_unreachable;
    default:
      return ipcErrorCopy(err);
  }
}

export interface UnsupportedModeNotice {
  mode: ConnectionMode;
  /** Supported mode to offer a one-click switch to. */
  fallback: ConnectionMode;
}

/** Pure selector: the persisted mode is unsupported and a supported alternative exists. */
export function unsupportedModeNotice(
  supportedModes: readonly ConnectionMode[] | null | undefined,
  persisted: ConnectionMode,
): UnsupportedModeNotice | null {
  const fallback = fallbackSupportedMode(supportedModes, persisted);
  return fallback ? { mode: persisted, fallback } : null;
}

/** Success toast text from the mode the service actually runs, not the stale baseline. */
export function connectedToast(effectiveMode: ConnectionMode): string {
  return effectiveMode === "tunnel" ? "Туннель включён" : "Прокси включён";
}
