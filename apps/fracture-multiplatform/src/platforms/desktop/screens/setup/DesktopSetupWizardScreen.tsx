import { useCallback, useEffect } from "react";
import { ArrowLeft, ArrowRight, CircleCheck, ShieldAlert, Wifi } from "lucide-react";

import { NeoBadge, NeoButton, NeoPanel, NeoProgressBar, NeoScreenFrame, NeoWizardProgress } from "@/design-system/neo";
import { registerWizardBackHandler } from "@/features/navigation";
import { supportedProfiles } from "@/features/profile";
import { useTransportPaths } from "@/features/telemetry";
import { ServerCards } from "@/platforms/desktop/screens/servers/ServerCards";
import { SubscriptionSourceFields } from "@/platforms/desktop/screens/servers/SubscriptionSourceFields";
import type { DesktopAppState } from "@/platforms/desktop/useDesktopApp";
import { connectionPhaseLabel } from "@/shared/connection/phase";
import { formatPingWithUnit } from "@/shared/format/metric";
import type { WizardStepId } from "@/types";

import { DesktopServiceSetup, type DesktopServiceSetupProps } from "./DesktopServiceSetup";

type Props = Pick<DesktopAppState,
  | "bootstrapError" | "displayError" | "serviceError" | "onboardingReadiness"
  | "dismissOnboarding" | "completeOnboarding" | "setActiveScreen" | "onboardingViewStep"
  | "onboardingBootstrap" | "onboardingGoto" | "subscriptionDraft" | "setSubscriptionDraft"
  | "handleInstallSubscription" | "hasInstalledSubscription" | "subscriptionProgress"
  | "progressPhase" | "progressPct" | "PHASE_LABELS" | "capabilities" | "selectedProfileTag"
  | "profileSelectionNotice" | "selectProfile" | "isConnected" | "connectionPhase" | "connectionMode"
  | "connectionPolicy" | "connectionBusy" | "handleConnectionToggle" | "snapshot"
> & Omit<DesktopServiceSetupProps, "ready" | "error" | "embedded">;

const steps = ["Подписка", "Сервер", "Проверка"];
const viewIndex: Record<WizardStepId, number> = { welcome: 0, subscription: 0, permissions: 1, profile: 1, connect: 2 };

