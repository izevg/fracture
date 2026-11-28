import type {
  AndroidVpnStatus,
  MacosDaemonRegistrationView,
  MobileRuntimeView,
  MobileSetupStep,
  OnboardingPersistence,
  OnboardingPhase,
  OnboardingReadiness,
  SubscriptionCapabilities,
  StatusView,
} from "@/types";

export interface OnboardingStepMeta {
  id: string;
  title: string;
  phase: OnboardingPhase;
}

export const ONBOARDING_STEPS: OnboardingStepMeta[] = [
  { id: "welcome", title: "Добро пожаловать", phase: "welcome" },
  { id: "permissions", title: "Подготовка среды", phase: "permissions" },
  { id: "subscription", title: "Импорт подписки", phase: "subscription" },
  { id: "profile", title: "Выбор профиля", phase: "profile" },
  { id: "connect", title: "Подключение", phase: "connect" },
  { id: "complete", title: "Готово", phase: "complete" },
];

export function resolveWizardStepIndex(phase: OnboardingPhase): number {
  const index = ONBOARDING_STEPS.findIndex((step) => step.phase === phase);
  return index >= 0 ? index : 0;
}

/** First-run wizard steps (excludes terminal `complete` phase). */
export const ONBOARDING_WIZARD_STEPS: OnboardingStepMeta[] = ONBOARDING_STEPS.filter(
  (step) => step.phase !== "complete",
);

/**
 * Readiness index for wizard UI navigation/progress.
 * Clamps `complete` (and any out-of-range phase index) to the last wizard step so
 * auto-advance never selects `ONBOARDING_WIZARD_STEPS[length]` (undefined → blank/crash).
 */
export function resolveWizardReadinessIndex(phase: OnboardingPhase): number {
  const maxIndex = ONBOARDING_WIZARD_STEPS.length - 1;
  return Math.min(resolveWizardStepIndex(phase), maxIndex);
}

export function resolveInitialWizardStepIndex(
  phase: OnboardingPhase,
  wizardStep: string | null | undefined,
): number {
  const fromPhase = resolveWizardReadinessIndex(phase);
  if (wizardStep) {
    const fromPersisted = ONBOARDING_WIZARD_STEPS.findIndex(
      (step) => step.id === wizardStep,
    );
    if (fromPersisted >= 0) {
      return fromPersisted;
    }
  }
  return fromPhase;
}

export type WizardProgressStepState = "complete" | "active" | "pending";

export function wizardStepState(
  stepIndex: number,
  readinessIndex: number,
  viewIndex: number,
): WizardProgressStepState {
  if (stepIndex < readinessIndex) {
    return "complete";
  }
  if (stepIndex === viewIndex) {
    return "active";
  }
  return "pending";
}

/** Forward navigation is allowed only after the current wizard step is complete. */
export function canAdvanceWizardStep(
  viewStepIndex: number,
  readinessIndex: number,
): boolean {
  return viewStepIndex < readinessIndex;
}

/** Users may open a wizard step only when all prior steps are complete. */
export function canNavigateToWizardStep(
  targetIndex: number,
  readinessIndex: number,
): boolean {
  return targetIndex <= readinessIndex;
}

function supportedProfileCount(
  capabilities: SubscriptionCapabilities | null | undefined,
): number {
  return capabilities?.supported_profile_count ?? 0;
}

function hasSupportedProfileSelection(
  capabilities: SubscriptionCapabilities | null | undefined,
  selectedProfileTag: string | null | undefined,
): boolean {
  const tag = selectedProfileTag?.trim();
  if (!tag) {
    return false;
  }

  const profile = capabilities?.profiles?.find((entry) => entry.tag === tag);
  return profile?.supported === true;
}

function mergePersistence(
  readiness: Omit<OnboardingReadiness, "completed_at" | "dismissed_at">,
  persistence: OnboardingPersistence | null | undefined,
): OnboardingReadiness {
  return {
    ...readiness,
    completed_at: persistence?.completed_at ?? null,
    dismissed_at: persistence?.dismissed_at ?? null,
  };
}

