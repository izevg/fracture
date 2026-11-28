import { RefreshCw, Shield } from "lucide-react";

import { RulesEditor } from "@/features/routing";
import { TransportTuningPanel } from "@/features/settings";
import { NeoBadge, NeoButton, NeoPanel } from "@/design-system/neo";
import { NeoTopology } from "@/features/telemetry";
import type { UseMobileAppReturn } from "@/platforms/mobile/useMobileApp";
import type { MobileSetupStepStatus } from "@/types";
import { cn } from "@/shared/ui/utils";

interface MobileRoutingScreenProps {
  app: UseMobileAppReturn;
}

function setupStatusVariant(
  status: MobileSetupStepStatus,
): "success" | "default" | "meta" {
  switch (status) {
    case "complete":
      return "success";
    case "incomplete":
      return "default";
    default:
      return "meta";
  }
}

function setupStatusLabel(status: MobileSetupStepStatus): string {
  switch (status) {
    case "complete":
      return "Готово";
    case "incomplete":
      return "Не готово";
    case "planned":
      return "Недоступно";
    case "manual":
      return "Вручную";
    case "unknown":
      return "Неизвестно";
  }
}

export function MobileRoutingScreen({ app }: MobileRoutingScreenProps) {
  const {
    runtime,
    setupSteps,
    vpnConnected,
    refreshingSetup,
    openingSettings,
    handleRefreshSetup,
    handleOpenAndroidSettings,
    navigateTo,
    routing,
    hasStoredSubscription,
    effectiveCapabilities,
  } = app;

  const permissionSteps = setupSteps;
  const permissionsComplete =
    permissionSteps.length > 0 &&
    permissionSteps.every((step) => step.status !== "incomplete");
  const { draft } = routing;

  return (
    <div className="flex w-full flex-col gap-6">
      <header>
        <h1
          tabIndex={-1}
          data-screen-heading=""
          className="neo-focus-ring font-display text-headline-lg-mobile text-tertiary md:text-headline-lg"
        >
          Маршруты
        </h1>
        <p className="mt-1 font-body-md text-body-md text-on-surface-variant">
          Списки whitelist и обхода, тонкая настройка транспорта и разрешения
          Android.
        </p>
      </header>

      <NeoPanel className="relative overflow-hidden p-6">
        <div className="pointer-events-none absolute inset-0 bg-linear-to-br from-primary-fixed/5 to-transparent opacity-50" />
        <h2 className="relative z-10 mb-4 flex items-center gap-2 font-label-caps text-label-caps uppercase tracking-widest text-on-surface-variant">
          Текущая топология
        </h2>
        <NeoTopology className="relative z-10 py-4" flowActive={vpnConnected} />
      </NeoPanel>

      {routing.needsReconnect && (
        <div
          role="status"
          data-testid="routing-reconnect-banner"
          className="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-primary-fixed/40 bg-primary-fixed/10 p-4"
        >
          <p className="text-sm">
            Изменения сохранены. Чтобы они вступили в силу, VPN нужно
            переподключить.
          </p>
          <NeoButton
            size="sm"
            disabled={routing.reconnecting}
            onClick={() => void routing.applyAndReconnect()}
          >
            Применить и переподключить
          </NeoButton>
        </div>
      )}

      {routing.loadError && (
        <NeoPanel className="flex flex-col gap-2 p-5">
          <p className="text-sm text-destructive">{routing.loadError}</p>
          <NeoButton
            variant="secondary"
            size="sm"
            className="self-start"
            onClick={() => void routing.retryLoad()}
          >
            Повторить
          </NeoButton>
        </NeoPanel>
      )}

      {draft && (
        <NeoPanel className="flex min-w-0 flex-col gap-6 p-5">
          <RulesEditor
            simple
            title="Whitelist"
            description="Адреса, которые всегда идут через прокси."
            entries={draft.whitelist}
            onChange={routing.setWhitelist}
          />
          <RulesEditor
            simple
            title="Обход (bypass)"
            description="Адреса, которые идут напрямую, минуя прокси."
            entries={draft.bypass}
            onChange={routing.setBypass}
          />
          <TransportTuningPanel
            tuning={draft.tuning}
            onChange={routing.setTuning}
            busy={routing.saving}
            hasSubscription={hasStoredSubscription}
            capabilities={effectiveCapabilities}
          />

          {routing.validationError && (
            <p role="alert" className="text-sm text-destructive">
              {routing.validationError}
            </p>
          )}
          {routing.saveError && (
            <p role="alert" className="text-sm text-destructive">
              {routing.saveError}
            </p>
          )}

          <div className="flex flex-wrap items-center gap-3">
            {routing.dirty && (
              <NeoBadge variant="default" data-testid="routing-dirty">
                Есть несохранённые изменения
              </NeoBadge>
            )}
            <NeoButton
              size="sm"
              disabled={
                !routing.dirty ||
                routing.saving ||
                routing.validationError !== null
              }
              onClick={() => void routing.save()}
            >
              Сохранить
            </NeoButton>
            <NeoButton
              variant="ghost"
              size="sm"
              disabled={!routing.dirty || routing.saving}
              onClick={routing.discard}
            >
              Отменить
            </NeoButton>
          </div>
        </NeoPanel>
      )}

      <NeoPanel className="p-0">
        <details open={!permissionsComplete} className="group p-5">
          <summary className="neo-focus-ring flex cursor-pointer list-none flex-wrap items-center justify-between gap-2">
            <span className="flex items-center gap-2 font-label-caps text-label-caps uppercase tracking-widest text-on-surface-variant">
              <Shield className="size-4" />
              Разрешения
            </span>
            <NeoBadge variant={permissionsComplete ? "success" : "default"}>
              {permissionsComplete ? "Всё готово" : "Требуется внимание"}
            </NeoBadge>
          </summary>
          <div className="mt-4 flex flex-col gap-4">
        <div className="flex flex-wrap items-start justify-between gap-3">
          <p className="text-sm text-on-surface-variant">
            Разрешения и системные настройки перед запуском VPN
          </p>
          <NeoButton
            variant="ghost"
            size="sm"
            disabled={refreshingSetup}
            onClick={() => void handleRefreshSetup()}
          >
            <RefreshCw
              className={cn("mr-2 size-4", refreshingSetup && "animate-spin")}
            />
            Обновить
          </NeoButton>
        </div>

        {permissionSteps.length > 0 ? (
          <ul className="space-y-3">
            {permissionSteps.map((step) => (
              <li
                key={step.id}
                className="rounded-lg border border-outline-variant/30 p-4"
              >
                <div className="flex flex-wrap items-start justify-between gap-2">
                  <div className="min-w-0 flex-1 space-y-1">
                    <div className="flex flex-wrap items-center gap-2">
                      <h4 className="text-sm font-medium">{step.title}</h4>
                      {step.recommended && (
                        <NeoBadge variant="meta">Рекомендуется</NeoBadge>
                      )}
                    </div>
                    <p className="text-sm text-on-surface-variant">
                      {step.description}
                    </p>
                  </div>
                  <NeoBadge variant={setupStatusVariant(step.status)}>
                    {setupStatusLabel(step.status)}
                  </NeoBadge>
                </div>

                {step.action &&
                  step.action !== "manual" &&
                  step.status !== "planned" && (
                    <NeoButton
                      variant="secondary"
                      size="sm"
                      className="mt-3"
                      disabled={openingSettings === step.action}
                      onClick={() => void handleOpenAndroidSettings(step.action!)}
                    >
                      Открыть настройки
                    </NeoButton>
                  )}
              </li>
            ))}
          </ul>
        ) : (
          <p className="text-sm text-on-surface-variant">
            Шаги настройки не загружены. Нажмите «Обновить» или откройте{" "}
            <button
              type="button"
              className="neo-focus-ring text-primary-fixed underline"
              onClick={() => navigateTo("setup-wizard")}
            >
              мастер настройки
            </button>
            .
          </p>
        )}

        {runtime?.message && (
          <p className="rounded-lg border border-outline-variant/20 bg-surface-container/40 p-3 text-xs text-on-surface-variant">
            {runtime.message}
          </p>
        )}
          </div>
        </details>
      </NeoPanel>
    </div>
  );
}
