import { useEffect, useLayoutEffect, useReducer, useRef } from "react";
import { ArrowLeft, ArrowRight, ShieldCheck } from "lucide-react";

import { NeoButton, NeoPanel, NeoWizardProgress } from "@/design-system/neo";
import { HeroConnectionCard } from "@/features/connection";
import { registerWizardBackHandler } from "@/features/navigation";
import { PermissionsView } from "@/features/permissions";
import { ProfileSelector } from "@/features/profile";
import { TvQrPairingPanel } from "@/platforms/mobile/screens/tv/TvQrPairingPanel";
import type { MobileVariant } from "@/platforms/mobile/state/navigation";
import type { UseMobileAppReturn } from "@/platforms/mobile/useMobileApp";
import { getTabbable } from "@/shared/ui/focus/rovingFocus";
import { cn } from "@/shared/ui/utils";
import type { WizardStepId } from "@/types";
import { SubscriptionImportForm } from "./SubscriptionImportForm";

const stages = ["subscription", "permissions", "connect"] as const;
type Stage = (typeof stages)[number];
type WizardEvent = { type: "next" } | { type: "back" };

function reduceStage(stage: Stage, event: WizardEvent): Stage {
  const direction = event.type === "next" ? 1 : -1;
  return stages[Math.max(0, Math.min(stages.length - 1, stages.indexOf(stage) + direction))];
}

function resumeStage(step: WizardStepId): Stage {
  if (step === "permissions") return "permissions";
  if (step === "connect" || step === "profile") return "connect";
  return "subscription";
}

export function MobileSetupWizardScreen({ app, variant = "mobile" }: { app: UseMobileAppReturn; variant?: MobileVariant }) {
  if (app.onboardingBootstrap !== "ready") {
    return (
      <NeoPanel className="mx-auto grid w-full min-w-0 max-w-lg grid-cols-1 gap-3 p-5">
        <h1 data-screen-heading="" tabIndex={-1} className="font-display text-xl">Мастер настройки</h1>
        {app.onboardingBootstrap === "failed" ? (
          <>
            <p role="alert">{app.bootstrapError ?? "Не удалось загрузить параметры настройки."}</p>
            <NeoButton onClick={app.retryOnboardingBootstrap}>Повторить</NeoButton>
          </>
        ) : <p role="status">Загружаем параметры…</p>}
        <NeoButton variant="ghost" onClick={() => app.navigateTo("connection")}>К подключению</NeoButton>
      </NeoPanel>
    );
  }
  return <SetupSteps app={app} variant={variant} />;
}

