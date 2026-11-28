import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { toast } from "sonner";

import { isAppForeground, subscribeAppForeground } from "@/shared/platform/appForeground";
import { useConnectionController, useRelayFallback } from "@/features/connection";
import {
  resolveVisibleWizardScreen,
  useOnboardingMachine,
} from "@/features/onboarding";
import { useMobileRouting } from "@/features/routing";
import { useVpnPermission } from "@/platforms/mobile/useVpnPermission";
import { applyOrdered } from "@/features/connection";
import { androidConnectionPhase } from "@/shared/connection/phase";
import { ipcErrorCopy } from "@/shared/copy/errorCopy";
import * as api from "@/shared/ipc/tauri";
import { areMobileBootstrapSourcesLoaded, deriveMobileOnboarding } from "@/features/onboarding";
import { getValidatedSelectedProfile, hasValidatedProfileSelection, applyMobilePlatformGates } from "@/features/profile";
import { validatePort } from "@/shared/validation/validation";
import type {
  AndroidConfigPreview,
  AndroidPermissionStatus,
  AndroidSettingsAction,
  AndroidStoredSubscriptionView,
  AndroidVpnState,
  AndroidVpnStatus,
  MobileRuntimeView,
  MobileSetupStep,
  OnboardingPersistence,
  SubscriptionCapabilities,
} from "@/types";
import { DEFAULT_MIXED_PORT } from "@/shared/constants";

export type MobileSubscriptionSource = "url" | "body";

export type MobileScreenId =
  | "connection"
  | "subscriptions"
  | "routing"
  | "advanced"
  | "setup-wizard";

function buildSubscriptionArgs(
  subscriptionSource: MobileSubscriptionSource,
  subscriptionBody: string,
  subscriptionUrl: string,
  port: number,
): { subscriptionBody?: string; subscriptionUrl?: string; port: number } {
  if (subscriptionSource === "url") {
    return { subscriptionUrl: subscriptionUrl.trim(), port };
  }
  return { subscriptionBody: subscriptionBody.trim(), port };
}

function validateSubscriptionInput(
  subscriptionSource: MobileSubscriptionSource,
  subscriptionBody: string,
  subscriptionUrl: string,
): boolean {
  if (subscriptionSource === "url") {
    if (!subscriptionUrl.trim()) {
      toast.error("Укажите URL подписки");
      return false;
    }
    return true;
  }
  if (!subscriptionBody.trim()) {
    toast.error("Вставьте тело подписки (plain links или base64)");
    return false;
  }
  return true;
}

function applyInvokeVpnStatus(
  current: AndroidVpnStatus | null,
  incoming: AndroidVpnStatus,
): AndroidVpnStatus {
  return applyOrdered(current, incoming, (status) => status.seq);
}

/** True only when backend reports an active VPN tunnel (Milestone 4). */
export function isVpnConnected(vpnStatus: AndroidVpnStatus | null): boolean {
  return vpnStatus?.state === "connected";
}

/** Toggle enablement follows real prepare/start/stop IPC (Milestone 4). */
export function isVpnProductionReady(
  runtime: MobileRuntimeView | null,
  hasStoredSubscription: boolean,
  capabilities?: SubscriptionCapabilities | null,
  selectedProfileTag?: string | null,
): boolean {
  return (
    vpnToggleBlockReason(
      runtime,
      hasStoredSubscription,
      capabilities,
      selectedProfileTag,
    ) === null
  );
}

export function getProfileCapabilities(
  preview: AndroidConfigPreview | null,
  persisted: AndroidStoredSubscriptionView | null,
): SubscriptionCapabilities | null {
  return (
    preview?.capabilities ??
    persisted?.capabilities ??
    persisted?.preview?.capabilities ??
    null
  );
}

export function getSelectedProfileTag(
  preview: AndroidConfigPreview | null,
  persisted: AndroidStoredSubscriptionView | null,
): string | null {
  return (
    preview?.selected_profile_tag ??
    persisted?.selected_profile_tag ??
    persisted?.preview?.selected_profile_tag ??
    null
  );
}

export function getProfileSelectionNotice(
  preview: AndroidConfigPreview | null,
  persisted: AndroidStoredSubscriptionView | null,
): string | null {
  return (
    preview?.profile_selection_notice ??
    persisted?.profile_selection_notice ??
    persisted?.preview?.profile_selection_notice ??
    null
  );
}

