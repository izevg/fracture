import { AlertTriangle } from "lucide-react";

import { NeoButton } from "../controls/NeoButton";
import {
  macosServiceUpgradeCopy,
  shouldShowMacosServiceUpgradeBanner,
} from "@/shared/platform/macosServiceUpgrade";
import type { MacosServiceFreshnessView } from "@/types";
import { cn } from "@/shared/ui/utils";

export interface MacosServiceUpgradeBannerProps {
  freshness: MacosServiceFreshnessView | null;
  busy?: boolean;
  className?: string;
  onUpgrade: () => void | Promise<void>;
}

export function MacosServiceUpgradeBanner({
  freshness,
  busy = false,
  className,
  onUpgrade,
}: MacosServiceUpgradeBannerProps) {
  if (!freshness || !shouldShowMacosServiceUpgradeBanner(freshness)) return null;

  const copy = macosServiceUpgradeCopy(freshness);
  return (
    <div
      role="status"
      className={cn(
        "shrink-0 border-b border-tertiary-fixed/30 bg-tertiary-container/15 px-4 py-3 md:px-6",
        className,
      )}
    >
      <div className="mx-auto flex w-full max-w-7xl flex-col gap-3 md:flex-row md:items-center md:justify-between">
        <div className="flex min-w-0 items-start gap-3">
          <AlertTriangle className="mt-0.5 size-5 shrink-0 text-tertiary-fixed" aria-hidden />
          <div className="min-w-0 space-y-1">
            <p className="font-label-caps text-label-caps text-on-surface">{copy.title}</p>
            <p className="font-body-md text-body-md text-on-surface-variant">{copy.body}</p>
            <details className="text-sm text-on-surface-variant">
              <summary className="min-h-11 cursor-pointer content-center text-on-surface neo-focus-ring">
                Версии
              </summary>
              <p>{copy.detail}</p>
            </details>
          </div>
        </div>
        <NeoButton variant="primary" disabled={busy} onClick={() => void onUpgrade()}>
          Обновить службу
        </NeoButton>
      </div>
    </div>
  );
}
