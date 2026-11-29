import { ArrowLeft, ArrowRight, Check, RefreshCw, Shield } from "lucide-react";
import { useCallback, useEffect, useMemo, useState } from "react";
import { toast } from "sonner";

import { RelayFallbackControls } from "@/features/connection";
import { registerWizardBackHandler } from "@/features/navigation";
import { wizardStepIndex } from "@/features/onboarding";

import {
  NeoBadge,
  NeoBrandMark,
  NeoButton,
  NeoConnectionToggle,
  NeoInputFrame,
  NeoPanel,
  NeoWizardProgress,
} from "@/design-system/neo";
import { ProfileSelector } from "@/features/profile";
import { Textarea } from "@/shared/ui/form/input";
import { Label } from "@/shared/ui/form/label";
import { type UseMobileAppReturn } from "@/platforms/mobile/useMobileApp";
import {
  connectionPhaseLabel,
  isConnectingVisual,
} from "@/shared/connection/phase";
import {
  ONBOARDING_WIZARD_STEPS,
  resolveWizardReadinessIndex,
  wizardStepState,
} from "@/features/onboarding";
import { cn } from "@/shared/ui/utils";

interface MobileSetupWizardScreenProps {
  app: UseMobileAppReturn;
}

function ReadinessStatusPanel({
  blockers,
  recommended,
}: {
  blockers: string[];
  recommended: string | null;
}) {
  if (blockers.length === 0 && !recommended) {
    return null;
  }

  return (
    <NeoPanel className="space-y-2 border-outline-variant/30 bg-surface-container-low p-4">
      {blockers.length > 0 ? (
        <ul className="space-y-1 font-code-sm text-code-sm text-on-surface-variant">
          {blockers.map((blocker) => (
            <li key={blocker} className="flex gap-2">
              <span className="text-primary-fixed-dim">&gt;</span>
              <span>{blocker}</span>
            </li>
          ))}
        </ul>
      ) : null}
      {recommended ? (
        <p className="text-sm text-primary-fixed">{recommended}</p>
      ) : null}
    </NeoPanel>
  );
}