export function vpnToggleBlockReason(
  runtime: MobileRuntimeView | null,
  hasStoredSubscription: boolean,
  capabilities?: SubscriptionCapabilities | null,
  selectedProfileTag?: string | null,
): string | null {
  if (!hasStoredSubscription) {
    return "VPN недоступен: сначала установите подписку";
  }

  if (
    capabilities != null &&
    !hasValidatedProfileSelection(capabilities, selectedProfileTag ?? null)
  ) {
    return "VPN недоступен: выберите поддерживаемый профиль";
  }

  if (runtime?.vpn_phase === "not_available") {
    return "VPN недоступен в этой сборке";
  }

  return null;
}

export function vpnStatusLabel(
  state: AndroidVpnState | null | undefined,
): string {
  switch (state) {
    case "connected":
      return "Подключено";
    case "connecting":
      return "Подключение…";
    case "reconnecting":
      return "Переподключение…";
    case "disconnecting":
      return "Отключение…";
    case "preparing":
      return "Подготовка…";
    case "disconnected":
      return "Отключено";
    case "permission_denied":
      return "Отказано";
    case "permission_required":
      return "Требуется разрешение";
    case "revoked":
      return "Отозвано";
    case "another_vpn_active":
      return "Другой VPN активен";
    case "no_subscription":
      return "Нет подписки";
    case "xray_runtime_missing":
      return "Xray недоступен";
    case "error":
      return "Ошибка";
    default:
      return "—";
  }
}

export function getConnectionToggleLabel(
  runtime: MobileRuntimeView | null,
  vpnStatus: AndroidVpnStatus | null,
): string {
  if (!runtime || runtime.vpn_phase === "not_available") return "Недоступно";
  if (vpnStatus) {
    return vpnStatusLabel(vpnStatus.state);
  }
  return "Отключено";
}

export function vpnPhaseBadgeLabel(phase: MobileRuntimeView["vpn_phase"]): string {
  switch (phase) {
    case "experimental":
      return "VPN";
    case "not_available":
      return "Недоступно";
  }
}

/** User-facing label for runtime.xray_integration (hides internal IDs). */
export function xrayIntegrationLabel(integration: string): string {
  if (integration === "gomobile_aar_preferred") {
    return "Встроенный Xray";
  }
  return integration;
}

export function isSetupIncomplete(runtime: MobileRuntimeView | null): boolean {
  const steps = runtime?.setup_steps ?? [];
  if (steps.length === 0) return true;
  return steps.some(
    (step) => step.status === "incomplete" || step.status === "unknown",
  );
}