export interface DeriveDesktopOnboardingInput {
  bootstrapError: string | null;
  status: StatusView | null;
  hasInstalledSubscription: boolean;
  capabilities: SubscriptionCapabilities | null;
  selectedProfileTag: string | null;
  isConnected: boolean;
  macosDaemon?: MacosDaemonRegistrationView | null;
  /** Installed service older than the bundled one (macOS freshness probe). */
  macosServiceStale?: boolean;
  platform?: "macos" | "windows" | "other";
  onboarding?: OnboardingPersistence | null;
}

export function deriveDesktopRuntimeReady(input: {
  bootstrapError: string | null;
  status: StatusView | null;
  macosDaemon?: MacosDaemonRegistrationView | null;
  macosServiceStale?: boolean;
  platform?: "macos" | "windows" | "other";
}): boolean {
  if (input.bootstrapError) return false;
  if (!input.status) return false;
  if (input.platform === "macos") {
    return input.macosDaemon?.status === "enabled" && input.macosServiceStale !== true;
  }
  return true;
}

export function deriveDesktopOnboarding(
  input: DeriveDesktopOnboardingInput,
): OnboardingReadiness {
  const runtime_ready = deriveDesktopRuntimeReady(input);
  const permissions_ready = runtime_ready;
  const has_subscription = input.hasInstalledSubscription;
  const has_supported_profile = hasSupportedProfileSelection(
    input.capabilities,
    input.selectedProfileTag,
  );

  const blockers: string[] = [];
  let recommended: string | null = null;
  let phase: OnboardingPhase = "complete";

  if (!permissions_ready) {
    phase = "permissions";
    if (input.bootstrapError) {
      blockers.push(
        "Служба Fracture недоступна — не удаётся связаться с фоновым сервисом.",
      );
      recommended =
        "Откройте мастер настройки и установите или перезапустите службу Fracture.";
    } else if (!input.status) {
      blockers.push("Служба Fracture недоступна.");
      recommended = "Подождите загрузки приложения или повторите проверку службы.";
    } else if (
      input.platform === "macos" &&
      input.macosDaemon?.status === "enabled" &&
      input.macosServiceStale === true
    ) {
      blockers.push("Фоновая служба macOS устарела и требует обновления.");
      recommended = "Обновите службу в мастере настройки и повторите подключение.";
    } else if (
      input.platform === "macos" &&
      input.macosDaemon?.status !== "enabled"
    ) {
      const daemonStatus = input.macosDaemon?.status;
      if (daemonStatus === "requires_approval") {
        blockers.push(
          "Фоновая служба macOS зарегистрирована, но требует подтверждения в Login Items.",
        );
        recommended =
          "Откройте Login Items и разрешите Fracture, затем перезапустите проверку.";
      } else if (daemonStatus === "not_registered" || daemonStatus === "not_found") {
        blockers.push("Фоновая служба macOS не установлена.");
        recommended = "Установите системную службу Fracture через мастер настройки.";
      } else {
        blockers.push("Фоновая служба macOS не активна.");
        recommended =
          "Зарегистрируйте или обновите фоновую службу в мастере настройки.";
      }
    }
  } else if (!has_subscription) {
    phase = "subscription";
    blockers.push("Подписка не установлена — нет доступных профилей для подключения.");
    recommended =
      "Вставьте URL подписки или импортируйте файл на экране «Подписки».";
  } else if (!has_supported_profile) {
    phase = "profile";
    const supported = supportedProfileCount(input.capabilities);
    if (supported === 0) {
      blockers.push("В подписке нет поддерживаемых профилей.");
      recommended =
        "Проверьте содержимое подписки или обновите её с поддерживаемым VLESS-профилем.";
    } else if (!input.selectedProfileTag?.trim()) {
      blockers.push("Профиль для подключения не выбран.");
      recommended = "Выберите поддерживаемый профиль в списке доступных.";
    } else {
      blockers.push("Выбранный профиль недоступен или не поддерживается.");
      recommended = "Выберите другой поддерживаемый профиль из подписки.";
    }
  } else if (!input.isConnected) {
    phase = "connect";
    blockers.push("Прокси не подключён.");
    recommended = "Включите подключение на экране «Подключение».";
  }

  return mergePersistence(
    {
      phase,
      blockers,
      recommended,
      has_subscription,
      has_supported_profile,
      permissions_ready,
      runtime_ready,
    },
    input.onboarding,
  );
}