export function DesktopSetupWizardScreen(app: Props) {
  const step = viewIndex[app.onboardingViewStep] ?? 0;
  const { permissions_ready: serviceReady, has_supported_profile: profileReady } = app.onboardingReadiness;
  const booting = app.onboardingBootstrap === "loading";
  const blocked = app.busy || app.connectionBusy || booting;
  const profiles = supportedProfiles(app.capabilities);
  const paths = useTransportPaths({
    platform: "desktop", enabled: Boolean(app.selectedProfileTag) && serviceReady && step > 0,
    allowRelayFallback: false,
    refreshKey: `${app.selectedProfileTag}|${app.connectionPhase}|${app.connectionMode}`,
  });
  const direct = paths.snapshot?.paths.find((path) => path.kind === "direct");
  const finish = () => { app.completeOnboarding(); app.setActiveScreen("connection"); };
  const { dismissOnboarding, setActiveScreen, onboardingGoto } = app;
  const skip = useCallback(() => { dismissOnboarding(); setActiveScreen("connection"); }, [dismissOnboarding, setActiveScreen]);
  const previous = useCallback(() => {
    if (step === 0) skip();
    else onboardingGoto(step === 1 ? "welcome" : "profile");
  }, [onboardingGoto, skip, step]);
  useEffect(() => registerWizardBackHandler(() => {
    previous();
    return "handled";
  }), [previous]);
  const goToServer = () => app.onboardingGoto(serviceReady && app.hasInstalledSubscription ? "profile" : "permissions");
  const error = app.serviceError ?? app.bootstrapError ?? app.displayError ?? null;

  return (
    <NeoScreenFrame data-screen="desktop-setup" title="Мастер настройки" mainClassName="justify-center">
      <NeoPanel elevated className="mx-auto w-full max-w-[660px] overflow-hidden">
        <NeoWizardProgress progress={step > 0 ? 100 : 0} steps={steps.map((label, index) => ({
          label, stepNumber: index + 1, state: index < step ? "complete" : index === step ? "active" : "pending",
        }))} />
        <div className="grid gap-5 p-5 md:p-7">
          {booting && <p role="status" className="text-sm text-on-surface-variant">Загружаем состояние приложения…</p>}
          {(app.onboardingBootstrap === "failed" || app.bootstrapError) && (
            <div className="grid justify-items-start gap-2">
              <p role="alert" className="text-sm text-error">{error ?? "Не удалось загрузить состояние приложения."}</p>
              {step !== 1 && <NeoButton variant="secondary" disabled={app.busy} onClick={() => void app.retryBootstrap()}>Повторить</NeoButton>}
            </div>
          )}

          {step === 0 && (
            <>
              <header>
                <h2 className="font-display text-headline-lg-mobile">Подключите подписку</h2>
                <p className="mt-1 text-sm text-on-surface-variant">Вставьте ссылку от провайдера или импортируйте локальный файл.</p>
              </header>
              {app.hasInstalledSubscription ? (
                <p className="text-sm text-primary-fixed">Подписка загружена · серверов: {profiles.length}</p>
              ) : (
                <form id="desktop-wizard-source" className="grid gap-3" onSubmit={(event) => {
                  event.preventDefault();
                  if (!blocked && serviceReady) void app.handleInstallSubscription();
                }}>
                  <SubscriptionSourceFields draft={app.subscriptionDraft} disabled={blocked} onChange={app.setSubscriptionDraft} />
                  {app.subscriptionProgress && (
                    <div role="status" className="grid gap-2 text-sm text-on-surface-variant">
                      {app.PHASE_LABELS[app.progressPhase]} {app.subscriptionProgress.message}
                      <NeoProgressBar value={app.progressPct} />
                    </div>
                  )}
                </form>
              )}
            </>
          )}

          {step === 1 && (
            <>
              <header>
                <h2 className="font-display text-headline-lg-mobile">{serviceReady ? "Выберите сервер" : "Подготовка среды"}</h2>
                {app.hasInstalledSubscription && <p className="mt-1 text-sm text-on-surface-variant">Подписка загружена · серверов: {profiles.length}</p>}
              </header>
              {profiles.length > 0 && (
                <ServerCards profiles={profiles} selectedTag={app.selectedProfileTag} paths={paths.snapshot?.paths}
                  disabled={blocked || !serviceReady} onSelect={(tag) => void app.selectProfile(tag)} />
              )}
              {app.profileSelectionNotice && <p role="status" className="text-sm text-tertiary-fixed">{app.profileSelectionNotice}</p>}
              {serviceReady ? (
                <p role="status" className="flex items-center gap-2 rounded-lg border border-primary-fixed/35 bg-primary-fixed/10 p-3 text-sm text-primary-fixed">
                  <CircleCheck aria-hidden className="size-4" /> Системный сервис запущен
                </p>
              ) : (
                <DesktopServiceSetup {...app} embedded ready={serviceReady} error={error}
                  serviceBuild={app.snapshot?.service.build} />
              )}
              {serviceReady && app.hasInstalledSubscription && !profiles.length && (
                <NeoButton variant="secondary" className="justify-self-start" onClick={() => app.setActiveScreen("subscriptions")}>Заменить подписку</NeoButton>
              )}
            </>
          )}

          {step === 2 && (
            <>
              <header>
                <h2 className="font-display text-headline-lg-mobile">Проверьте подключение</h2>
                <p className="mt-1 text-sm text-on-surface-variant">Измерьте задержку прямого пути и подключитесь к выбранному серверу.</p>
              </header>
              <NeoPanel className="flex flex-wrap items-center justify-between gap-2 p-3">
                <div className="grid gap-1">
                  <p className="flex items-center gap-2 font-display"><Wifi aria-hidden className="size-4 text-tertiary-fixed" /> Direct</p>
                  <p className="font-mono text-sm text-on-surface-variant">{formatPingWithUnit(direct?.ping_ms)}</p>
                </div>
                <NeoButton variant="secondary" disabled={blocked || paths.comparing} onClick={() => void paths.compare()}>
                  {paths.comparing ? "Проверяем…" : direct?.measured_at ? "Повторить проверку" : "Быстрая проверка"}
                </NeoButton>
              </NeoPanel>
              <NeoBadge variant={app.isConnected ? "connected" : "default"} className="justify-self-start">{connectionPhaseLabel(app.connectionPhase)}</NeoBadge>
              {(paths.error || app.displayError) && (
                <p role="alert" className="flex gap-2 text-sm text-error"><ShieldAlert aria-hidden className="size-4 shrink-0" />{app.displayError ?? "Не удалось проверить соединение."}</p>
              )}
            </>
          )}

          <footer className="flex flex-wrap items-center justify-between gap-2 border-t border-outline-variant/35 pt-3">
            <div className="flex flex-wrap gap-2">
              <NeoButton variant="ghost" disabled={app.busy} onClick={skip}>Пропустить</NeoButton>
              <NeoButton variant="ghost" disabled={app.busy} onClick={skip}>Закрыть мастер</NeoButton>
            </div>
            <div className="flex flex-wrap gap-2">
              {step > 0 && <NeoButton variant="ghost" disabled={blocked} onClick={previous}>
                <ArrowLeft aria-hidden className="size-4" /> Назад
              </NeoButton>}
              {step === 0 && (app.hasInstalledSubscription || !serviceReady ? (
                <NeoButton disabled={blocked} onClick={goToServer}>{serviceReady ? "Далее" : "Далее · Подготовка среды"} <ArrowRight aria-hidden className="size-4" /></NeoButton>
              ) : (
                <NeoButton type="submit" form="desktop-wizard-source" disabled={blocked}>Загрузить подписку</NeoButton>
              ))}
              {step === 1 && serviceReady && (
                <NeoButton disabled={blocked || (app.hasInstalledSubscription && !profileReady)} onClick={() => app.onboardingGoto(app.hasInstalledSubscription ? "connect" : "subscription")}>
                  {app.hasInstalledSubscription ? "Проверить связь" : "Импорт подписки"} <ArrowRight aria-hidden className="size-4" />
                </NeoButton>
              )}
              {step === 2 && (
                <NeoButton disabled={blocked || (!app.isConnected && app.connectionPolicy.disabled)}
                  onClick={app.isConnected ? finish : app.handleConnectionToggle}>
                  {app.isConnected ? "Завершить" : "Подключиться"}
                </NeoButton>
              )}
            </div>
          </footer>
        </div>
      </NeoPanel>
    </NeoScreenFrame>
  );
}
