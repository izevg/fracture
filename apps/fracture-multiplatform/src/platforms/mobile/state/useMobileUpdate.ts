import { useState } from "react";
import { useDesktopUpdateNotice } from "@/features/settings";
import { checkDesktopUpdate } from "@/shared/ipc/tauri";
import type { UpdateOffer } from "./navigation";

const SKIPPED_VERSION = "fracture.mobile.skipped-update";

export function useMobileUpdate() {
  const notice = useDesktopUpdateNotice();
  const [manualOffer, setManualOffer] = useState<UpdateOffer | null>(null);
  const [dismissedVersion, setDismissedVersion] = useState<string | null>(null);
  const [skippedVersion, setSkippedVersion] = useState(() => {
    try {
      return localStorage.getItem(SKIPPED_VERSION);
    } catch (error) {
      console.warn("[fracture] could not read skipped update", error);
      return null;
    }
  });
  const [status, setStatus] = useState<"idle" | "checking" | "current" | "error">("idle");

  const offer = manualOffer ?? notice;
  const banner = offer?.version !== dismissedVersion && offer?.version !== skippedVersion ? offer : null;

  async function check() {
    setStatus("checking");
    try {
      const update = await checkDesktopUpdate();
      setManualOffer(update.status === "available" ? update : null);
      setStatus(update.status === "available" ? "idle" : "current");
      return update.status === "available" ? update : null;
    } catch (error) {
      console.warn("[fracture] Android update check failed", error);
      setStatus("error");
      return null;
    }
  }

  function dismiss(version: string) {
    setDismissedVersion(version);
  }

  function skip(version: string) {
    setSkippedVersion(version);
    try {
      localStorage.setItem(SKIPPED_VERSION, version);
    } catch (error) {
      console.warn("[fracture] could not save skipped update", error);
    }
  }

  return { offer, banner, status, check, dismiss, skip };
}
