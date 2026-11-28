import {
  AlertTriangle,
  ArrowLeft,
  ArrowRight,
  Check,
  ExternalLink,
  RefreshCw,
  Shield,
  Wifi,
} from "lucide-react";
import { useCallback, useMemo, useState } from "react";
import type { ReactNode } from "react";

import { RelayFallbackControls } from "@/features/connection";
import {
  NeoBadge,
  NeoButton,
  NeoConnectionToggle,
  NeoInputFrame,
  NEO_CARD_HOVER_TITLE_CLASS,
  NeoPanel,
  NeoProgressBar,
  NeoScreenFrame,
  NeoWizardProgress,
} from "@/design-system/neo";
import { ProfileSelector } from "@/features/profile";
import type { DesktopAppState } from "@/platforms/desktop/useDesktopApp";
import { formatMacosDaemonStatus } from "@/platforms/desktop/useDesktopApp";
import {
  connectionPhaseLabel,
  isConnectingVisual,
} from "@/shared/connection/phase";
import { wizardStepIndex } from "@/features/onboarding";
import {
  ONBOARDING_WIZARD_STEPS,
  resolveWizardReadinessIndex,
  wizardStepState,
} from "@/features/onboarding";
import { cn } from "@/shared/ui/utils";
import type { MacosDaemonRegistrationView, SubscriptionProgressPhase } from "@/types";
import { LAUNCHD_LABEL } from "@/shared/constants";

type Props = Pick<
  DesktopAppState,
  | "platform"
  | "isMac"
  | "isWin"
  | "bootstrapError"
  | "displayError"
  | "macosDaemon"
  | "busy"
  | "registerMacosDaemon"
  | "installUnsignedMacosDaemon"
  | "openMacosLoginItems"
  | "openWindowsServices"
  | "openLogs"
  | "retryBootstrap"
  | "handleUnregisterMacosDaemon"
  | "onboardingReadiness"
  | "onboardingPersistence"
  | "dismissOnboarding"
  | "completeOnboarding"
  | "setOnboardingWizardStep"
  | "setActiveScreen"
  | "onboardingViewStep"
  | "onboardingBootstrap"
  | "onboardingCanAdvance"
  | "onboardingNext"
  | "onboardingBack"
  | "onboardingGoto"
  | "subscriptionDraft"
  | "setSubscriptionDraft"
  | "handleInstallSubscription"
  | "hasInstalledSubscription"
  | "subscriptionProgress"
  | "progressPhase"
  | "progressPct"
  | "PHASE_LABELS"
  | "capabilities"
  | "selectedProfileTag"
  | "profileSelectionNotice"
  | "selectProfile"
  | "isConnected"
  | "connectionPhase"
  | "connectionMode"
  | "connectionPolicy"
  | "handleConnectionToggle"
  | "relayFallback"
  | "status"
  | "refreshStatus"
>;

function WizardStep({
  done = false,
  active = false,
  title,
  children,
}: {
  done?: boolean;
  active?: boolean;
  title: string;
  children: ReactNode;
}) {
  return (
    <li className="relative flex gap-4 pb-8 last:pb-0">
      <div
        className={cn(
          "absolute left-[11px] top-6 h-[calc(100%-12px)] w-px last:hidden",
          active ? "bg-primary-fixed/40 neo-wizard-progress-fill" : "bg-outline-variant/30",
        )}
      />
      <div className="relative z-10 mt-0.5 shrink-0">
        {done ? (
          <Check className="size-6 text-primary-fixed neo-text-glow-primary neo-verified-pulse" />
        ) : (
          <span
            className={cn(
              "flex size-6 items-center justify-center rounded-full border text-xs",
              active
                ? "border-primary-fixed bg-primary-container/10 text-primary-fixed neo-connected-glow-reduced"
                : "border-outline-variant/50 text-on-surface-variant",
            )}
          />
        )}
      </div>
      <div className="min-w-0 flex-1 space-y-1">
        <div
          className={cn(
            "font-label-caps text-label-caps uppercase tracking-widest",
            active || done ? "text-primary-fixed" : "text-on-surface",
          )}
        >
          {title}
        </div>
        <div className="font-body-md text-body-md text-on-surface-variant">{children}</div>
      </div>
    </li>
  );
}

