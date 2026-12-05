import { useEffect, useState } from "react";
import { Toaster } from "sonner";

import { AppChrome } from "@/design-system/neo/layout/AppChrome";
import { MobileApp } from "@/platforms/mobile/MobileApp";

import { DesktopApp } from "./App";
import { initAppForeground } from "@/shared/platform/appForeground";
import * as api from "@/shared/ipc/tauri";
import type { AppSurface } from "@/types";

const SURFACE_KEY = "fracture_surface";
const MOCK_BANNER_MS = 2500;

function resolveWebSurface(): AppSurface {
  if (typeof window === "undefined") {
    return "desktop";
  }
  const fromUrl = new URLSearchParams(window.location.search).get("surface");
  if (fromUrl === "mobile" || fromUrl === "desktop") {
    window.localStorage.setItem(SURFACE_KEY, fromUrl);
    return fromUrl;
  }
  const stored = window.localStorage.getItem(SURFACE_KEY);
  return stored === "mobile" ? "mobile" : "desktop";
}

export function AppShell() {
  const [surface, setSurface] = useState<AppSurface | "loading">("loading");
  const [mockBanner, setMockBanner] = useState<string | null>(null);

  useEffect(() => {
    if (!api.isTauriRuntime()) {
      if (__MOCK_IPC__) {
        const next = resolveWebSurface();
        setSurface(next);
        setMockBanner(`Web-mock · surface=${next}`);
        const timer = window.setTimeout(() => setMockBanner(null), MOCK_BANNER_MS);
        return () => window.clearTimeout(timer);
      }

      // Browser without Tauri and without mock IPC — not a fake web-mock session.
      // Failure/recovery messaging comes from useDesktopApp (toast + recovery UI).
      setSurface("desktop");
      return;
    }

    void (async () => {
      try {
        const value = await api.getAppSurface();
        setSurface(value === "mobile" ? "mobile" : "desktop");
      } catch {
        setSurface("desktop");
      }
    })();
  }, []);

  useEffect(() => {
    if (surface === "loading") {
      return;
    }
    return initAppForeground(surface === "mobile" ? "mobile" : "desktop");
  }, [surface]);

  const chromeSurface = surface === "mobile" ? "mobile" : "desktop";

  return (
    <AppChrome surface={chromeSurface}>
      {mockBanner ? (
        <div
          role="status"
          className="shrink-0 border-b border-outline-variant/20 bg-surface-container/80 px-3 py-1 text-center font-code-sm text-[11px] text-on-surface-variant"
        >
          {mockBanner}
        </div>
      ) : null}
      {surface === "loading" ? (
        <div
          className="flex flex-1 items-center justify-center p-4 text-sm text-on-surface-variant"
          role="status"
        >
          Загрузка…
        </div>
      ) : surface === "mobile" ? (
        <MobileApp />
      ) : (
        <DesktopApp />
      )}
      <Toaster
        richColors
        position={surface === "mobile" ? "top-center" : "top-right"}
        mobileOffset={
          surface === "mobile"
            ? { top: "calc(env(safe-area-inset-top, 0px) + 12px)" }
            : undefined
        }
      />
    </AppChrome>
  );
}