export interface DeriveMobileOnboardingInput {
  runtime: MobileRuntimeView | null;
  hasStoredSubscription: boolean;
  capabilities: SubscriptionCapabilities | null;
  selectedProfileTag: string | null;
  vpnStatus: AndroidVpnStatus | null;
  setupSteps?: MobileSetupStep[];
  onboarding?: OnboardingPersistence | null;
  /** Result of `checkVpnPermission` / prepare grant — never inferred from VPN state. */
  vpnPermissionGranted?: boolean;
}

function findSetupStep(
  steps: MobileSetupStep[] | undefined,
  id: string,
): MobileSetupStep | undefined {
  return steps?.find((step) => step.id === id);
}

function deriveMobilePermissionsReady(input: DeriveMobileOnboardingInput): boolean {
  const runtime = input.runtime;
  if (!runtime) return false;

  if (runtime.vpn_phase === "not_available") {
    return true;
  }

  if (input.vpnPermissionGranted === true) {
    return true;
  }

  const vpnPermissionStep = findSetupStep(input.setupSteps, "vpn_permission");
  return vpnPermissionStep?.status === "complete";
}

function deriveMobileRuntimeReady(input: DeriveMobileOnboardingInput): boolean {
  if (!input.runtime) return false;
  return true;
}

export function deriveMobileOnboarding(
  input: DeriveMobileOnboardingInput,
): OnboardingReadiness {
  const runtime_ready = deriveMobileRuntimeReady(input);
  const permissions_ready = deriveMobilePermissionsReady(input);
  const has_subscription = input.hasStoredSubscription;
  const has_supported_profile = hasSupportedProfileSelection(
    input.capabilities,
    input.selectedProfileTag,
  );
  const isConnected = input.vpnStatus?.state === "connected";

  const blockers: string[] = [];
  let recommended: string | null = null;
  let phase: OnboardingPhase = "complete";

  if (!permissions_ready) {
    phase = "permissions";
    if (!input.runtime) {
      blockers.push("Статус ещё загружается.");
      recommended = "Подождите инициализации приложения.";
    } else if (input.runtime.vpn_phase === "experimental") {
      blockers.push("Для VPN нужно разрешение Android VpnService.");
      recommended =
        "Подтвердите разрешение VPN при подключении или в шаге настройки.";
    }
  } else if (!has_subscription) {
    phase = "subscription";
    blockers.push("Подписка не сохранена на устройстве.");
    recommended = "Добавьте URL подписки и сохраните её на экране «Подписки».";
  } else if (!has_supported_profile) {
    phase = "profile";
    const supported = supportedProfileCount(input.capabilities);
    if (supported === 0) {
      blockers.push("В подписке нет поддерживаемых профилей.");
      recommended =
        "Обновите подписку или выберите другую с поддерживаемым VLESS.";
    } else if (!input.selectedProfileTag?.trim()) {
      blockers.push("Профиль для VPN не выбран.");
      recommended = "Выберите поддерживаемый профиль перед подключением.";
    } else {
      blockers.push("Выбранный профиль недоступен или не поддерживается.");
      recommended = "Выберите другой поддерживаемый профиль из подписки.";
    }
  } else if (!isConnected) {
    phase = "connect";
    const vpnState = input.vpnStatus?.state;
    if (vpnState === "permission_required" || vpnState === "permission_denied") {
      blockers.push("VPN не подключён — не выдано разрешение.");
      recommended = "Подтвердите разрешение VPN и повторите подключение.";
    } else if (vpnState === "another_vpn_active") {
      blockers.push("Активен другой VPN-профиль.");
      recommended = "Отключите другой VPN и повторите подключение Fracture.";
    } else if (vpnState === "no_subscription") {
      blockers.push("VPN не может запуститься без сохранённой подписки.");
      recommended = "Сохраните подписку на экране «Подписки».";
    } else {
      blockers.push("VPN не подключён.");
      recommended = "Нажмите «Подключить» на экране «Подключение».";
    }
  }

  return mergePersistence(
    {
      phase,
      blockers,
      recommended,
      has_subscription,
      has_supported_profile,
      permissions_ready,
      runtime_ready,
    },
    input.onboarding,
  );
}