function macosPrimaryAction(status: MacosDaemonRegistrationView["status"] | undefined) {
  if (status === "requires_approval") return "open_login_items";
  if (status === "enabled") return "retry";
  if (status === "not_found" || status === "not_registered") return "install_unsigned";
  return "register";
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
        <ul className="space-y-1 text-sm text-on-surface-variant">
          {blockers.map((blocker) => (
            <li key={blocker} className="flex gap-2">
              <AlertTriangle className="mt-0.5 size-4 shrink-0 text-primary-fixed-dim" />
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

export function DesktopSetupWizardScreen({
  platform,
  isMac,
  isWin,
  bootstrapError,
  displayError,
  macosDaemon,
  busy,
  registerMacosDaemon,
  installUnsignedMacosDaemon,
  openMacosLoginItems,
  openWindowsServices,
  openLogs,
  retryBootstrap,
  handleUnregisterMacosDaemon,
  onboardingReadiness,
  dismissOnboarding,
  completeOnboarding,
  setActiveScreen,
  onboardingViewStep,
  onboardingBootstrap,
  onboardingCanAdvance,
  onboardingNext,
  onboardingBack,
  subscriptionDraft,
  setSubscriptionDraft,
  handleInstallSubscription,
  hasInstalledSubscription,
  subscriptionProgress,
  progressPhase,
  progressPct,
  PHASE_LABELS,
  capabilities,
  selectedProfileTag,
  profileSelectionNotice,
  selectProfile,
  isConnected,
  connectionPhase,
  connectionMode,
  connectionPolicy,
  handleConnectionToggle,
  relayFallback,
  refreshStatus,
}: Props) {
  const readinessIndex = resolveWizardReadinessIndex(onboardingReadiness.phase);
  const viewStepIndex = wizardStepIndex(onboardingViewStep);
  const [altSubscriptionSource, setAltSubscriptionSource] = useState(false);

  const canAdvance = onboardingCanAdvance;

  const handleSkip = useCallback(() => {
    dismissOnboarding();
    setActiveScreen("connection");
  }, [dismissOnboarding, setActiveScreen]);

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

  const error = bootstrapError ?? displayError;
  const macosAction = macosPrimaryAction(macosDaemon?.status);
  const daemonEnabled = macosDaemon?.status === "enabled";
  const currentStep =
    ONBOARDING_WIZARD_STEPS[viewStepIndex] ?? ONBOARDING_WIZARD_STEPS[0];
  const toggleLabel = connectionPhaseLabel(connectionPhase);

  const renderPermissionsSubsection = () => (
    <div className="space-y-4">
      {error && (
        <NeoPanel className="border-error/40 bg-error-container/10 p-4" role="alert">
          <p className="font-code-sm text-code-sm text-error">{error}</p>
        </NeoPanel>
      )}

      {isMac && macosDaemon && (
        <div className="flex flex-wrap items-center gap-2 rounded-lg border border-outline-variant/20 bg-surface-container-low p-4">
          <span className="font-body-md text-body-md">Регистрация службы macOS:</span>
          <NeoBadge variant={daemonEnabled ? "success" : "default"}>
            {formatMacosDaemonStatus(macosDaemon.status)}
          </NeoBadge>
          <span className="font-code-sm text-code-sm text-on-surface-variant">
            {macosDaemon.message}
          </span>
        </div>
      )}

      <ol className="space-y-0">
        {isMac && (
          <>
            <WizardStep title="Регистрация фоновой службы" done={daemonEnabled} active={!daemonEnabled}>
              Нажмите <strong>Зарегистрировать службу</strong>. macOS может запросить подтверждение
              для{" "}
              <code className="rounded bg-surface-container px-1 font-code-sm">
                {LAUNCHD_LABEL}
              </code>
              .
            </WizardStep>
            <WizardStep
              title="Подтверждение в Login Items"
              done={daemonEnabled}
              active={macosDaemon?.status === "requires_approval"}
            >
              Если статус <strong>requires approval</strong>, откройте System Settings → General →
              Login Items и включите фоновый элемент Fracture.
            </WizardStep>
            <WizardStep title="Вернуться в Fracture и повторить" active={daemonEnabled}>
              После подтверждения нажмите <strong>Повторить подключение</strong>.
            </WizardStep>
            <WizardStep title="Альтернативная установка службы">
              Если обычная регистрация недоступна, используйте установку ниже. macOS запросит пароль
              администратора, затем Fracture установит службу и Xray в{" "}
              <code className="rounded bg-surface-container px-1">/usr/local/bin</code>.
            </WizardStep>
          </>
        )}

        {isWin && (
          <>
            <WizardStep title="Открыть службы Windows" active>
              Найдите <strong>Fracture Service</strong> / <strong>FractureService</strong>.
            </WizardStep>
            <WizardStep title="Запустить или перезапустить службу">
              Если остановлена — запустите. Если отсутствует — переустановите MSI, т.к. компонент
              службы не зарегистрирован.
            </WizardStep>
            <WizardStep title="Повторить из Fracture">
              Вернитесь в приложение и нажмите <strong>Повторить подключение</strong>.
            </WizardStep>
          </>
        )}

        {!isMac && !isWin && (
          <>
            <WizardStep title="Запустить службу Fracture" active>
              Запустите фоновую службу Fracture — она управляет подключением и системным прокси.
            </WizardStep>
            <WizardStep title="Повторить из Fracture">
              Вернитесь в приложение и нажмите <strong>Повторить подключение</strong>.
            </WizardStep>
          </>
        )}
      </ol>

      {(bootstrapError || !onboardingReadiness.permissions_ready) && (
        <div className="flex flex-wrap gap-2">
          <NeoButton variant="secondary" disabled={busy} onClick={() => void openLogs()}>
            Открыть логи
          </NeoButton>
          {isMac && (
            <>
              <NeoButton
                variant={macosAction === "install_unsigned" ? "primary" : "secondary"}
                disabled={busy}
                onClick={() => void installUnsignedMacosDaemon()}
              >
                Установить службу
              </NeoButton>
              <NeoButton
                variant={macosAction === "register" ? "primary" : "secondary"}
                disabled={busy || macosDaemon?.status === "not_found"}
                onClick={() => void registerMacosDaemon()}
              >
                Зарегистрировать службу
              </NeoButton>
              <NeoButton
                variant={macosAction === "open_login_items" ? "primary" : "secondary"}
                disabled={busy}
                onClick={() => void openMacosLoginItems()}
              >
                <ExternalLink className="size-4" />
                Login Items
              </NeoButton>
              <NeoButton
                variant="ghost"
                disabled={busy}
                onClick={() => void handleUnregisterMacosDaemon()}
              >
                Снять регистрацию
              </NeoButton>
            </>
          )}
          {isWin && (
            <NeoButton disabled={busy} onClick={() => void openWindowsServices()}>
              <ExternalLink className="size-4" />
              Службы Windows
            </NeoButton>
          )}
          <NeoButton
            variant={macosAction === "retry" || !isMac ? "primary" : "secondary"}
            disabled={busy}
            onClick={() => void retryBootstrap()}
          >
            <RefreshCw className="size-4" />
            Повторить подключение
          </NeoButton>
        </div>
      )}

      {platform === "other" && (
        <p className="text-sm text-on-surface-variant">
          Платформа: {platform}. Следуйте документации по установке службы для вашей ОС.
        </p>
      )}
    </div>
  );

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
                <h2 className="font-display text-headline-lg-mobile text-on-surface md:text-headline-lg">
                  Добро пожаловать в Fracture
                </h2>
                <p className="font-body-md text-body-md text-on-surface-variant">
                  Fracture — клиент VLESS-подписок с системным прокси и Xray. За несколько шагов вы
                  импортируете подписку, выберете поддерживаемый профиль и включите подключение.
                </p>
              </div>
            </div>
            <ul className="grid gap-3 sm:grid-cols-3">
              <NeoPanel className="p-4">
                <p className="font-label-caps text-label-caps text-primary-fixed">1. Подписка</p>
                <p className="mt-2 text-sm text-on-surface-variant">
                  URL VLESS-подписки от провайдера или локальный файл с ссылками.
                </p>
              </NeoPanel>
              <NeoPanel className="p-4">
                <p className="font-label-caps text-label-caps text-primary-fixed">
                  2. Разрешения
                </p>
                <p className="mt-2 text-sm text-on-surface-variant">
                  Фоновая служба Fracture управляет подключением и системным прокси.
                </p>
              </NeoPanel>
              <NeoPanel className="p-4">
                <p className="font-label-caps text-label-caps text-primary-fixed">
                  3. Подключение
                </p>
                <p className="mt-2 text-sm text-on-surface-variant">
                  Выбор поддерживаемого профиля и включение прокси одним переключателем.
                </p>
              </NeoPanel>
            </ul>
          </div>
        );

      case "permissions":
        return (
          <div className="space-y-4">
            <div>
              <h2 className="font-display text-headline-lg-mobile text-on-surface md:text-headline-lg">
                Подготовка среды
              </h2>
              <p className="mt-2 font-body-md text-body-md text-on-surface-variant">
                Приложению нужна фоновая служба Fracture, которая управляет подключением и
                системным прокси. Настройте её один раз — дальше Fracture будет работать из трея.
              </p>
            </div>
            {renderPermissionsSubsection()}
          </div>
        );

      case "subscription":
        return (
          <div className="space-y-4">
            <div>
              <h2 className="font-display text-headline-lg-mobile text-on-surface md:text-headline-lg">
                Импорт подписки
              </h2>
              <p className="mt-2 font-body-md text-body-md text-on-surface-variant">
                Скопируйте URL подписки из личного кабинета провайдера. Fracture разберёт VLESS-ссылки,
                проверит конфиг через Xray и покажет поддерживаемые профили.
              </p>
            </div>

            {hasInstalledSubscription ? (
              <NeoPanel className="border-primary-fixed/30 bg-primary-container/5 p-4">
                <p className="text-sm text-on-surface">
                  Подписка уже установлена. Перейдите к выбору профиля или обновите подписку на
                  экране «Подписки».
                </p>
                <NeoButton
                  variant="secondary"
                  size="sm"
                  className="mt-3"
                  onClick={() => setActiveScreen("subscriptions")}
                >
                  Открыть «Подписки»
                </NeoButton>
              </NeoPanel>
            ) : (
              <div className="space-y-4">
                {!altSubscriptionSource ? (
                  <NeoInputFrame
                    label="URL подписки"
                    type="url"
                    value={subscriptionDraft.url}
                    onChange={(e) =>
                      setSubscriptionDraft((d) => ({ ...d, url: e.target.value, sourceType: "url" }))
                    }
                    placeholder="https://example.com/subscription"
                  />
                ) : subscriptionDraft.sourceType === "url" ? (
                  <NeoInputFrame
                    label="URL подписки"
                    type="url"
                    value={subscriptionDraft.url}
                    onChange={(e) =>
                      setSubscriptionDraft((d) => ({ ...d, url: e.target.value }))
                    }
                    placeholder="https://example.com/subscription"
                  />
                ) : (
                  <NeoInputFrame
                    label="Путь к локальному файлу"
                    value={subscriptionDraft.localFile}
                    onChange={(e) =>
                      setSubscriptionDraft((d) => ({ ...d, localFile: e.target.value }))
                    }
                    placeholder="/path/to/subscription.txt"
                  />
                )}

                <NeoButton
                  variant="ghost"
                  size="sm"
                  onClick={() => {
                    setAltSubscriptionSource((v) => !v);
                    if (!altSubscriptionSource) {
                      setSubscriptionDraft((d) => ({ ...d, sourceType: "local_file" }));
                    } else {
                      setSubscriptionDraft((d) => ({ ...d, sourceType: "url" }));
                    }
                  }}
                >
                  {altSubscriptionSource ? "Только URL" : "Другой способ"}
                </NeoButton>

                <div className="flex flex-wrap gap-2">
                  <NeoButton disabled={busy} onClick={handleInstallSubscription}>
                    Установить подписку
                  </NeoButton>
                  <NeoButton
                    variant="secondary"
                    disabled={busy}
                    onClick={() => setActiveScreen("subscriptions")}
                  >
                    Открыть «Подписки»
                  </NeoButton>
                </div>

                {subscriptionProgress && (
                  <NeoPanel interactive className="space-y-2 p-4">
                    <div
                      className={cn(
                        "font-label-caps text-label-caps uppercase text-on-surface",
                        NEO_CARD_HOVER_TITLE_CLASS,
                      )}
                    >
                      {PHASE_LABELS[progressPhase as SubscriptionProgressPhase]}
                    </div>
                    <NeoProgressBar
                      value={progressPct}
                      variant={
                        progressPhase === "error"
                          ? "error"
                          : progressPhase === "done"
                            ? "done"
                            : "default"
                      }
                    />
                    {subscriptionProgress.message && (
                      <p className="font-code-sm text-code-sm text-on-surface-variant">
                        {subscriptionProgress.message}
                      </p>
                    )}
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
              <h2 className="font-display text-headline-lg-mobile text-on-surface md:text-headline-lg">
                Выбор профиля
              </h2>
              <p className="mt-2 font-body-md text-body-md text-on-surface-variant">
                Выберите поддерживаемый VLESS-профиль для подключения. Неподдерживаемые ссылки
                будут пропущены — причины показаны ниже.
              </p>
            </div>
            <ProfileSelector
              capabilities={capabilities}
              selectedTag={selectedProfileTag}
              notice={profileSelectionNotice}
              busy={busy}
              compact
              onSelect={(tag) => void selectProfile(tag)}
            />
          </div>
        );

      case "connect":
        return (
          <div className="space-y-6">
            <div>
              <h2 className="font-display text-headline-lg-mobile text-on-surface md:text-headline-lg">
                Подключение
              </h2>
              <p className="mt-2 font-body-md text-body-md text-on-surface-variant">
                Включите системный прокси Fracture. После успешного подключения мастер завершится
                автоматически — переключатель также доступен на экране «Подключение».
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
              {connectionMode === "proxy" ? <RelayFallbackControls {...relayFallback} /> : null}
              {!onboardingReadiness.has_supported_profile && (
                <p className="text-center text-sm text-on-surface-variant">
                  Сначала выберите поддерживаемый профиль на предыдущем шаге.
                </p>
              )}
            </div>

            {displayError && (
              <NeoPanel className="border-error/40 bg-error-container/10 p-4" role="alert">
                <p className="font-code-sm text-code-sm text-error">{displayError}</p>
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
                  <NeoButton
                    variant="ghost"
                    size="sm"
                    disabled={busy}
                    onClick={() => void refreshStatus()}
                  >
                    Обновить статус
                  </NeoButton>
                  <NeoButton
                    variant="ghost"
                    size="sm"
                    onClick={() => setActiveScreen("connection")}
                  >
                    <Wifi className="mr-1.5 size-4" />
                    Экран «Подключение»
                  </NeoButton>
                </div>
              </NeoPanel>
            )}

            {isConnected && (
              <NeoPanel className="border-primary-fixed/30 bg-primary-container/5 p-4">
                <p className="flex items-center gap-2 text-sm text-on-surface">
                  <Check className="size-4 text-primary-fixed" />
                  Прокси подключён. Мастер настройки завершён.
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
    <NeoScreenFrame title="Мастер настройки">
      <div className="mx-auto flex w-full max-w-3xl flex-col gap-6">
        <NeoPanel elevated className="overflow-hidden">
          <NeoWizardProgress
            progress={progressPercent}
            steps={progressSteps}
          />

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
                  onClick={() => void retryBootstrap()}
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
                <NeoButton
                  variant="ghost"
                  disabled={busy}
                  onClick={handleSkip}
                >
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
                      setActiveScreen("connection");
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
    </NeoScreenFrame>
  );
}
