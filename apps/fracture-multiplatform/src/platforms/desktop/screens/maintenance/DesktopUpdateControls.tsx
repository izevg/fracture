import { useEffect, useState } from "react";
import { Download, ExternalLink, RefreshCw } from "lucide-react";

import { NeoBadge, NeoButton, NeoPanel, NeoSwitch } from "@/design-system/neo";
import { checkDesktopUpdate, getAutomaticUpdateChecks, openDesktopReleases, setAutomaticUpdateChecks } from "@/shared/ipc/tauri";
import type { DesktopUpdate } from "@/types";

type Offer = Extract<DesktopUpdate, { status: "available" }>;

export function DesktopUpdateControls({ version, offer, onOpenUpdate, onWhatsNew }: {
  version?: string;
  offer?: Offer | null;
  onOpenUpdate?: (offer: Offer) => void;
  onWhatsNew: () => void;
}) {
  const [automatic, setAutomatic] = useState<boolean | null>(null);
  const [saving, setSaving] = useState(false);
  const [checking, setChecking] = useState(false);
  const [result, setResult] = useState("");

  useEffect(() => {
    let current = true;
    void getAutomaticUpdateChecks().then((enabled) => {
      if (current) setAutomatic(enabled);
    }).catch((error: unknown) => {
      console.warn("[fracture] could not load automatic update checks", error);
      if (current) setResult("Настройки автоматической проверки недоступны.");
    });
    return () => { current = false; };
  }, []);

  async function changeAutomatic(enabled: boolean) {
    setSaving(true);
    try {
      await setAutomaticUpdateChecks(enabled);
      setAutomatic(enabled);
      setResult("");
    } catch (error) {
      console.warn("[fracture] could not save automatic update checks", error);
      setResult("Не удалось сохранить настройку обновлений.");
    } finally {
      setSaving(false);
    }
  }

  async function check() {
    setChecking(true);
    setResult("");
    try {
      const update = await checkDesktopUpdate();
      switch (update.status) {
        case "available":
          onOpenUpdate?.(update);
          break;
        case "up_to_date":
          setResult("Установлена актуальная версия.");
          break;
        case "unavailable":
          setResult("Публичных стабильных релизов пока нет.");
          break;
      }
    } catch (error) {
      console.warn("[fracture] desktop update check failed", error);
      setResult("Не удалось проверить обновления.");
    } finally {
      setChecking(false);
    }
  }

  return (
    <NeoPanel className="grid gap-3 p-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 className="font-display text-lg">Обновления</h2>
        {version && <NeoBadge>Клиент v{version.replace(/^v/i, "")}</NeoBadge>}
      </div>
      <div className="flex flex-wrap gap-2">
        {offer && onOpenUpdate && (
          <NeoButton onClick={() => onOpenUpdate(offer)}><Download aria-hidden className="size-4" /> Доступна v{offer.version.replace(/^v/i, "")}</NeoButton>
        )}
        <NeoButton variant="secondary" onClick={onWhatsNew}>Что нового</NeoButton>
        <NeoButton variant="ghost" disabled={checking} onClick={() => void check()}>
          <RefreshCw aria-hidden className="size-4" /> {checking ? "Проверяем…" : "Проверить обновления"}
        </NeoButton>
      </div>
      <details className="border-t border-outline-variant/35">
        <summary className="neo-focus-ring min-h-11 cursor-pointer content-center text-sm">Настройки обновлений</summary>
        <div className="flex min-h-11 flex-wrap items-center justify-between gap-2 text-sm">
          Проверять обновления автоматически
          <NeoSwitch aria-label="Проверять обновления автоматически" checked={automatic ?? false}
            disabled={automatic === null || saving} className="min-h-11"
            onCheckedChange={(checked) => void changeAutomatic(checked)} />
        </div>
        <NeoButton variant="ghost" onClick={() => void openDesktopReleases().catch((error: unknown) => {
          console.warn("[fracture] could not open desktop releases", error);
          setResult("Не удалось открыть список релизов.");
        })}>Релизы на GitHub <ExternalLink aria-hidden className="size-4" /></NeoButton>
      </details>
      {result && <p role="status" className="text-sm text-on-surface-variant">{result}</p>}
    </NeoPanel>
  );
}
