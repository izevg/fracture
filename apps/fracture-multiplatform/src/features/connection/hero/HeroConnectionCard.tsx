import { useEffect, useId, useState } from "react";
import { ArrowRight, Power } from "lucide-react";

import { NeoBadge, NeoButton, NeoPanel } from "@/design-system/neo";
import { connectionPhaseLabel, togglePolicy, type ConnectionPhase } from "@/shared/connection/phase";
import { formatSessionUptime } from "@/shared/format/metric";
import { cn } from "@/shared/ui/utils";
import type { FeatureVariant } from "@/types";

export interface HeroConnectionCardProps {
  variant: FeatureVariant;
  phase: ConnectionPhase;
  serverTitle: string;
  protocolLine?: string | null;
  connectedSinceMs?: number | null;
  socksPort?: number | null;
  httpPort?: number | null;
  xrayVersion?: string | null;
  busy?: boolean;
  onConnect: () => void;
  onDisconnect: () => void;
  onChangeServer: () => void;
}

export function HeroConnectionCard({
  variant, phase, serverTitle, protocolLine, connectedSinceMs, socksPort, httpPort, xrayVersion,
  busy = false, onConnect, onDisconnect, onChangeServer,
}: HeroConnectionCardProps) {
  const headingId = useId();
  const [now, setNow] = useState(Date.now);
  const connected = phase === "connected";
  const reconnecting = phase === "reconnecting";
  const ctaSize = variant === "tv" ? "min-h-[60px]" : variant === "desktop" ? "min-h-[44px]" : "min-h-[48px]";
  const toggle = togglePolicy(phase);
  const stopping = toggle.intent === "stop";

  useEffect(() => {
    if (!connectedSinceMs || !(connected || reconnecting)) return;
    const timer = window.setInterval(() => setNow(Date.now()), 1_000);
    return () => window.clearInterval(timer);
  }, [connected, connectedSinceMs, reconnecting]);

  return (
    <NeoPanel
      elevated
      role="region"
      aria-labelledby={headingId}
      className={cn("grid gap-4 border-s-4 border-s-outline-variant/40 p-4", variant !== "mobile" && "p-6", connected && "border-s-primary-fixed")}
    >
      <header className="flex flex-wrap items-center justify-between gap-2">
        <NeoBadge
          variant={connected ? "connected" : reconnecting ? "reconnecting" : "default"}
          live={connected}
          className="rounded-full"
          role="status"
        >
          {connectionPhaseLabel(phase)}
        </NeoBadge>
        {(connected || reconnecting) && connectedSinceMs != null && (
          <span className="font-mono text-sm tabular-nums text-primary-fixed" aria-label="Длительность подключения">
            {formatSessionUptime(connectedSinceMs, now)}
          </span>
        )}
      </header>
      <div className="grid gap-1">
        <h2 id={headingId} className="font-display text-headline-lg-mobile text-on-surface">{serverTitle}</h2>
        {protocolLine && <p className="font-mono text-sm text-tertiary-fixed">{protocolLine}</p>}
      </div>
      <NeoButton
        type="button"
        variant={stopping ? "secondary" : "primary"}
        className={ctaSize}
        disabled={busy || toggle.disabled}
        onClick={stopping ? onDisconnect : onConnect}
      >
        <Power aria-hidden className="size-4" /> {stopping ? "Отключить" : "Подключить"}
      </NeoButton>
      <footer className="flex flex-wrap items-center justify-between gap-2 border-t border-outline-variant/30 pt-2">
        <div className="flex flex-wrap gap-x-3 gap-y-1 font-mono text-xs tabular-nums text-on-surface-variant">
          {socksPort != null && <span>SOCKS5 :{socksPort}</span>}
          {httpPort != null && <span>HTTP :{httpPort}</span>}
          {xrayVersion && <span>Xray {xrayVersion}</span>}
        </div>
        <NeoButton type="button" variant="ghost" className={cn(ctaSize, "text-tertiary-fixed")} onClick={onChangeServer}>
          Сменить сервер <ArrowRight aria-hidden className="size-4" />
        </NeoButton>
      </footer>
    </NeoPanel>
  );
}