export function MobileSetupWizardScreen({ app }: MobileSetupWizardScreenProps) {
  const {
    runtime,
    subscriptionSource,
    subscriptionBody,
    subscriptionUrl,
    busy,
    preview,
    hasStoredSubscription,
    effectiveCapabilities,
    selectedProfileTag,
    profileSelectionNotice,
    selectProfile,
    handleSubscriptionSourceChange,
    handleSubscriptionBodyChange,
    handleSubscriptionUrlChange,
    handlePreview,
    handleInstall,
    handleRefreshSetup,
    handleOpenAndroidSettings,
    handleConnectionToggle,
    relayFallback,
    vpnStatus,
    vpnConnected,
    connectionPhase,
    connectionPolicy,
    onboardingReadiness,
    onboardingPersistence,
    dismissOnboarding,
    completeOnboarding,
    acceptVpnDisclosure,
    persistOnboardingDraft,
    navigateTo,
    refreshingSetup,
    onboardingViewStep,
    onboardingBootstrap,
    onboardingCanAdvance,
    onboardingNext,
    onboardingBack,
    onboardingClose,
    requestVpnPermission,
    retryOnboardingBootstrap,
  } = app;

  const readinessIndex = resolveWizardReadinessIndex(onboardingReadiness.phase);
  const viewStepIndex = wizardStepIndex(onboardingViewStep);
  const [altSubscriptionSource, setAltSubscriptionSource] = useState(false);
  const [preparingVpn, setPreparingVpn] = useState(false);
  const [pendingProfileTag, setPendingProfileTag] = useState<string | null>(
    () => onboardingPersistence.draft_pending_profile_tag ?? null,
  );

  useEffect(() => {
    const handler = () => {
      if (onboardingViewStep === "welcome") {
        onboardingClose();
        return "unhandled" as const;
      }
      onboardingBack();
      return "handled" as const;
    };
    return registerWizardBackHandler(handler);
  }, [onboardingBack, onboardingClose, onboardingViewStep]);

  const canAdvance = onboardingCanAdvance;

  const handleSkip = useCallback(() => {
    dismissOnboarding();
    navigateTo("connection");
  }, [dismissOnboarding, navigateTo]);

  const handleRequestVpnPermission = useCallback(async () => {
    setPreparingVpn(true);
    try {
      await acceptVpnDisclosure();
      const result = await requestVpnPermission();
      if (result.granted) {
        toast.success("Разрешение VPN предоставлено");
      } else {
        toast.error("Разрешение VPN не предоставлено");
      }
      await handleRefreshSetup();
    } catch (err) {
      toast.error(String(err));
    } finally {
      setPreparingVpn(false);
    }
  }, [acceptVpnDisclosure, handleRefreshSetup, requestVpnPermission]);

  const progressSteps = useMemo(
    () =>
      ONBOARDING_WIZARD_STEPS.map((step, index) => ({
        label: step.title.split(" ").slice(0, 1).join(" "),
        state: wizardStepState(index, readinessIndex, viewStepIndex),
        stepNumber: index + 1,
        icon:
          wizardStepState(index, readinessIndex, viewStepIndex) === "complete" ? (
            <Check className="size-4" />
          ) : undefined,
      })),
    [readinessIndex, viewStepIndex],
  );

  const progressPercent =
    readinessIndex <= 0
      ? 0
      : Math.round((readinessIndex / (ONBOARDING_WIZARD_STEPS.length - 1)) * 100);

  const currentStep =
    ONBOARDING_WIZARD_STEPS[viewStepIndex] ??
    ONBOARDING_WIZARD_STEPS[ONBOARDING_WIZARD_STEPS.length - 1];
  const toggleLabel = connectionPhaseLabel(connectionPhase);
  const vpnPhase = runtime?.vpn_phase;
  const profileCapabilities = preview?.capabilities ?? effectiveCapabilities;

  useEffect(() => {
    if (preview) {
      const tag = preview.selected_profile_tag ?? null;
      setPendingProfileTag(tag);
      // Only persist when the draft tag actually changes. Unconditional persist
      // recreated onboardingPersistence → new persistOnboardingDraft identity →
      // this effect re-ran → Maximum update depth → blank #root after successful preview.
      if (tag && tag !== onboardingPersistence.draft_pending_profile_tag) {
        void persistOnboardingDraft({ draft_pending_profile_tag: tag });
      }
    } else if (!hasStoredSubscription) {
      setPendingProfileTag(onboardingPersistence.draft_pending_profile_tag ?? null);
    }
  }, [
    hasStoredSubscription,
    onboardingPersistence.draft_pending_profile_tag,
    persistOnboardingDraft,
    preview,
  ]);

  const renderStepContent = () => {
    if (!currentStep) {
      return null;
    }
    switch (currentStep.id) {
      case "welcome":
        return (
          <div className="space-y-6">
            <div className="flex items-start gap-4">
              <Shield className="size-10 shrink-0 text-primary-fixed neo-text-glow-primary" />
              <div className="space-y-3">
                <h2 className="font-display text-headline-lg-mobile text-on-surface">
                  Добро пожаловать в Fracture
                </h2>
                <p className="font-body-md text-body-md text-on-surface-variant">
                  Fracture подключает VLESS-подписку через Android VPN (VpnService) и Xray.
                  За несколько шагов вы импортируете подписку, выберете профиль и включите туннель.
                </p>
              </div>
            </div>
            <ul className="grid gap-3">
              <NeoPanel className="p-4">
                <p className="font-label-caps text-label-caps text-primary-fixed">URL подписки</p>
                <p className="mt-2 text-sm text-on-surface-variant">
                  Ссылка из личного кабинета провайдера с VLESS-конфигурацией.
                </p>
              </NeoPanel>
              <NeoPanel className="p-4">
                <p className="font-label-caps text-label-caps text-primary-fixed">
                  Разрешение VPN
                </p>
                <p className="mt-2 text-sm text-on-surface-variant">
                  Android VpnService — для создания защищённого туннеля.
                </p>
              </NeoPanel>
              <NeoPanel className="p-4">
                <p className="font-label-caps text-label-caps text-primary-fixed">Подключение</p>
                <p className="mt-2 text-sm text-on-surface-variant">
                  Выбор поддерживаемого профиля и запуск VPN одной кнопкой.
                </p>
              </NeoPanel>
            </ul>
          </div>
        );

      case "permissions":
        return (
          <div className="space-y-4">
            <div>
              <h2 className="font-display text-headline-lg-mobile text-on-surface">
                Подготовка среды
              </h2>
              <p className="mt-2 text-on-surface-variant">
                Перед подключением Fracture нужно разрешение Android на создание VPN-туннеля.
              </p>
            </div>

            {vpnPhase === "not_available" ? (
              <NeoPanel className="p-4">
                <p className="text-sm text-on-surface-variant">
                  VPN недоступен. Вы можете пропустить мастер и использовать остальные
                  функции приложения.
                </p>
              </NeoPanel>
            ) : (
              <>
                <NeoPanel
                  elevated
                  className="space-y-4 border-primary-fixed/20 bg-surface-container-high p-5"
                >
                  <h3 className="font-display text-base text-on-surface">
                    Раскрытие информации о VPN (VpnService)
                  </h3>
                  <div className="space-y-3 text-sm leading-relaxed text-on-surface">
                    <p>
                      <strong>Fracture использует Android VpnService</strong> для создания
                      локального VPN-туннеля. Весь сетевой трафик устройства, направленный через
                      туннель, проходит через клиент Fracture и далее по конфигурации VLESS/Xray,
                      которую вы импортируете из подписки.
                    </p>
                    <p>
                      Fracture <strong>не собирает и не передаёт</strong> ваши данные третьим
                      лицам — трафик обрабатывается локально на устройстве и отправляется только на
                      серверы, указанные в вашей подписке. Разрешение VPN необходимо для работы
                      защищённого подключения.
                    </p>
                    <p>
                      Нажимая «Запросить разрешение VPN» ниже, вы подтверждаете, что понимаете
                      назначение VPN-туннеля и согласны предоставить системное разрешение.
                    </p>
                  </div>
                </NeoPanel>

                <div className="flex flex-wrap items-center gap-3">
                  <NeoButton
                    disabled={busy || preparingVpn || onboardingReadiness.permissions_ready}
                    onClick={() => void handleRequestVpnPermission()}
                  >
                    {preparingVpn ? "Запрос…" : "Запросить разрешение VPN"}
                  </NeoButton>
                  {onboardingReadiness.permissions_ready && (
                    <NeoBadge variant="success" className="neo-verified-pulse">
                      Разрешение получено
                    </NeoBadge>
                  )}
                  <NeoButton
                    variant="ghost"
                    size="sm"
                    disabled={refreshingSetup}
                    onClick={() => void handleRefreshSetup()}
                  >
                    <RefreshCw
                      className={cn("mr-2 size-4", refreshingSetup && "animate-spin")}
                    />
                    Обновить статус
                  </NeoButton>
                </div>

                {vpnStatus?.state === "permission_denied" && (
                  <NeoPanel className="border-error/40 bg-error-container/10 p-4">
                    <p className="text-sm text-error">
                      Разрешение VPN отклонено. Откройте настройки приложения и повторите запрос.
                    </p>
                    <NeoButton
                      variant="secondary"
                      size="sm"
                      className="mt-3"
                      onClick={() => void handleOpenAndroidSettings("app_details")}
                    >
                      Настройки приложения
                    </NeoButton>
                  </NeoPanel>
                )}
              </>
            )}
          </div>
        );

      case "subscription":
        return (
          <div className="space-y-4">
            <div>
              <h2 className="font-display text-headline-lg-mobile text-on-surface">
                Импорт подписки
              </h2>
              <p className="mt-2 text-on-surface-variant">
                Вставьте URL VLESS-подписки. Fracture проверит конфигурацию через Xray и покажет
                поддерживаемые профили перед сохранением.
              </p>
            </div>

            {hasStoredSubscription ? (
              <NeoPanel className="border-primary-fixed/30 bg-primary-container/5 p-4">
                <p className="text-sm text-on-surface">
                  Подписка сохранена на устройстве. Перейдите к выбору профиля или обновите
                  подписку на экране «Подписки».
                </p>
                <NeoButton
                  variant="secondary"
                  size="sm"
                  className="mt-3"
                  onClick={() => navigateTo("subscriptions")}
                >
                  Открыть «Подписки»
                </NeoButton>
              </NeoPanel>
            ) : (
              <div className="space-y-4">
                {!altSubscriptionSource || subscriptionSource === "url" ? (
                  <NeoInputFrame
                    label="URL подписки"
                    type="url"
                    value={subscriptionUrl}
                    onChange={(e) => handleSubscriptionUrlChange(e.target.value)}
                    placeholder="https://example.com/subscription"
                  />
                ) : (
                  <div className="space-y-2">
                    <Label className="font-label-caps text-label-caps uppercase tracking-widest text-on-surface-variant">
                      Тело подписки
                    </Label>
                    <Textarea
                      value={subscriptionBody}
                      onChange={(e) => handleSubscriptionBodyChange(e.target.value)}
                      placeholder="vless://… или base64"
                      rows={5}
                      className="font-code-sm text-code-sm"
                    />
                  </div>
                )}

                <NeoButton
                  variant="ghost"
                  size="sm"
                  onClick={() => {
                    setAltSubscriptionSource((v) => !v);
                    handleSubscriptionSourceChange(
                      !altSubscriptionSource ? "body" : "url",
                    );
                  }}
                >
                  {altSubscriptionSource ? "Только URL" : "Другой способ"}
                </NeoButton>

                <div className="flex min-w-0 flex-col gap-2 sm:flex-row sm:flex-wrap">
                  <NeoButton
                    wrap
                    className="w-full sm:w-auto"
                    variant="secondary"
                    disabled={busy}
                    onClick={() => void handlePreview()}
                  >
                    Проверить подписку
                  </NeoButton>
                  <NeoButton
                    wrap
                    className="w-full min-w-0 sm:w-auto"
                    disabled={busy || !preview}
                    onClick={() => void handleInstall(pendingProfileTag)}
                  >
                    Сохранить подписку
                  </NeoButton>
                </div>

                {preview && (
                  <NeoPanel className="p-4">
                    <p className="text-sm text-on-surface">
                      Проверено профилей:{" "}
                      <strong>{preview.profile_count}</strong>
                      {" · "}
                      Поддерживаемых:{" "}
                      <strong>{preview.capabilities?.supported_profile_count ?? 0}</strong>
                    </p>
                  </NeoPanel>
                )}
              </div>
            )}
          </div>
        );

      case "profile":
        return (
          <div className="space-y-4">
            <div>
              <h2 className="font-display text-headline-lg-mobile text-on-surface">
                Выбор профиля
              </h2>
              <p className="mt-2 text-on-surface-variant">
                Выберите поддерживаемый VLESS-профиль. Неподдерживаемые ссылки будут пропущены —
                причины показаны ниже.
              </p>
            </div>
            <ProfileSelector
              capabilities={profileCapabilities}
              selectedTag={hasStoredSubscription ? selectedProfileTag : pendingProfileTag}
              notice={profileSelectionNotice}
              busy={busy}
              compact
              onSelect={(tag) => {
                if (hasStoredSubscription) {
                  void selectProfile(tag);
                } else {
                  setPendingProfileTag(tag);
                  void persistOnboardingDraft({ draft_pending_profile_tag: tag });
                }
              }}
            />
          </div>
        );

      case "connect":
        return (
          <div className="space-y-6">
            <div>
              <h2 className="font-display text-headline-lg-mobile text-on-surface">
                Подключение
              </h2>
              <p className="mt-2 text-on-surface-variant">
                Включите VPN-туннель Fracture. После успешного подключения мастер завершится
                автоматически.
              </p>
            </div>

            <div className="flex flex-col items-center gap-4 py-4">
              <NeoConnectionToggle
                phase={connectionPhase}
                connected={connectionPhase === "connected"}
                connecting={isConnectingVisual(connectionPhase)}
                onToggle={() => void handleConnectionToggle()}
                label={toggleLabel}
                disabled={connectionPolicy.disabled}
                size="md"
              />
              <RelayFallbackControls {...relayFallback} />
              {!hasStoredSubscription && (
                <p className="text-center text-sm text-on-surface-variant">
                  Сначала сохраните подписку на предыдущем шаге.
                </p>
              )}
              {hasStoredSubscription && !onboardingReadiness.has_supported_profile && (
                <p className="text-center text-sm text-on-surface-variant">
                  Сначала выберите поддерживаемый профиль на предыдущем шаге.
                </p>
              )}
            </div>

            {vpnStatus?.message &&
              vpnStatus.state !== "connected" &&
              vpnStatus.state !== "disconnected" && (
                <NeoPanel className="border-error/40 bg-error-container/10 p-4" role="alert">
                  <p className="font-code-sm text-code-sm text-error">
                    {vpnStatus.message}
                  </p>
                  <div className="mt-3 flex flex-wrap gap-2">
                    <NeoButton
                      variant="secondary"
                      size="sm"
                      disabled={busy}
                      onClick={() => void handleConnectionToggle()}
                    >
                      <RefreshCw className="mr-1.5 size-4" />
                      Повторить
                    </NeoButton>
                    {(vpnStatus.state === "permission_denied" ||
                      vpnStatus.state === "permission_required") && (
                      <NeoButton
                        variant="ghost"
                        size="sm"
                        onClick={() => void handleOpenAndroidSettings("vpn_settings")}
                      >
                        Настройки VPN
                      </NeoButton>
                    )}
                    {vpnStatus.state === "another_vpn_active" && (
                      <NeoButton
                        variant="ghost"
                        size="sm"
                        onClick={() => void handleOpenAndroidSettings("vpn_settings")}
                      >
                        Отключить другой VPN
                      </NeoButton>
                    )}
                  </div>
                </NeoPanel>
              )}

            {vpnConnected && (
              <NeoPanel className="border-primary-fixed/30 bg-primary-container/5 p-4">
                <p className="flex items-center gap-2 text-sm text-on-surface">
                  <Check className="size-4 text-primary-fixed" />
                  VPN подключён. Мастер настройки завершён.
                </p>
              </NeoPanel>
            )}
          </div>
        );

      default:
        return null;
    }
  };

  return (
    <div className="mx-auto flex w-full max-w-2xl flex-col gap-6 py-4">
      <header className="text-center">
        <h1
          tabIndex={-1}
          data-screen-heading=""
          className="neo-focus-ring font-display text-display tracking-tighter text-primary-fixed neo-text-glow-primary"
        >
          <NeoBrandMark showWordmark wordmarkClassName="truncate" />
        </h1>
        <p className="mt-2 font-code-sm text-code-sm uppercase tracking-widest text-on-surface-variant">
          Первичная настройка
        </p>
      </header>

      <NeoPanel elevated className="overflow-hidden">
        <NeoWizardProgress progress={progressPercent} steps={progressSteps} />

        <div className="space-y-6 p-6 md:p-8">
          <ReadinessStatusPanel
            blockers={onboardingReadiness.blockers}
            recommended={onboardingReadiness.recommended}
          />

          {onboardingBootstrap === "failed" ? (
            <NeoPanel className="space-y-3 border-error/40 bg-error-container/10 p-4">
              <p className="text-sm text-error">
                Не удалось загрузить состояние приложения за 8 с.
              </p>
              <NeoButton
                variant="secondary"
                size="sm"
                disabled={busy}
                onClick={() => void retryOnboardingBootstrap()}
              >
                <RefreshCw className="mr-2 size-4" />
                Повторить
              </NeoButton>
            </NeoPanel>
          ) : null}

          {renderStepContent()}

          <div className="flex flex-col gap-3 border-t border-outline-variant/30 pt-6 sm:flex-row sm:items-center sm:justify-between">
            <div className="flex flex-wrap gap-2">
              <NeoButton variant="ghost" disabled={busy} onClick={handleSkip}>
                Пропустить
              </NeoButton>
              <NeoButton variant="ghost" disabled={busy} onClick={handleSkip}>
                Закрыть мастер
              </NeoButton>
            </div>

            <div className="flex flex-1 flex-wrap justify-end gap-2">
              <NeoButton
                variant="ghost"
                disabled={busy || viewStepIndex === 0}
                onClick={() => onboardingBack()}
              >
                <ArrowLeft className="mr-2 size-4" />
                Назад
              </NeoButton>
              {viewStepIndex < ONBOARDING_WIZARD_STEPS.length - 1 ? (
                <NeoButton
                  disabled={busy || !canAdvance}
                  onClick={() => onboardingNext()}
                >
                  Далее
                  <ArrowRight className="ml-2 size-4" />
                </NeoButton>
              ) : (
                <NeoButton
                  disabled={busy}
                  onClick={() => {
                    completeOnboarding();
                    navigateTo("connection");
                  }}
                >
                  Завершить
                </NeoButton>
              )}
            </div>
          </div>
        </div>
      </NeoPanel>
    </div>
  );
}