export function shouldAutoOpenWizard(
  readiness: OnboardingReadiness,
  persistence: OnboardingPersistence | null | undefined,
  bootstrapError?: string | null,
  options?: { timeout?: boolean },
): boolean {
  if (options?.timeout && persistence?.completed_at) return false;
  if (bootstrapError) return true;
  if (persistence?.completed_at) return false;
  if (persistence?.dismissed_at) return false;
  return readiness.phase !== "complete";
}

/**
 * Milestone for silent `completed_at` outside the wizard.
 * Unlike `phase === "complete"`, does NOT require an active connection.
 */
export function deriveOnboardingCompletionMilestone(
  readiness: Pick<OnboardingReadiness, "has_subscription" | "has_supported_profile">,
): boolean {
  return readiness.has_subscription && readiness.has_supported_profile;
}

export const ONBOARDING_BOOTSTRAP_TIMEOUT_MS = 8_000;

export function areDesktopBootstrapSourcesLoaded(flags: {
  configLoaded: boolean;
  statusLoaded: boolean;
  macosDaemonLoaded: boolean;
  onboardingLoaded: boolean;
}): boolean {
  return (
    flags.configLoaded &&
    flags.statusLoaded &&
    flags.macosDaemonLoaded &&
    flags.onboardingLoaded
  );
}

export function areMobileBootstrapSourcesLoaded(flags: {
  onboardingLoaded: boolean;
  runtimeLoaded: boolean;
  subscriptionRestoreDone: boolean;
  vpnStatusLoaded: boolean;
  permissionStatusLoaded: boolean;
}): boolean {
  return (
    flags.onboardingLoaded &&
    flags.runtimeLoaded &&
    flags.subscriptionRestoreDone &&
    flags.vpnStatusLoaded &&
    flags.permissionStatusLoaded
  );
}

/** Auto-nav / auto-complete may run when sources finished or bootstrap failed. */
export function canFinalizeOnboardingBootstrap(input: {
  allSourcesLoaded: boolean;
  bootstrapError?: string | null;
}): boolean {
  return input.allSourcesLoaded || Boolean(input.bootstrapError);
}

/** Silent complete outside wizard. Precedence: dismissed_at > milestone. */
export function shouldSilentCompleteOnboarding(input: {
  allSourcesLoaded: boolean;
  bootstrapError?: string | null;
  milestone: boolean;
  completedAt?: string | null;
  dismissedAt?: string | null;
}): boolean {
  if (!input.allSourcesLoaded || input.bootstrapError) return false;
  if (!input.milestone) return false;
  if (input.completedAt) return false;
  if (input.dismissedAt) return false;
  return true;
}

/**
 * Initial auto-open decision after bootstrap gate.
 * Recovery (`bootstrapError`) wins; then sync-suppress for milestone before
 * `completed_at` settles; else delegate to `shouldAutoOpenWizard`.
 */
export function resolveBootstrapWizardOpen(input: {
  milestone: boolean;
  dismissedAt?: string | null;
  bootstrapError?: string | null;
  timeout?: boolean;
  readiness: OnboardingReadiness;
  persistence: OnboardingPersistence | null | undefined;
}): boolean {
  if (input.timeout && input.persistence?.completed_at) return false;
  if (input.bootstrapError) return true;
  // Sync-suppress: milestone reached → do not flash wizard while completed_at writes.
  if (input.milestone && !input.dismissedAt) return false;
  return shouldAutoOpenWizard(
    input.readiness,
    input.persistence,
    input.bootstrapError,
    { timeout: input.timeout },
  );
}