function SetupSteps({ app, variant }: { app: UseMobileAppReturn; variant: MobileVariant }) {
  const [stage, send] = useReducer(reduceStage, app.onboardingViewStep, resumeStage);
  const { persistOnboardingDraft } = app;
  const currentIndex = stages.indexOf(stage);
  const tvQr = variant === "tv" && stage === "subscription";
  const stageContent = useRef<HTMLDivElement>(null);

  useLayoutEffect(() => {
    if (variant === "tv" && stageContent.current) {
      getTabbable(stageContent.current)[0]?.focus();
    }
  }, [stage, variant]);

  useEffect(() => registerWizardBackHandler(() => {
    if (stage === "subscription") return "unhandled";
    persistOnboardingDraft({ wizard_step: reduceStage(stage, { type: "back" }) });
    send({ type: "back" });
    return "handled";
  }), [persistOnboardingDraft, stage]);

  function move(type: WizardEvent["type"]) {
    const next = reduceStage(stage, { type });
    persistOnboardingDraft({ wizard_step: next });
    send({ type });
  }

  function skip() {
    app.dismissOnboarding();
    app.navigateTo("connection");
  }

  const steps = [tvQr ? "Подписка по QR" : "Подписка", "Разрешения", "Подключение"].map((label, index) => ({
    label,
    state: index < currentIndex ? "complete" as const : index === currentIndex ? "active" as const : "pending" as const,
    stepNumber: index + 1,
  }));

  return (
    <section className={cn("mx-auto grid w-full min-w-0 max-w-xl grid-cols-1 content-start gap-4", variant === "tablet" && "max-w-2xl", variant === "tv" && "max-w-5xl")}>
      <header className="flex flex-wrap items-center justify-between gap-2">
        <h1 data-screen-heading="" tabIndex={-1} className="neo-focus-ring font-display text-headline-lg-mobile md:text-headline-lg">Мастер настройки</h1>
        <NeoButton variant="ghost" onClick={skip} disabled={app.busy}>Пропустить</NeoButton>
      </header>
      {!tvQr && <NeoWizardProgress steps={steps} className="rounded-lg" aria-label={`Шаг ${currentIndex + 1} из ${steps.length}`} />}

      <div ref={stageContent} className="grid min-w-0 grid-cols-1 gap-4">
        {stage === "subscription" && (
          tvQr ? (
            <div className="grid min-w-0 grid-cols-[minmax(0,2fr)_minmax(0,3fr)] items-start gap-4">
              <NeoPanel className="grid min-w-0 gap-4 p-5">
                <ol aria-label="Шаги настройки ТВ" className="grid gap-2 font-display text-base">
                  {steps.map(({ label, state, stepNumber }) => (
                    <li key={label} aria-current={state === "active" ? "step" : undefined} className={state === "active" ? "text-primary-fixed" : "text-on-surface-variant"}>
                      {stepNumber}. {label}
                    </li>
                  ))}
                </ol>
                <h2 className="border-t border-outline-variant/40 pt-4 font-display text-lg">Передайте подписку с телефона</h2>
                <ol className="list-decimal space-y-2 pl-5 text-sm text-on-surface-variant">
                  <li>Откройте камеру на телефоне.</li>
                  <li>Отсканируйте QR-код.</li>
                  <li>Отправьте ссылку или текст подписки. Телевизор сохранит её автоматически.</li>
                </ol>
                {app.hasStoredSubscription && <NeoButton variant="secondary" onClick={() => move("next")}>Использовать сохранённую подписку</NeoButton>}
              </NeoPanel>
              <TvQrPairingPanel mode="subscription" onReceive={app.receiveTvPairing} onComplete={() => move("next")} />
            </div>
          ) : (
            <>
              <SubscriptionImportForm app={app} wizard onInstalled={() => move("next")} />
              {app.hasStoredSubscription && <NeoButton variant="secondary" onClick={() => move("next")}>Использовать сохранённую подписку</NeoButton>}
            </>
          )
        )}

        {stage === "permissions" && (
          app.onboardingPersistence.vpn_disclosure_accepted_at || app.onboardingReadiness.permissions_ready ? (
            <PermissionsView variant={variant} onContinue={() => move("next")} onSkip={() => move("next")} />
          ) : (
            <NeoPanel className="grid min-w-0 gap-3 p-5">
              <ShieldCheck className="size-6 text-primary-fixed" aria-hidden />
              <h2 className="font-display text-lg">Разрешения Android VPN</h2>
              <p className="text-sm text-on-surface-variant">
                Fracture использует системный VpnService для маршрутизации трафика устройства через выбранный сервер и применения правил обхода.
              </p>
              <NeoButton onClick={() => void app.acceptVpnDisclosure()}>Подтвердить и настроить разрешения</NeoButton>
            </NeoPanel>
          )
        )}

        {stage === "connect" && (
          <>
            <ProfileSelector
              capabilities={app.capabilities}
              notice={app.profileSelectionNotice}
              selectedTag={app.selectedProfileTag}
              busy={app.busy}
              onSelect={(tag) => void app.selectProfile(tag)}
              compact
            />
            <HeroConnectionCard
              variant={variant}
              phase={app.connectionPhase}
              serverTitle={app.selectedProfile?.display_name || "Сервер не выбран"}
              busy={app.connectionBusy || app.connectionPolicy.disabled}
              onConnect={() => {
                app.onboardingGoto("connect");
                void app.handleConnectionToggle();
              }}
              onDisconnect={() => void app.handleConnectionToggle()}
              onChangeServer={() => app.navigateTo("subscriptions")}
            />
            {app.vpnConnected && (
              <NeoButton onClick={() => {
                app.completeOnboarding();
                app.navigateTo("connection");
              }}>Завершить настройку <ArrowRight className="size-4" aria-hidden /></NeoButton>
            )}
          </>
        )}

      </div>
      {stage !== "subscription" && (
        <NeoButton variant="ghost" className="justify-self-start" onClick={() => move("back")} disabled={app.busy}>
          <ArrowLeft className="size-4" aria-hidden /> Назад
        </NeoButton>
      )}
    </section>
  );
}
