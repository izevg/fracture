import { useId, useState } from "react";
import { CircleCheck, Globe2, ListFilter, Shield } from "lucide-react";
import { toast } from "sonner";

import { NeoBadge, NeoButton, NeoInputFrame, NeoPanel, NeoScreenFrame, NeoSwitch } from "@/design-system/neo";
import { FeatureGateRow, featureAvailability } from "@/features/profile";
import { ContextEmptyPanel } from "@/features/settings";
import { DesktopRulesEditor } from "@/platforms/desktop/screens/routing/DesktopRulesEditor";
import type { DesktopAppState } from "@/platforms/desktop/useDesktopApp";
import { Textarea } from "@/shared/ui/form/input";
import { cn } from "@/shared/ui/utils";
import { validatePort } from "@/shared/validation/validation";

type Props = Pick<DesktopAppState,
  | "whitelist" | "setWhitelist" | "bypass" | "setBypass" | "baselineWhitelist" | "baselineBypass"
  | "networkDraft" | "setNetworkDraft" | "portError" | "setPortError" | "busy" | "bypassPreview"
  | "isMac" | "isWin" | "servicesToText" | "parseServicesText" | "handleApplyClick" | "handleSaveNetwork"
  | "capabilities" | "routingRulesAvailable" | "hasInstalledSubscription" | "setActiveScreen"
  | "connectionMode" | "isConnected"
>;

const modes = [
  { id: "all", label: "Все приложения", description: "Весь трафик без пользовательских исключений.", icon: Globe2 },
  { id: "only", label: "Только список", description: "Недоступно в текущей версии службы.", icon: Shield },
  { id: "except", label: "Кроме списка", description: "Весь трафик, кроме включённых правил обхода.", icon: ListFilter },
] as const;

