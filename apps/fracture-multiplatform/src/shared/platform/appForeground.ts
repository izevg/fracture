import { useSyncExternalStore } from "react";

import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";

import { isTauriRuntime, listenSettingsWindowVisibility } from "@/shared/ipc/tauri";

export type AppForegroundSurface = "desktop" | "mobile";

let documentVisible =
  typeof document === "undefined" ? true : document.visibilityState === "visible";
let settingsWindowVisible = true;
let surface: AppForegroundSurface = "desktop";

const listeners = new Set<() => void>();

function notify(): void {
  for (const listener of listeners) {
    listener();
  }
}

/** True when UI polling should run at foreground rates (visible tab + settings window shown). */
export function isAppForeground(): boolean {
  if (surface === "mobile") {
    return documentVisible;
  }
  return documentVisible && settingsWindowVisible;
}

export function configureAppForeground(nextSurface: AppForegroundSurface): void {
  if (surface === nextSurface) {
    return;
  }
  surface = nextSurface;
  notify();
}

export function subscribeAppForeground(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function useAppForeground(): boolean {
  return useSyncExternalStore(
    subscribeAppForeground,
    isAppForeground,
    isAppForeground,
  );
}

/** Mount once from AppShell after surface is known. */
export function initAppForeground(nextSurface: AppForegroundSurface): () => void {
  surface = nextSurface;

  const onDocumentVisibility = () => {
    const nextVisible = document.visibilityState === "visible";
    if (nextVisible === documentVisible) {
      return;
    }
    documentVisible = nextVisible;
    notify();
  };

  document.addEventListener("visibilitychange", onDocumentVisibility);

  let unlistenSettingsWindow: (() => void) | null = null;
  let cancelled = false;

  if (isTauriRuntime() && nextSurface === "desktop") {
    void (async () => {
      try {
        const window = getCurrentWebviewWindow();
        settingsWindowVisible = await window.isVisible();
        if (!cancelled) {
          notify();
        }
      } catch {
        // Non-Tauri dev shell or missing permission — keep default true.
      }

      try {
        unlistenSettingsWindow = await listenSettingsWindowVisibility(
          ({ visible }) => {
            if (visible === settingsWindowVisible) {
              return;
            }
            settingsWindowVisible = visible;
            notify();
          },
        );
      } catch {
        // Event bridge unavailable outside desktop runtime.
      }
    })();
  }

  notify();

  return () => {
    cancelled = true;
    document.removeEventListener("visibilitychange", onDocumentVisibility);
    unlistenSettingsWindow?.();
    unlistenSettingsWindow = null;
  };
}
