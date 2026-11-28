import { AlertTriangle } from "lucide-react";

import { NeoButton } from "@/design-system/neo";
import {
  macosServiceInstallKindLabel,
  macosServiceUpgradeCopy,
  shouldShowMacosServiceUpgradeBanner,
} from "@/shared/platform/macosServiceUpgrade";
import type { MacosServiceFreshnessView } from "@/types";
import { cn } from "@/shared/ui/utils";

export interface MacosServiceUpgradeBannerProps {
  freshness: MacosServiceFreshnessView | null;
  busy?: boolean;
  className?: string;
  onUpgradeUnsigned: () => void | Promise<void>;
  onRegisterSigned: () => void | Promise<void>;
  onOpenSetupWizard: () => void;
}

export function MacosServiceUpgradeBanner({
  freshness,
  busy = false,
  className,
  onUpgradeUnsigned,
  onRegisterSigned,
  onOpenSetupWizard,
}: MacosServiceUpgradeBannerProps) {
  if (!shouldShowMacosServiceUpgradeBanner(freshness)) {
    return null;
  }

  const copy = macosServiceUpgradeCopy(freshness!);

  const handlePrimary = () => {
    switch (copy.primaryAction) {
      case "upgrade_unsigned":
        void onUpgradeUnsigned();
        break;
      case "register_signed":
        void onRegisterSigned();
        break;
      case "open_setup_wizard":
        onOpenSetupWizard();
        break;
    }
  };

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
          <AlertTriangle
            className="mt-0.5 size-5 shrink-0 text-tertiary-fixed"
            aria-hidden
          />
          <div className="min-w-0 space-y-1">
            <p className="font-label-caps text-label-caps text-on-surface">
              {copy.title}
            </p>
            <p className="font-body-md text-body-md text-on-surface-variant">
              {copy.body}
            </p>
            <details className="rounded-md border border-outline-variant/30 bg-surface-container-low/40 p-2 text-sm text-on-surface-variant">
              <summary className="cursor-pointer font-label-caps text-label-caps uppercase tracking-widest text-on-surface">
                Подробнее
              </summary>
              <div className="mt-2 space-y-2">
                <p>{copy.detail}</p>
                <p>
                  Тип установки:{" "}
                  {macosServiceInstallKindLabel(freshness!.install_kind)}
                </p>
                {(copy.showSecondaryUnsigned || copy.showSecondarySigned) && (
                  <div className="flex flex-wrap items-center gap-2">
                    {copy.showSecondaryUnsigned && (
                      <NeoButton
                        variant="secondary"
                        size="sm"
                        disabled={busy}
                        onClick={() => void onUpgradeUnsigned()}
                      >
                        Обновить службу
                      </NeoButton>
                    )}
                    {copy.showSecondarySigned && (
                      <NeoButton
                        variant="secondary"
                        size="sm"
                        disabled={busy}
                        onClick={() => void onRegisterSigned()}
                      >
                        Перерегистрировать службу
                      </NeoButton>
                    )}
                  </div>
                )}
              </div>
            </details>
          </div>
        </div>

        <div className="flex shrink-0 flex-wrap items-center gap-2">
          <NeoButton
            variant="primary"
            size="sm"
            disabled={busy}
            onClick={handlePrimary}
          >
            {copy.primaryLabel}
          </NeoButton>
        </div>
      </div>
    </div>
  );
}