export function DesktopRoutingScreen(app: Props) {
  const modeName = useId();
  const servicesId = useId();
  const [prepareExceptions, setPrepareExceptions] = useState(false);
  const routingGate = featureAvailability(app.capabilities, "routing_rules");
  const mode = app.bypass.some(({ enabled }) => enabled) || prepareExceptions ? "except" : "all";
  const dirty = JSON.stringify(app.whitelist) !== JSON.stringify(app.baselineWhitelist)
    || JSON.stringify(app.bypass) !== JSON.stringify(app.baselineBypass);

  return (
    <NeoScreenFrame data-screen="desktop-routing" title="Маршрутизация" actions={
      app.hasInstalledSubscription && app.routingRulesAvailable ? (
        <NeoButton disabled={app.busy || !dirty} onClick={() => void app.handleApplyClick()}>Применить правила</NeoButton>
      ) : null
    }>
      {!app.hasInstalledSubscription ? (
        <ContextEmptyPanel title="Подписка не установлена" description="Правила маршрутизации доступны после импорта подписки."
          primaryAction={{ label: "Открыть серверы", onClick: () => app.setActiveScreen("subscriptions") }} />
      ) : !app.routingRulesAvailable ? (
        routingGate && <FeatureGateRow availability={routingGate} className="max-w-xl" />
      ) : (
        <section className="grid gap-3">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <h2 className="font-display text-lg">Режим маршрутизации</h2>
            {dirty && <NeoBadge>Есть несохранённые изменения</NeoBadge>}
          </div>
          <div role="radiogroup" aria-label="Режим маршрутизации" className="grid grid-cols-3 gap-2 @container">
            {modes.map(({ id, label, description, icon: Icon }) => (
              <label key={id} className={cn("neo-focus-ring-track flex min-h-11 flex-col gap-2 rounded-lg border bg-surface-container p-3 has-focus-visible:ring-2 has-focus-visible:ring-primary-fixed",
                id === mode ? "border-primary-fixed/60" : "border-outline-variant/35",
                id === "only" ? "opacity-55" : "cursor-pointer")}>
                <input type="radio" className="sr-only" name={modeName} checked={id === mode} disabled={id === "only" || app.busy}
                  onChange={() => {
                    setPrepareExceptions(id === "except");
                    app.setBypass(app.bypass.map((entry) => ({ ...entry, enabled: id === "except" })));
                  }} />
                <Icon aria-hidden className={cn("size-5", id === mode ? "text-primary-fixed" : "text-tertiary-fixed")} />
                <span className={cn("font-display font-semibold", id === mode && "text-primary-fixed")}>{label}</span>
                <span className="text-xs text-on-surface-variant">{description}</span>
              </label>
            ))}
          </div>
        </section>
      )}

      <div className="@container">
        <div className="grid items-start gap-4 @min-[760px]:grid-cols-[minmax(0,1.6fr)_minmax(0,1fr)]">
          {app.hasInstalledSubscription && app.routingRulesAvailable && <DesktopRulesEditor
            bypass={app.bypass} whitelist={app.whitelist} setWhitelist={app.setWhitelist} disabled={app.busy}
            setBypass={(entries) => { setPrepareExceptions(false); app.setBypass(entries); }}
          />}

          <NeoPanel className="grid gap-4 p-4">
            <header className="flex flex-wrap items-center justify-between gap-2">
              <h2 className="font-display text-lg">Сеть ОС</h2>
              <NeoBadge variant={app.isConnected ? "connected" : "default"}>
                {app.isConnected && <CircleCheck aria-hidden className="mr-1 size-3" />}
                {app.connectionMode === "tunnel" ? "TUN" : "Прокси"} · {app.isConnected ? "Активен" : "Отключён"}
              </NeoBadge>
            </header>
            <NeoInputFrame className="[&_input]:min-h-11" label="Локальный порт" type="number" min={1} max={65535}
              value={Number.isFinite(app.networkDraft.local_port) ? app.networkDraft.local_port : ""}
              aria-invalid={Boolean(app.portError)}
              onChange={(event) => {
                const port = event.target.valueAsNumber;
                app.setNetworkDraft((draft) => ({ ...draft, local_port: port }));
                app.setPortError(validatePort(port));
              }} />
            {app.portError && <p role="alert" className="text-sm text-error">{app.portError}</p>}
            {app.isMac && (
              <div className="grid gap-1.5">
                <label htmlFor={servicesId} className="font-label-caps text-label-caps uppercase text-on-surface-variant">Сетевые службы macOS</label>
                <Textarea id={servicesId} rows={2} placeholder="Wi-Fi" className="neo-focus-ring min-h-11 font-mono"
                  value={app.servicesToText(app.networkDraft.managed_network_services)}
                  onChange={(event) => app.setNetworkDraft((draft) => ({
                    ...draft, managed_network_services: app.parseServicesText(event.target.value),
                  }))} />
              </div>
            )}
            {app.isWin && (
              <div className="flex min-h-11 items-center justify-between gap-3 text-sm">
                Управлять прокси WinHTTP
                <NeoSwitch aria-label="Управлять прокси WinHTTP" className="min-h-11" checked={app.networkDraft.manage_winhttp}
                  onCheckedChange={(manage_winhttp) => app.setNetworkDraft((draft) => ({ ...draft, manage_winhttp }))} />
              </div>
            )}
            <NeoButton variant="secondary" className="justify-self-start" disabled={app.busy || Boolean(app.portError)}
              onClick={() => void app.handleSaveNetwork()}>Сохранить сеть</NeoButton>
            <details className="border-t border-outline-variant/30">
              <summary className="neo-focus-ring min-h-11 cursor-pointer content-center">Итоговый список обхода ОС</summary>
              <pre className="whitespace-pre-wrap break-all rounded-lg bg-surface-container-low p-3 font-mono text-xs">{app.bypassPreview}</pre>
              <NeoButton variant="ghost" disabled={app.bypassPreview === "—"} onClick={async () => {
                try { await navigator.clipboard.writeText(app.bypassPreview); }
                catch (error) {
                  console.warn("[fracture] cannot copy bypass preview", error);
                  toast.error("Не удалось скопировать список");
                }
              }}>Копировать</NeoButton>
            </details>
          </NeoPanel>
        </div>
      </div>
    </NeoScreenFrame>
  );
}
