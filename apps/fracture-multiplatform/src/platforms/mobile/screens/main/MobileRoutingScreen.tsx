import { useId, useState } from "react";
import { Network, RefreshCw, Shield, Smartphone } from "lucide-react";

import { NeoBadge, NeoButton, NeoPanel, SegmentedTabs } from "@/design-system/neo";
import { featureAvailability } from "@/features/profile";
import { RulesEditor } from "@/features/routing";
import { cn } from "@/shared/ui/utils";
import type { MobileVariant } from "@/platforms/mobile/state/navigation";
import type { UseMobileAppReturn } from "@/platforms/mobile/useMobileApp";

const tabs = [
  { value: "mode", label: "Режим" },
  { value: "rules", label: "Правила" },
  { value: "apps", label: "Приложения" },
] as const;

export interface AppRoutingEntry {
  id: string;
  label: string;
  direct: boolean;
}

export function AppRoutingTiles({ apps, onToggle, emptyText }: {
  apps: readonly AppRoutingEntry[];
  onToggle?: (id: string) => void;
  emptyText: string;
}) {
  return (
    <NeoPanel className="grid content-start gap-3 p-4">
      <h2 className="flex items-center gap-2 font-display text-lg">
        <Smartphone className="size-5 text-tertiary-fixed" aria-hidden /> Приложения напрямую
      </h2>
      {apps.length === 0 ? <p className="text-sm text-on-surface-variant">{emptyText}</p> : (
        <div className="grid gap-2">
          {apps.map(({ id, label, direct }) => (
            <NeoButton
              key={id}
              variant="secondary"
              aria-pressed={direct}
              disabled={!onToggle}
              className="min-h-14 justify-between"
              onClick={() => onToggle?.(id)}
            >
              {label} <NeoBadge variant={direct ? "connected" : "meta"}>{direct ? "Напрямую" : "Через VPN"}</NeoBadge>
            </NeoButton>
          ))}
        </div>
      )}
    </NeoPanel>
  );
}

export function MobileRoutingScreen({ app, variant = "mobile", applications }: {
  app: UseMobileAppReturn;
  variant?: MobileVariant;
  applications?: { entries: readonly AppRoutingEntry[]; onToggle: (id: string) => void };
}) {
  const [tab, setTab] = useState<(typeof tabs)[number]["value"]>("mode");
  const [showTvRules, setShowTvRules] = useState(false);
  const rulesId = useId();
  const { routing } = app;
  const { draft } = routing;
  const mobile = variant === "mobile";
  const tv = variant === "tv";
  const perApp = featureAvailability(app.effectiveCapabilities, "tun_per_app");
  const hasExceptions = Boolean(draft?.bypass.length);
  const mode = (
    <NeoPanel className="grid gap-3 p-4">
      <h2 className="flex items-center gap-2 font-display text-lg"><Shield aria-hidden className="size-5 text-primary-fixed" /> Режим маршрутизации</h2>
      <div className="grid gap-2">
        <NeoButton
          variant="secondary"
          className={cn("min-h-14 justify-between", hasExceptions && "border-primary-fixed/45 bg-primary-fixed/10")}
          disabled={!draft}
          onClick={() => {
            if (mobile) setTab("rules");
            else if (tv) setShowTvRules(true);
            if (!mobile) document.getElementById(rulesId)?.focus();
          }}
        >
          Весь трафик + исключения {hasExceptions && <NeoBadge variant="connected">Активно</NeoBadge>}
        </NeoButton>
        <NeoButton variant="secondary" className="min-h-14 justify-start" disabled>
          Только белый список
        </NeoButton>
        <NeoButton
          variant="secondary"
          className={cn("min-h-14 justify-between", !hasExceptions && "border-primary-fixed/45 bg-primary-fixed/10")}
          disabled={!draft}
          onClick={() => routing.setBypass([])}
        >
          Весь трафик {!hasExceptions && <NeoBadge variant="connected">Активно</NeoBadge>}
        </NeoButton>
        <div className="flex items-center gap-2 pt-2 text-sm text-on-surface-variant">
          <Network className="size-5 text-tertiary-fixed" aria-hidden /> Локальные сети (LAN) напрямую
        </div>
      </div>
    </NeoPanel>
  );
  const rules = draft && (
    <NeoPanel id={tv ? undefined : rulesId} tabIndex={-1} className="neo-focus-ring grid min-w-0 gap-4 overflow-auto p-4">
      <h2 className="font-display text-lg">Правила доменов и сетей</h2>
      <RulesEditor simple title="Whitelist" description="Адреса, которые всегда идут через VPN." entries={draft.whitelist} onChange={routing.setWhitelist} />
      <RulesEditor simple title="Обход (bypass)" description="Адреса, которые идут напрямую." entries={draft.bypass} onChange={routing.setBypass} />
    </NeoPanel>
  );

  return (
    <div className="grid w-full content-start gap-4">
      <header className="flex flex-wrap items-center justify-between gap-2">
        <h1 data-screen-heading="" tabIndex={-1} className="neo-focus-ring font-display text-headline-lg-mobile md:text-headline-lg">Маршруты</h1>
        {routing.dirty && (
          <div className="flex flex-wrap items-center gap-2">
            <NeoBadge variant="meta" data-testid="routing-dirty">Есть изменения</NeoBadge>
            <NeoButton size="sm" disabled={routing.saving || Boolean(routing.validationError)} onClick={() => void routing.save()}>Сохранить</NeoButton>
            <NeoButton variant="ghost" size="sm" disabled={routing.saving} onClick={routing.discard}>Отменить</NeoButton>
          </div>
        )}
      </header>
      {mobile && <SegmentedTabs aria-label="Разделы маршрутов" options={tabs} value={tab} onValueChange={setTab} />}
      {routing.needsReconnect && (
        <NeoPanel role="status" data-testid="routing-reconnect-banner" className="flex flex-wrap items-center justify-between gap-2 p-3">
          <p>Изменения вступят в силу после переподключения VPN.</p>
          <NeoButton disabled={routing.reconnecting} onClick={() => void routing.applyAndReconnect()}>Применить и переподключить</NeoButton>
        </NeoPanel>
      )}
      {routing.loadError && (
        <NeoPanel className="grid gap-2 p-4">
          <p role="alert" className="text-error">{routing.loadError}</p>
          <NeoButton variant="secondary" className="justify-self-start" onClick={() => void routing.retryLoad()}>
            <RefreshCw aria-hidden className="size-4" /> Повторить
          </NeoButton>
        </NeoPanel>
      )}
      {(routing.validationError || routing.saveError) && <p role="alert" className="text-sm text-error">{routing.validationError ?? routing.saveError}</p>}
      <div className={cn("grid items-start gap-4", !mobile && "grid-cols-[minmax(0,1fr)_minmax(0,1fr)]")}>
        <div className="grid min-w-0 gap-3 empty:hidden">
          {(!mobile || tab === "mode") && mode}
          {tv && rules ? (
            <details className="min-w-0" open={showTvRules} onToggle={(event) => setShowTvRules(event.currentTarget.open)}>
              <summary id={rulesId} className="neo-focus-ring cursor-pointer rounded-lg border border-outline-variant p-4">Правила доменов и сетей</summary>
              {rules}
            </details>
          ) : (!mobile || tab === "rules") && rules}
        </div>
        {(!mobile || tab === "apps") && <AppRoutingTiles apps={applications?.entries ?? []} onToggle={applications?.onToggle} emptyText={perApp?.reason ?? "Исключения для приложений недоступны на этом устройстве."} />}
      </div>
    </div>
  );
}
