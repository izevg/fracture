import { useEffect, useState } from "react";

export type NavMode = "bottom" | "rail" | "tv";

/** Landscape or tablet-width — rail chrome. Portrait phone — bottom bar. */
export const NAV_RAIL_MEDIA = "(orientation: landscape), (min-width: 600px)";

/** Optional until BE-07 `getDeviceProfile`. Missing / false → tv off. */
export interface NavDeviceProfile {
  is_tv?: boolean;
}

function isNavMode(value: string | null): value is NavMode {
  return value === "bottom" || value === "rail" || value === "tv";
}

/** Dev-only `?nav=tv|rail|bottom`. Production builds always return null. */
export function readDevNavOverride(
  search: string = typeof window === "undefined" ? "" : window.location.search,
): NavMode | null {
  if (!import.meta.env.DEV) {
    return null;
  }
  const value = new URLSearchParams(search).get("nav");
  return isNavMode(value) ? value : null;
}

export function resolveNavMode(
  railMatches: boolean,
  profile?: NavDeviceProfile | null,
  devOverride?: NavMode | null,
): NavMode {
  if (devOverride) {
    return devOverride;
  }
  if (profile?.is_tv) {
    return "tv";
  }
  return railMatches ? "rail" : "bottom";
}

function readRailMatches(): boolean {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") {
    return false;
  }
  return window.matchMedia(NAV_RAIL_MEDIA).matches;
}

export function useNavMode(profile?: NavDeviceProfile | null): NavMode {
  const [railMatches, setRailMatches] = useState(readRailMatches);

  useEffect(() => {
    if (typeof window.matchMedia !== "function") {
      return;
    }
    const media = window.matchMedia(NAV_RAIL_MEDIA);
    const onChange = () => {
      setRailMatches(media.matches);
    };
    onChange();
    media.addEventListener("change", onChange);
    return () => {
      media.removeEventListener("change", onChange);
    };
  }, []);

  const mode = resolveNavMode(railMatches, profile, readDevNavOverride());

  useEffect(() => {
    document.documentElement.dataset.navMode = mode;
    return () => {
      delete document.documentElement.dataset.navMode;
    };
  }, [mode]);

  return mode;
}
