import { useState } from "react";

import { useDesktopUpdateNotice } from "@/features/settings";

const STORAGE_KEY = "fracture.desktop.update-dismissal";
const SNOOZE_MS = 24 * 60 * 60 * 1000;
const CURRENT_RELEASE_NOTES = [
  "### Новое",
  "- Сигнальный канал WebRTC может использоваться как дополнительный путь подключения.",
  "- Проверка обновлений и установка подписанных выпусков прямо из приложения.",
  "### Улучшено",
  "- Экран подключения использует меньше ресурсов процессора.",
  "### Исправлено",
  "- После отключения восстанавливаются системный прокси, маршруты и DNS macOS.",
].join("\n");

type Dismissal = { version: string; until: number | null };
type Offer = NonNullable<ReturnType<typeof useDesktopUpdateNotice>>;

function releaseKey(version: string) {
  return `fracture.desktop.release.${version.replace(/^v/i, "")}`;
}

export function desktopReleaseNotes(version: string): string {
  try {
    const notes = localStorage.getItem(releaseKey(version));
    if (notes) return notes;
  } catch (error) {
    console.warn("[fracture] release notes could not be loaded", error);
  }
  return version.replace(/^v/i, "") === "1.1.0" ? CURRENT_RELEASE_NOTES : "";
}

function readDismissal(): Dismissal | null {
  try {
    const stored = localStorage.getItem(STORAGE_KEY);
    if (!stored) return null;
    const value: unknown = JSON.parse(stored);
    if (value && typeof value === "object" && "version" in value && "until" in value
      && typeof value.version === "string" && (typeof value.until === "number" || value.until === null)) {
      return { version: value.version, until: value.until };
    }
  } catch (error) {
    console.warn("[fracture] update dismissal could not be loaded", error);
  }
  return null;
}

export function useDesktopRelease() {
  const notice = useDesktopUpdateNotice();
  const [dismissal, setDismissal] = useState(readDismissal);
  const [openOffer, setOpenOffer] = useState<Offer | null>(null);
  const suppressed = notice && dismissal?.version === notice.version
    && (dismissal.until === null || dismissal.until > Date.now());

  function dismiss(version: string, until: number | null) {
    const next = { version, until };
    setDismissal(next);
    setOpenOffer(null);
    try {
      localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
    } catch (error) {
      console.warn("[fracture] update dismissal could not be saved", error);
    }
  }

  function openUpdate(offer: Offer) {
    setOpenOffer(offer);
    try {
      if (offer.notes) localStorage.setItem(releaseKey(offer.version), offer.notes);
    } catch (error) {
      console.warn("[fracture] release notes could not be saved", error);
    }
  }

  return {
    visibleNotice: suppressed ? null : notice,
    openOffer,
    openUpdate,
    closeUpdate: () => setOpenOffer(null),
    remindLater: (version: string) => dismiss(version, Date.now() + SNOOZE_MS),
    skipVersion: (version: string) => dismiss(version, null),
  };
}
