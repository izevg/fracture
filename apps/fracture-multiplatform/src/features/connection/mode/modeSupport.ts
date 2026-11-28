import type { ConnectionMode } from "@/types";

/**
 * Platform support is a Rust fact (`StatusSnapshot.supported_modes`). An empty or
 * missing list comes from an old service and means "unknown": allow every mode.
 */
export function isModeSupported(
  supportedModes: readonly ConnectionMode[] | null | undefined,
  mode: ConnectionMode,
): boolean {
  if (!supportedModes || supportedModes.length === 0) return true;
  return supportedModes.includes(mode);
}

/** The mode to offer instead of an unsupported one, or null when nothing better exists. */
export function fallbackSupportedMode(
  supportedModes: readonly ConnectionMode[] | null | undefined,
  mode: ConnectionMode,
): ConnectionMode | null {
  if (!supportedModes || supportedModes.includes(mode)) return null;
  return supportedModes[0] ?? null;
}