export function useMobileApp() {
  const [screen, setScreenState] = useState<MobileScreenId>("connection");
  const [navigationExplicit, setNavigationExplicit] = useState(false);
  const onboardingDispatchRef = useRef<
    ((action: { type: "PERMISSION_RESULT"; granted: boolean }) => void) | null
  >(null);
  const vpnPermission = useVpnPermission((granted) =>
    onboardingDispatchRef.current?.({ type: "PERMISSION_RESULT", granted }),
  );
  const vpnPermissionGranted = vpnPermission.granted;
  const [runtime, setRuntime] = useState<MobileRuntimeView | null>(null);
  const [subscriptionSource, setSubscriptionSource] =
    useState<MobileSubscriptionSource>("url");
  const [subscriptionBody, setSubscriptionBody] = useState("");
  const [subscriptionUrl, setSubscriptionUrl] = useState("");
  const [port, setPort] = useState<number>(DEFAULT_MIXED_PORT);
  const [portError, setPortError] = useState<string | null>(null);
  const [preview, setPreview] = useState<AndroidConfigPreview | null>(null);
  const [persistedSubscription, setPersistedSubscription] =
    useState<AndroidStoredSubscriptionView | null>(null);
  const [restoredFromStorage, setRestoredFromStorage] = useState(false);
  const [busy, setBusy] = useState(false);
  const [permissionStatus, setPermissionStatus] =
    useState<AndroidPermissionStatus | null>(null);
  const [refreshingSetup, setRefreshingSetup] = useState(false);
  const [openingSettings, setOpeningSettings] =
    useState<AndroidSettingsAction | null>(null);
  const [vpnStatus, setVpnStatus] = useState<AndroidVpnStatus | null>(null);
  const [runtimeLoaded, setRuntimeLoaded] = useState(false);
  const [subscriptionRestoreDone, setSubscriptionRestoreDone] = useState(false);
  const [vpnStatusLoaded, setVpnStatusLoaded] = useState(false);
  const [permissionStatusLoaded, setPermissionStatusLoaded] = useState(false);
  const [onboardingLoaded, setOnboardingLoaded] = useState(false);

  const setScreen = useCallback((next: MobileScreenId) => {
    setNavigationExplicit(true);
    setScreenState(next);
  }, []);

  const hasStoredSubscription = Boolean(persistedSubscription?.stored);
  const allBootstrapSourcesLoaded = useMemo(
    () =>
      areMobileBootstrapSourcesLoaded({
        onboardingLoaded,
        runtimeLoaded,
        subscriptionRestoreDone,
        vpnStatusLoaded,
        permissionStatusLoaded,
      }),
    [
      onboardingLoaded,
      runtimeLoaded,
      subscriptionRestoreDone,
      vpnStatusLoaded,
      permissionStatusLoaded,
    ],
  );

  const capabilities = useMemo<SubscriptionCapabilities | null>(
    () => getProfileCapabilities(preview, persistedSubscription),
    [preview, persistedSubscription],
  );

  const selectedProfileTag = useMemo(
    () => getSelectedProfileTag(preview, persistedSubscription),
    [preview, persistedSubscription],
  );

  const vpnConnected = isVpnConnected(vpnStatus);
  const vpnProductionReady = isVpnProductionReady(
    runtime,
    hasStoredSubscription,
    capabilities,
    selectedProfileTag,
  );
  const setupIncomplete = isSetupIncomplete(runtime);

  const saveOnboardingOnly = useCallback(async (next: OnboardingPersistence) => {
    await api.saveMobileOnboarding(next);
  }, []);

  const persistDraftRef = useRef<(patch: Partial<OnboardingPersistence>) => void>(
    () => {},
  );
  const persistOnboardingDraft = useCallback(
    (patch: Partial<OnboardingPersistence>) => {
      persistDraftRef.current(patch);
    },
    [],
  );

  const loadVpnStatus = useCallback(async () => {
    try {
      const next = await api.getAndroidVpnStatus();
      setVpnStatus((prev) => applyInvokeVpnStatus(prev, next));
    } catch {
      // Plugin may be unavailable outside Android runtime.
      setVpnStatus(null);
    } finally {
      setVpnStatusLoaded(true);
    }
  }, []);

  const loadRuntime = useCallback(async () => {
    try {
      setRuntime(await api.getMobileRuntimeStatus());
    } catch (err) {
      toast.error(String(err));
    } finally {
      setRuntimeLoaded(true);
    }
  }, []);

  const loadPermissionStatus = useCallback(async () => {
    try {
      setPermissionStatus(await api.getAndroidPermissionStatus());
    } catch {
      setPermissionStatus(null);
    } finally {
      setPermissionStatusLoaded(true);
    }
  }, []);

  const restoreStoredSubscription = useCallback(async () => {
    try {
      const stored = await api.getStoredAndroidSubscription();
      if (!stored) {
        return;
      }
      setSubscriptionSource(stored.source_kind);
      setPort(stored.port);
      setPortError(validatePort(stored.port));
      setPreview(null);
      setPersistedSubscription(stored);
      setRestoredFromStorage(true);
    } catch {
      // Silent restore — no toast on failure or missing config.
    } finally {
      setSubscriptionRestoreDone(true);
    }
  }, []);

  useEffect(() => {
    void loadRuntime();
    void restoreStoredSubscription();
    void loadPermissionStatus();
    void loadVpnStatus();
  }, [loadRuntime, restoreStoredSubscription, loadPermissionStatus, loadVpnStatus]);

  useEffect(() => {
    let unlistenVpn: (() => void) | undefined;
    let unlistenPermissions: (() => void) | undefined;
    let cancelled = false;

    void (async () => {
      const stopVpn = await api.listenAndroidVpnStatusChanged((status) => {
        if (!cancelled) {
          setVpnStatus((prev) => applyInvokeVpnStatus(prev, status));
        }
      });
      const stopPermissions = await api.listenAndroidPermissionStatusChanged(
        (status) => {
          if (!cancelled) {
            setPermissionStatus(status);
            setPermissionStatusLoaded(true);
          }
        },
      );
      if (!cancelled) {
        unlistenVpn = stopVpn;
        unlistenPermissions = stopPermissions;
      } else {
        stopVpn();
        stopPermissions();
      }
    })();

    return () => {
      cancelled = true;
      unlistenVpn?.();
      unlistenPermissions?.();
    };
  }, []);

  useEffect(() => {
    // Re-fetch permission + VPN + setup steps when returning from Android Settings.
    // Native plugin also emits permissionStatusChanged on Activity.onResume.
    // Coalesce visibility + focus (same resume often fires both) to avoid refresh storms.
    let wasForeground = isAppForeground();
    let coalesceTimer: number | undefined;
    const refreshOnForeground = () => {
      if (coalesceTimer !== undefined) {
        window.clearTimeout(coalesceTimer);
      }
      coalesceTimer = window.setTimeout(() => {
        coalesceTimer = undefined;
        void loadPermissionStatus();
        void loadRuntime();
        void loadVpnStatus();
        if (vpnPermission.pendingUserActionRef.current) {
          void vpnPermission.recheckPassive();
        }
      }, 50);
    };
    const unsubscribe = subscribeAppForeground(() => {
      const foreground = isAppForeground();
      if (foreground && !wasForeground) {
        refreshOnForeground();
      }
      wasForeground = foreground;
    });
    const onFocus = () => {
      // Focus-only OEM paths: visibility may stay "visible" across Settings.
      if (isAppForeground()) {
        refreshOnForeground();
      }
    };
    window.addEventListener("focus", onFocus);

    return () => {
      unsubscribe();
      window.removeEventListener("focus", onFocus);
      if (coalesceTimer !== undefined) {
        window.clearTimeout(coalesceTimer);
      }
    };
  }, [loadPermissionStatus, loadRuntime, loadVpnStatus]);

  useEffect(() => {
    const shouldPoll =
      screen === "connection" || runtime?.vpn_phase === "experimental";
    if (!shouldPoll) {
      return;
    }

    const intervalId = window.setInterval(() => {
      void loadVpnStatus();
    }, 3000);

    return () => {
      window.clearInterval(intervalId);
    };
  }, [screen, runtime?.vpn_phase, loadVpnStatus]);

  const clearTransientPreview = useCallback(() => {
    setPreview(null);
  }, []);

  const clearPersistedSubscription = useCallback(() => {
    setPersistedSubscription(null);
    setRestoredFromStorage(false);
  }, []);

  const handlePortChange = useCallback(
    (next: number) => {
      setPort(next);
      setPortError(validatePort(next));
      clearTransientPreview();
      void persistOnboardingDraft({ draft_port: next });
    },
    [clearTransientPreview, persistOnboardingDraft],
  );

  const handleSubscriptionSourceChange = useCallback(
    (source: MobileSubscriptionSource) => {
      clearTransientPreview();
      setSubscriptionSource(source);
      void persistOnboardingDraft({ draft_subscription_source: source });
    },
    [clearTransientPreview, persistOnboardingDraft],
  );

  const handleSubscriptionBodyChange = useCallback(
    (body: string) => {
      clearTransientPreview();
      setSubscriptionBody(body);
      void persistOnboardingDraft({ draft_subscription_body: body });
    },
    [clearTransientPreview, persistOnboardingDraft],
  );

  const handleSubscriptionUrlChange = useCallback(
    (url: string) => {
      clearTransientPreview();
      setSubscriptionUrl(url);
      void persistOnboardingDraft({ draft_subscription_url: url });
    },
    [clearTransientPreview, persistOnboardingDraft],
  );

  const handlePreview = useCallback(async () => {
    const err = validatePort(port);
    if (err) {
      setPortError(err);
      return;
    }
    if (
      !validateSubscriptionInput(
        subscriptionSource,
        subscriptionBody,
        subscriptionUrl,
      )
    ) {
      return;
    }
    setPortError(null);
    setBusy(true);
    try {
      const result = await api.previewAndroidXrayConfig(
        buildSubscriptionArgs(
          subscriptionSource,
          subscriptionBody,
          subscriptionUrl,
          port,
        ),
      );
      setPreview(result);
      if (result.skipped_errors.length) {
        toast.warning(
          `${result.skipped_errors.length} ссылок пропущено при разборе`,
        );
      } else {
        toast.success(`Проверено профилей: ${result.profile_count}`);
      }
    } catch (e) {
      setPreview(null);
      toast.error(String(e));
    } finally {
      setBusy(false);
    }
  }, [port, subscriptionSource, subscriptionBody, subscriptionUrl]);

  const handleInstall = useCallback(
    async (preferredProfileTag?: string | null) => {
      const err = validatePort(port);
      if (err) {
        setPortError(err);
        return;
      }
      if (
        !validateSubscriptionInput(
          subscriptionSource,
          subscriptionBody,
          subscriptionUrl,
        )
      ) {
        return;
      }
      setPortError(null);
      setBusy(true);
      try {
        const result = await api.installAndroidSubscription(
          buildSubscriptionArgs(
            subscriptionSource,
            subscriptionBody,
            subscriptionUrl,
            port,
          ),
        );

        let preview = result.preview;
        const preferred = preferredProfileTag?.trim();
        if (
          preferred &&
          preferred !== preview.selected_profile_tag &&
          preview.capabilities?.profiles?.some(
            (profile) => profile.supported && profile.tag === preferred,
          )
        ) {
          preview = await api.selectAndroidProfile(preferred);
        }

        setPersistedSubscription({
          preview,
          stored: result.stored,
          source_kind: result.source_kind,
          capabilities: preview.capabilities,
          selected_profile_tag: preview.selected_profile_tag ?? null,
          profile_selection_notice: preview.profile_selection_notice ?? null,
          port,
        });
        setPreview(null);
        setRestoredFromStorage(false);
        if (preview.skipped_errors.length) {
          toast.warning(
            `${preview.skipped_errors.length} ссылок пропущено при разборе`,
          );
        } else {
          toast.success("Конфигурация проверена и сохранена (VPN не запущен)");
        }
        await loadRuntime();
        await loadVpnStatus();
      } catch (e) {
        toast.error(String(e));
      } finally {
        setBusy(false);
      }
    },
    [
      loadRuntime,
      loadVpnStatus,
      port,
      subscriptionBody,
      subscriptionSource,
      subscriptionUrl,
    ],
  );

  const installResult = useMemo(
    () =>
      persistedSubscription
        ? {
            preview: persistedSubscription.preview,
            stored: persistedSubscription.stored,
            source_kind: persistedSubscription.source_kind,
          }
        : null,
    [persistedSubscription],
  );

  const handleDeleteSubscription = useCallback(async () => {
    setBusy(true);
    try {
      await api.deleteAndroidSubscription();
      clearPersistedSubscription();
      clearTransientPreview();
      setSubscriptionBody("");
      setSubscriptionUrl("");
      setPort(DEFAULT_MIXED_PORT);
      setPortError(null);
      toast.success("Подписка удалена");
      await loadRuntime();
      await loadVpnStatus();
    } catch (e) {
      toast.error(String(e));
    } finally {
      setBusy(false);
    }
  }, [clearPersistedSubscription, clearTransientPreview, loadRuntime, loadVpnStatus]);

  const handleUpdateSubscription = useCallback(async () => {
    setBusy(true);
    try {
      const result = await api.updateAndroidSubscription();
      setPersistedSubscription((prev) =>
        prev
          ? {
              ...prev,
              preview: result.preview,
              stored: result.stored,
              source_kind: result.source_kind,
              capabilities: result.preview.capabilities,
              selected_profile_tag: result.preview.selected_profile_tag ?? null,
              profile_selection_notice:
                result.preview.profile_selection_notice ?? null,
            }
          : {
              preview: result.preview,
              stored: result.stored,
              source_kind: result.source_kind,
              capabilities: result.preview.capabilities,
              selected_profile_tag: result.preview.selected_profile_tag ?? null,
              profile_selection_notice:
                result.preview.profile_selection_notice ?? null,
              port,
            },
      );
      setPreview(null);
      setRestoredFromStorage(false);
      if (result.preview.skipped_errors.length) {
        toast.warning(
          `${result.preview.skipped_errors.length} ссылок пропущено при разборе`,
        );
      } else {
        toast.success(`Подписка обновлена: ${result.preview.profile_count} профилей`);
      }
      await loadRuntime();
      await loadVpnStatus();
    } catch (e) {
      toast.error(String(e));
    } finally {
      setBusy(false);
    }
  }, [
    loadRuntime,
    loadVpnStatus,
    port,
    subscriptionBody,
    subscriptionSource,
    subscriptionUrl,
  ]);

  const handleRefreshSetup = useCallback(async () => {
    setRefreshingSetup(true);
    try {
      await loadRuntime();
      await loadPermissionStatus();
      await loadVpnStatus();
      toast.success("Статус настройки обновлён");
    } catch (err) {
      toast.error(String(err));
    } finally {
      setRefreshingSetup(false);
    }
  }, [loadPermissionStatus, loadRuntime, loadVpnStatus]);

  const setupSteps: MobileSetupStep[] = useMemo(
    () => runtime?.setup_steps ?? [],
    [runtime?.setup_steps],
  );

  const loadOnboardingSources = useCallback(async () => {
    const persisted = await api.getMobileOnboarding();
    setOnboardingLoaded(true);
    return persisted;
  }, []);

  const reloadMobileSources = useCallback(async () => {
    await Promise.all([loadRuntime(), loadPermissionStatus(), loadVpnStatus()]);
  }, [loadPermissionStatus, loadRuntime, loadVpnStatus]);

  const deriveMobileReadiness = useCallback(
    (persisted: OnboardingPersistence) =>
      deriveMobileOnboarding({
        runtime,
        hasStoredSubscription,
        capabilities,
        selectedProfileTag,
        vpnStatus,
        setupSteps,
        onboarding: persisted,
        vpnPermissionGranted,
      }),
    [
      runtime,
      hasStoredSubscription,
      capabilities,
      selectedProfileTag,
      vpnStatus,
      setupSteps,
      vpnPermissionGranted,
    ],
  );

  const onboarding = useOnboardingMachine({
    loadSources: loadOnboardingSources,
    save: saveOnboardingOnly,
    platform: "mobile",
    sourcesReady: allBootstrapSourcesLoaded,
    deriveReadiness: deriveMobileReadiness,
    connected: vpnConnected,
    reloadSources: reloadMobileSources,
  });
  onboardingDispatchRef.current = onboarding.dispatch;

  persistDraftRef.current = onboarding.persistDraft;

  const onboardingPersistence = onboarding.state.persisted;
  const onboardingReadiness = deriveMobileReadiness(onboardingPersistence);

  useEffect(() => {
    if (!onboarding.state.hydrated || hasStoredSubscription) {
      return;
    }
    const draft = onboardingPersistence;
    if (draft.draft_subscription_source === "url" || draft.draft_subscription_source === "body") {
      setSubscriptionSource(draft.draft_subscription_source);
    }
    if (typeof draft.draft_subscription_url === "string") {
      setSubscriptionUrl(draft.draft_subscription_url);
    }
    if (typeof draft.draft_subscription_body === "string") {
      setSubscriptionBody(draft.draft_subscription_body);
    }
    if (typeof draft.draft_port === "number") {
      setPort(draft.draft_port);
      setPortError(validatePort(draft.draft_port));
    }
  }, [hasStoredSubscription, onboarding.state.hydrated, onboardingPersistence]);

  const effectiveCapabilities = useMemo(
    () =>
      applyMobilePlatformGates(
        capabilities,
        onboardingReadiness.permissions_ready,
      ),
    [capabilities, onboardingReadiness.permissions_ready],
  );

  const pendingSettingsRef = useRef(new Set<AndroidSettingsAction>());

  const handleOpenAndroidSettings = useCallback(
    async (action: AndroidSettingsAction) => {
      if (pendingSettingsRef.current.has(action)) {
        return;
      }
      pendingSettingsRef.current.add(action);
      setOpeningSettings(action);
      try {
        const result = await api.openAndroidSettings(action);
        if (
          action === "request_notifications_permission" &&
          result.opened === "none"
        ) {
          // Dialog unavailable (API < 33) or permanently denied: go to app notification settings.
          await api.openAndroidSettings("app_notifications");
        }
        toast.info("Вернитесь в приложение после изменения");
      } catch (err) {
        toast.error(String(err));
      } finally {
        pendingSettingsRef.current.delete(action);
        setOpeningSettings((current) => (current === action ? null : current));
      }
    },
    [],
  );

  const connectionPhase = androidConnectionPhase({
    vpnStatus,
    runtime,
    hasSubscription: hasStoredSubscription,
    hasValidatedProfile: hasValidatedProfileSelection(
      capabilities,
      selectedProfileTag,
    ),
  });
  const relayScope = useMemo(
    () => ({ profile: selectedProfileTag, subscription: persistedSubscription }),
    [selectedProfileTag, persistedSubscription],
  );
  const relayFallback = useRelayFallback(relayScope, connectionPhase);

  const connection = useConnectionController({
    phase: connectionPhase,
    start: async ({ isCurrent }) => {
      const attempt = relayFallback.beginAttempt();
      if (attempt == null) return;
      const blockReason = vpnToggleBlockReason(
        runtime,
        hasStoredSubscription,
        capabilities,
        selectedProfileTag,
      );
      if (blockReason) {
        toast.error(blockReason);
        return;
      }

      const state = vpnStatus?.state;
      const needsPrepare =
        !state ||
        state === "permission_required" ||
        state === "permission_denied" ||
        state === "disconnected" ||
        state === "revoked" ||
        state === "error";

      if (needsPrepare) {
        const disclosureAccepted = Boolean(
          onboardingPersistence.vpn_disclosure_accepted_at,
        );
        if (!disclosureAccepted && !onboardingReadiness.permissions_ready) {
          toast.error(
            "Подтвердите раскрытие VPN в мастере настройки перед подключением",
          );
          return;
        }
        const prepare = await vpnPermission.requestFromUserTap();
        if (!isCurrent()) {
          return;
        }
        if (!prepare.granted) {
          toast.error("Разрешение VPN не предоставлено");
          void loadVpnStatus();
          return;
        }
      }

      try {
        const status = await api.startAndroidVpn(attempt.allowRelayFallback);
        if (!isCurrent()) return;
        // The reply is the pre-START status (the service writes CONNECTING later):
        // only non-terminal states are applied; errors arrive via push/poll.
        if (
          status.state === "connecting" ||
          status.state === "reconnecting" ||
          status.state === "connected"
        ) {
          setVpnStatus((prev) => applyInvokeVpnStatus(prev, status));
        }
      } catch (err) {
        if (isCurrent()) relayFallback.reportFailure(attempt, err);
        throw err;
      }
    },
    stop: async () => {
      relayFallback.dismiss();
      const stopped = await api.stopAndroidVpn();
      setVpnStatus((prev) => applyInvokeVpnStatus(prev, stopped));
    },
    onError: (err) => {
      toast.error(ipcErrorCopy(err));
      void loadVpnStatus();
    },
  });

  // Routing edits that need a restart go through the connection controller.
  const routing = useMobileRouting({
    reconnect: connection.restart,
    active:
      connectionPhase === "connected" ||
      connectionPhase === "connecting" ||
      connectionPhase === "reconnecting",
  });

  const navigateTo = useCallback((next: MobileScreenId) => {
    setNavigationExplicit(true);
    if (next === "setup-wizard") {
      onboarding.reopen();
    }
    setScreenState(next);
  }, [onboarding.reopen]);

  const profileSelectionNotice = useMemo(
    () => getProfileSelectionNotice(preview, persistedSubscription),
    [preview, persistedSubscription],
  );

  const selectedProfile = useMemo(
    () => getValidatedSelectedProfile(capabilities, selectedProfileTag),
    [capabilities, selectedProfileTag],
  );

  const profileGateReason = useMemo(
    () =>
      profileSelectionNotice ??
      vpnToggleBlockReason(
        runtime,
        hasStoredSubscription,
        capabilities,
        selectedProfileTag,
      ) ??
      null,
    [profileSelectionNotice, runtime, hasStoredSubscription, capabilities, selectedProfileTag],
  );

  const acceptVpnDisclosure = useCallback(async () => {
    if (onboardingPersistence.vpn_disclosure_accepted_at) {
      return;
    }
    persistOnboardingDraft({
      vpn_disclosure_accepted_at: new Date().toISOString(),
    });
  }, [onboardingPersistence.vpn_disclosure_accepted_at, persistOnboardingDraft]);

  const selectProfile = useCallback(
    async (tag: string) => {
      setBusy(true);
      try {
        const preview = await api.selectAndroidProfile(tag);
        setPersistedSubscription((prev) =>
          prev
            ? {
                ...prev,
                preview,
                capabilities: preview.capabilities,
                selected_profile_tag:
                  preview.selected_profile_tag ?? tag,
                profile_selection_notice:
                  preview.profile_selection_notice ?? null,
              }
            : null,
        );
        toast.success("Профиль выбран");
        await loadVpnStatus();
      } catch (e) {
        toast.error(String(e));
      } finally {
        setBusy(false);
      }
    },
    [loadVpnStatus],
  );

  const visibleScreen = resolveVisibleWizardScreen(
    screen,
    onboarding.state.wizardOpen,
    "setup-wizard",
    navigationExplicit,
  );

  /** Explicit user tap only: launches the system VPN consent dialog. */
  const requestVpnPermission = useCallback(async () => {
    const result = await vpnPermission.requestFromUserTap();
    onboarding.dispatch({ type: "PERMISSION_RESULT", granted: result.granted });
    return result;
  }, [onboarding.dispatch, vpnPermission.requestFromUserTap]);

  return {
    screen: visibleScreen,
    setScreen,
    navigateTo,
    runtime,
    loadRuntime,
    subscriptionSource,
    subscriptionBody,
    subscriptionUrl,
    port,
    portError,
    preview,
    persistedSubscription,
    installResult,
    restoredFromStorage,
    hasStoredSubscription,
    busy,
    connectionBusy: connection.connectionBusy,
    connectionPhase: connection.displayPhase,
    connectionPolicy: {
      ...connection.policy,
      disabled: connection.policy.disabled ||
        (connection.policy.intent === "start" && relayFallback.saving),
    },
    permissionStatus,
    refreshingSetup,
    openingSettings,
    vpnStatus,
    vpnConnected,
    vpnProductionReady,
    setupIncomplete,
    setupSteps,
    capabilities,
    effectiveCapabilities,
    selectedProfileTag,
    selectedProfile,
    profileSelectionNotice,
    profileGateReason,
    selectProfile,
    handlePortChange,
    handleSubscriptionSourceChange,
    handleSubscriptionBodyChange,
    handleSubscriptionUrlChange,
    handlePreview,
    handleInstall,
    handleDeleteSubscription,
    handleUpdateSubscription,
    handleRefreshSetup,
    handleOpenAndroidSettings,
    handleConnectionToggle: connection.toggle,
    relayFallback: {
      ...relayFallback,
      disabled: connection.connectionBusy || connection.policy.intent === "stop",
      showOffer: !connection.connectionBusy && !connection.policy.disabled &&
        connection.policy.intent === "start" && relayFallback.showOffer,
      retry: () => relayFallback.retry(connection.startIfIdle),
    },
    routing,
    onboardingReadiness,
    onboardingPersistence,
    onboardingViewStep: onboarding.state.viewStep,
    onboardingBootstrap: onboarding.state.bootstrap,
    onboardingCanAdvance: onboarding.canAdvance,
    onboardingNext: onboarding.next,
    onboardingBack: onboarding.back,
    onboardingGoto: onboarding.goto,
    onboardingClose: onboarding.close,
    requestVpnPermission,
    bootstrapError: onboarding.bootstrapError,
    dismissOnboarding: onboarding.dismiss,
    completeOnboarding: onboarding.complete,
    setOnboardingWizardStep: onboarding.goto,
    acceptVpnDisclosure,
    persistOnboardingDraft,
    shouldShowOnboardingWizard: onboarding.shouldShowOnboardingWizard,
    retryOnboardingBootstrap: onboarding.retry,
  };
}

export type UseMobileAppReturn = ReturnType<typeof useMobileApp>;
