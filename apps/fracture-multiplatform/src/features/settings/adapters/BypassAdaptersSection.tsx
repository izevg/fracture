import { Video } from "lucide-react";

import { NeoBadge, NeoPanel } from "@/design-system/neo";
import { WEBRTC_SIGNALING_LABEL } from "@/shared/constants";
import type { FeatureVariant, TvPairingMode } from "@/types";

import { RelayAuthPanel } from "../relay-auth";

export interface BypassAdaptersSectionProps {
  variant: FeatureVariant;
  webRtcReady: boolean;
  /** Opens the TV pairing flow and resolves after it closes so authorization status can be refreshed. */
  onStartTvPairing?: (mode: TvPairingMode) => void | Promise<void>;
}

export function BypassAdaptersSection({ variant, webRtcReady, onStartTvPairing }: BypassAdaptersSectionProps) {
  return (
    <section aria-label="Адаптеры обхода" className="grid gap-3">
      {variant !== "tv" && <h2 className="font-display text-lg text-on-surface">Адаптеры обхода</h2>}
      <RelayAuthPanel variant={variant} onStartTvPairing={onStartTvPairing} />
      <NeoPanel className="flex flex-wrap items-center gap-3 p-4">
        <span className="grid size-11 shrink-0 place-items-center rounded-lg border border-tertiary-fixed/25 bg-tertiary-fixed/10 text-tertiary-fixed">
          <Video aria-hidden className="size-5" />
        </span>
        <div className="min-w-40 flex-1">
          <h3 className="font-display font-semibold text-on-surface">{WEBRTC_SIGNALING_LABEL}</h3>
          <p className="text-sm text-on-surface-variant">Параметры медиа-сигналинга берутся из подписки.</p>
        </div>
        <NeoBadge variant={webRtcReady ? "connected" : "default"}>
          {webRtcReady ? "Готов · из подписки" : "Нет в подписке"}
        </NeoBadge>
      </NeoPanel>
    </section>
  );
}
