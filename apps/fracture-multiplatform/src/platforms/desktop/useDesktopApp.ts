import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { toast } from "sonner";

import { validateRulesList } from "@/features/routing";
import { resetLogStream } from "@/features/telemetry";
import { resetMetricsStream } from "@/features/telemetry";
import { draftsFromConfig } from "@/platforms/desktop/draftsFromConfig";
import { useConfigWriteQueue } from "@/features/settings";
import { isConnectionActivePhase } from "@/shared/connection/phase";
import { useConnectionController, useRelayFallback } from "@/features/connection";
import {
  resolveVisibleWizardScreen,
  useOnboardingMachine,
} from "@/features/onboarding";
import { applyOrderedStatus } from "@/features/connection";
import {
  desktopConnectionPhase,
  type ConnectionPhase,
} from "@/shared/connection/phase";
import { ipcErrorCopy } from "@/shared/copy/errorCopy";
import {
  connectedToast,
  connectErrorMessage,
  unsupportedModeNotice,
} from "@/platforms/desktop/state/connectNotices";
import { areDesktopBootstrapSourcesLoaded, deriveDesktopOnboarding } from "@/features/onboarding";
import * as api from "@/shared/ipc/tauri";
import { featureAvailability, getTuningPresetStates, hasValidatedProfileSelection } from "@/features/profile";
import {
  DEFAULT_TUNNEL_SETTINGS,
  formatDate,
  hasTunnelSettingsErrors,
  isMacOS,
  isWindows,
  parseServicesText,
  PHASE_LABELS,
  phaseProgress,
  servicesToText,
  validatePort,
  validateTunnelSettings,
} from "@/shared/validation/validation";
import type {
  AppConfig,
  ApplySummary,
  BypassEntry,
  ConnectionMode,
  MacosDaemonRegistrationView,
  BuildInfo,
  MacosServiceFreshnessView,
  NetworkDraft,
  OnboardingPersistence,
  StatusView,
  SubscriptionCapabilities,
  SubscriptionDraft,
  SubscriptionProgress,
  SubscriptionProgressPhase,
  TransportTuningConfig,
  TunnelSettings,
  TransportPathMetrics,
  WhitelistEntry,
} from "@/types";
import { DEFAULT_MIXED_PORT } from "@/shared/constants";

export type DesktopScreenId =
  | "connection"
  | "subscriptions"
  | "routing"
  | "advanced"
  | "setup-wizard"
  | "service-setup"
  | "permissions"
  | "whats-new";

export type DesktopPlatform = "macos" | "windows" | "other";

function clone<T>(value: T): T {
  return JSON.parse(JSON.stringify(value)) as T;
}

export function statusBadgeVariant(label: StatusView["label"]) {
  switch (label) {
    case "connected":
      return "success" as const;
    case "error":
      return "destructive" as const;
    default:
      return "secondary" as const;
  }
}

export function statusLabelText(label: StatusView["label"]) {
  switch (label) {
    case "connected":
      return "Подключено";
    case "error":
      return "Ошибка";
    default:
      return "Отключено";
  }
}

export function formatMacosDaemonStatus(status: string) {
  const labels: Record<string, string> = {
    not_registered: "Не зарегистрирован",
    enabled: "Включён",
    requires_approval: "Требуется подтверждение",
    not_found: "Не найден в bundle",
    unsupported_os: "ОС не поддерживается",
    unknown: "Неизвестно",
  };
  return labels[status] ?? status;
}

export function readSubscriptionSource(draft: SubscriptionDraft) {
  if (draft.sourceType === "local_file") {
    const path = draft.localFile.trim();
    return path ? { type: "local_file" as const, path } : null;
  }
  const url = draft.url.trim();
  return url ? { type: "url" as const, url } : null;
}

export function currentPlatform(): DesktopPlatform {
  if (isMacOS()) return "macos";
  if (isWindows()) return "windows";
  return "other";
}

export function useDesktopApp() {
  const [activeScreen, setActiveScreenState] = useState<DesktopScreenId>("connection");
  const [navigationExplicit, setNavigationExplicit] = useState(false);
  const [status, setStatus] = useState<StatusView | null>(null);
  const [statusError, setStatusError] = useState<string | null>(null);
  const [connectError, setConnectError] = useState<string | null>(null);
  const [bootstrapError, setBootstrapError] = useState<string | null>(null);
  const [baselineConfig, setBaselineConfig] = useState<AppConfig | null>(null);
  const [networkDraft, setNetworkDraft] = useState<NetworkDraft>({
    local_port: DEFAULT_MIXED_PORT,
    managed_network_services: ["Wi-Fi"],
    manage_winhttp: false,
  });
  const [subscriptionDraft, setSubscriptionDraft] = useState<SubscriptionDraft>({
    sourceType: "url",
    url: "",
    localFile: "",
  });
  const [whitelist, setWhitelist] = useState<WhitelistEntry[]>([]);
  const [bypass, setBypass] = useState<BypassEntry[]>([]);
  const [baselineWhitelist, setBaselineWhitelist] = useState<WhitelistEntry[]>([]);
  const [baselineBypass, setBaselineBypass] = useState<BypassEntry[]>([]);
  const [portError, setPortError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [subscriptionProgress, setSubscriptionProgress] =
    useState<SubscriptionProgress | null>(null);
  const subscriptionProgressTimeout = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const [applyOpen, setApplyOpen] = useState(false);
  const [applySummary, setApplySummary] = useState<ApplySummary | null>(null);
  const [macosDaemon, setMacosDaemon] = useState<MacosDaemonRegistrationView | null>(null);
  const [appBuild, setAppBuild] = useState<BuildInfo | null>(null);
  const [macosServiceFreshness, setMacosServiceFreshness] =
    useState<MacosServiceFreshnessView | null>(null);
  const [serviceError, setServiceError] = useState<string | null>(null);
  const [tuningDraft, setTuningDraft] = useState<TransportTuningConfig>({
    profile: "off",
    custom_overlay: null,
  });
  const [tunnelDraft, setTunnelDraft] = useState<TunnelSettings>(
    () => clone(DEFAULT_TUNNEL_SETTINGS),
  );
  const [pendingConnectionMode, setPendingConnectionMode] =
    useState<ConnectionMode | null>(null);
  const [modeSwitching, setModeSwitching] = useState(false);
  const baselineRef = useRef<AppConfig | null>(null);
  const configQueue = useConfigWriteQueue({
    saveConfig: api.saveConfig,
    getBaseline: () => baselineRef.current,
    setBaseline: (config) => {
      baselineRef.current = config;
      setBaselineConfig(clone(config));
    },
  });
  const onboardingPersistRef = useRef<OnboardingPersistence>({});
  const [configLoaded, setConfigLoaded] = useState(false);
  const [onboardingLoaded, setOnboardingLoaded] = useState(false);
  const [statusLoaded, setStatusLoaded] = useState(false);
  const [macosDaemonLoaded, setMacosDaemonLoaded] = useState(
    () => currentPlatform() !== "macos",
  );

  const platform = useMemo(() => currentPlatform(), []);
  const setActiveScreen = useCallback((screen: DesktopScreenId) => {
    setNavigationExplicit(true);
    setActiveScreenState(screen);
  }, []);
  const allBootstrapSourcesLoaded = useMemo(
    () =>
      areDesktopBootstrapSourcesLoaded({
        configLoaded,
        statusLoaded,
        macosDaemonLoaded,
        onboardingLoaded,
      }),
    [configLoaded, statusLoaded, macosDaemonLoaded, onboardingLoaded],
  );

  const bypassPreview = useMemo(() => {
    const enabled = bypass
      .filter((e) => e.enabled && e.value.trim())
      .map((e) => e.value.trim());
    return enabled.length ? enabled.join("\n") : "—";
  }, [bypass]);

  const refreshStatus = useCallback(async (): Promise<boolean> => {
    try {
      const view = await api.getStatus();
      setStatus((prev) => applyOrderedStatus(prev, view));
      setStatusError(null);
      return true;
    } catch (err) {
      setStatus(null);
      setStatusError(ipcErrorCopy(err));
      return false;
    } finally {
      setStatusLoaded(true);
    }
  }, []);

  useEffect(() => {
    let cancelled = false;
    void api.getAppBuild().then((build) => {
      if (!cancelled) setAppBuild(build);
    });
    return () => {
      cancelled = true;
    };
  }, []);

  const refreshMacosDaemon = useCallback(async () => {
    if (!isMacOS()) {
      setMacosDaemonLoaded(true);
      return;
    }
    try {
      const [daemon, freshness] = await Promise.all([
        api.getMacosDaemonStatus(),
        api.getMacosServiceFreshness(),
      ]);
      setMacosDaemon(daemon);
      setMacosServiceFreshness(freshness);
    } catch (err) {
      toast.error(String(err));
    } finally {
      setMacosDaemonLoaded(true);
    }
  }, []);

  const loadInitial = useCallback(
    async (mutate?: () => Promise<unknown>) => {
      try {
        const rulesPromise = api.getRules();
        // Observed here so an early rejection is never unhandled; awaited below.
        rulesPromise.catch(() => undefined);
        const onLoaded = (config: AppConfig) => {
          const d = draftsFromConfig(config);
          setNetworkDraft(d.network);
          setSubscriptionDraft(d.subscription);
          setTuningDraft(d.tuning);
          setTunnelDraft(d.tunnel);
          setOnboardingLoaded(true);
        };
        const config = mutate
          ? (await configQueue.runExclusive(mutate, api.getConfig, onLoaded)).config
          : await configQueue.resetBaseline(api.getConfig, onLoaded);
        if (config) {
          const rules = await rulesPromise;
          setWhitelist(clone(rules.whitelist));
          setBypass(clone(rules.bypass));
          setBaselineWhitelist(clone(rules.whitelist));
          setBaselineBypass(clone(rules.bypass));
        }
      } finally {
        setConfigLoaded(true);
      }
    },
    [configQueue],
  );

  const retryBootstrapSources = useCallback(async () => {
    await loadInitial();
    await refreshMacosDaemon();
    const ok = await refreshStatus();
    if (!ok) throw new Error("Не удалось получить состояние службы Fracture.");
    setBootstrapError(null);
    toast.success("Служба Fracture доступна");
  }, [loadInitial, refreshMacosDaemon, refreshStatus]);

  const registerMacosDaemon = useCallback(async () => {
    setBusy(true);
    setServiceError(null);
    try {
      const view = await api.registerMacosDaemon();
      setMacosDaemon(view);
      toast.info(view.message);
      if (view.status === "requires_approval") {
        toast.info("Подтвердите Fracture в Login Items, затем повторите подключение");
      }
      if (view.status === "enabled") {
        await retryBootstrapSources();
      }
    } catch (err) {
      const message = String(err);
      setServiceError(message);
      setBootstrapError(message);
      toast.error(message);
    } finally {
      setBusy(false);
    }
  }, [retryBootstrapSources]);

  const installUnsignedMacosDaemon = useCallback(async () => {
    setBusy(true);
    setServiceError(null);
    try {
      const view = await api.installUnsignedMacosDaemon();
      setMacosDaemon(view);
      toast.success("Служба Fracture установлена.");
      await retryBootstrapSources();
    } catch (err) {
      const message = String(err);
      setServiceError(message);
      setBootstrapError(message);
      toast.error(message);
    } finally {
      setBusy(false);
    }
  }, [retryBootstrapSources]);

  const upgradeMacosService = useCallback(async () => {
    setBusy(true);
    setServiceError(null);
    try {
      const reconnected = await api.upgradeMacosService();
      toast.success(reconnected ? "Служба обновлена. Подключение восстановлено." : "Служба обновлена.");
    } catch (error) {
      const message = ipcErrorCopy(error);
      setServiceError(message);
      toast.error(message);
    } finally {
      await Promise.all([refreshMacosDaemon(), refreshStatus()]);
      setBusy(false);
    }
  }, [refreshMacosDaemon, refreshStatus]);

  const openMacosLoginItems = useCallback(async () => {
    await api.openMacosSettings("login_items");
  }, []);

  const openWindowsServices = useCallback(async () => {
    await api.openWindowsServices();
  }, []);

  const openLogs = useCallback(async () => {
    await api.openLogs();
  }, []);

  const reconcileTelemetryRuntime = useCallback(async () => {
    if (!isMacOS()) return;
    try {
      const [metrics, statusView] = await Promise.all([
        api.getMetrics(),
        api.getStatus(),
      ]);
      if (!statusView?.snapshot?.engine?.listening) return;
      const needsRegeneration =
        metrics.source === "unavailable" &&
        metrics.ping_ms == null &&
        metrics.rx_bps == null &&
        metrics.tx_bps == null;
      if (!needsRegeneration) return;
      await loadInitial(() => api.updateSubscription());
      await refreshMacosDaemon();
      await refreshStatus();
      toast.info("Конфиг Xray обновлён для телеметрии");
    } catch {
      // Best-effort heal; manual subscription update remains available.
    }
  }, [loadInitial, refreshMacosDaemon, refreshStatus]);

  useEffect(() => {
    if (!api.isTauriRuntime() && !__MOCK_IPC__) {
      toast.error("Откройте через приложение Fracture в трее", { duration: Infinity });
      return;
    }

    let cancelled = false;
    let unlisten: (() => void) | null = null;

    void (async () => {
      try {
        await loadInitial();
        await refreshMacosDaemon();
        if (!(await refreshStatus())) {
          setBootstrapError("Не удалось получить состояние службы Fracture.");
        } else {
          await reconcileTelemetryRuntime();
        }
      } catch (err) {
        const message = String(err);
        setBootstrapError(message);
        setStatusError(message);
        toast.error("Служба Fracture недоступна. Открыт мастер настройки.");
        await refreshMacosDaemon();
      }

      if (cancelled) return;

      unlisten = await api.listenStatusUpdated((view) => {
        setStatus((prev) => applyOrderedStatus(prev, view));
      });
    })();

    const onWake = () => {
      void refreshStatus();
    };
    const onVisibility = () => {
      if (document.visibilityState === "visible") {
        onWake();
      }
    };
    window.addEventListener("focus", onWake);
    document.addEventListener("visibilitychange", onVisibility);

    return () => {
      cancelled = true;
      unlisten?.();
      window.removeEventListener("focus", onWake);
      document.removeEventListener("visibilitychange", onVisibility);
    };
  }, [loadInitial, refreshMacosDaemon, refreshStatus, reconcileTelemetryRuntime]);

  // Separate wake recovery — do not fold into bootstrap/onboarding effects (M1).
  useEffect(() => {
    let cancelled = false;
    let unlisten: (() => void) | null = null;
    let reloadTimer: ReturnType<typeof setTimeout> | null = null;
    let rafId: number | null = null;

    void (async () => {
      try {
        unlisten = await api.listenSystemDidWake(() => {
          void (async () => {
            let recoveryOk = true;
            try {
              const statusOk = await refreshStatus();
              if (!statusOk) {
                recoveryOk = false;
              }
            } catch {
              recoveryOk = false;
            }
            resetLogStream();
            resetMetricsStream();
            try {
              await loadInitial();
            } catch {
              recoveryOk = false;
            }

            let painted = false;
            if (rafId != null) {
              cancelAnimationFrame(rafId);
            }
            rafId = requestAnimationFrame(() => {
              painted = true;
            });

            if (reloadTimer != null) {
              window.clearTimeout(reloadTimer);
            }
            reloadTimer = window.setTimeout(() => {
              if (cancelled) {
                return;
              }
              // Healthy paths: rAF painted, or soft recovery succeeded
              // (typically with visibilityState === "visible"). rAF throttle
              // alone must not trigger a hard reload.
              if (painted || recoveryOk) {
                return;
              }
              // Last resort: still no paint AND recovery failed/uncertain.
              if (!api.isTauriRuntime()) {
                return;
              }
              window.location.reload();
            }, 2_000);
          })();
        });
      } catch {
        // Event bridge unavailable outside desktop runtime.
      }
    })();

    return () => {
      cancelled = true;
      unlisten?.();
      if (reloadTimer != null) {
        window.clearTimeout(reloadTimer);
      }
      if (rafId != null) {
        cancelAnimationFrame(rafId);
      }
    };
  }, [loadInitial, refreshStatus]);

  const buildConfigPayload = useCallback(
    (
      latest: AppConfig | null,
      includeRules = false,
      useBaselineRules = false,
    ): AppConfig => {
      const base = latest ?? {
        local_port: DEFAULT_MIXED_PORT,
        subscription_metadata: {
          profile_count: 0,
        },
        managed_network_services: ["Wi-Fi"],
        manage_winhttp: false,
        whitelist: [],
        bypass: [],
      };

      // Only install/update commands may change the source; never send the draft.
      const subscriptionSource = base.subscription_source
        ? clone(base.subscription_source)
        : undefined;

      return {
        ...base,
        local_port: networkDraft.local_port,
        subscription_source: subscriptionSource,
        managed_network_services: networkDraft.managed_network_services,
        manage_winhttp: networkDraft.manage_winhttp,
        transport_tuning: clone(tuningDraft),
        onboarding: clone(base.onboarding ?? onboardingPersistRef.current),
        whitelist: useBaselineRules
          ? clone(baselineWhitelist)
          : includeRules
            ? clone(whitelist)
            : clone(baselineWhitelist),
        bypass: useBaselineRules
          ? clone(baselineBypass)
          : includeRules
            ? clone(bypass)
            : clone(baselineBypass),
      };
    },
    [
      baselineBypass,
      baselineWhitelist,
      bypass,
      networkDraft,
      tuningDraft,
      whitelist,
    ],
  );

  const saveOnboardingOnly = useCallback(
    (next: OnboardingPersistence) => configQueue.writeOnboarding(next),
    [configQueue],
  );

  const handleSaveTuning = useCallback(async (tuning = tuningDraft) => {
    const capabilities = baselineConfig?.subscription_metadata?.capabilities ?? null;
    const selectedPreset = getTuningPresetStates(capabilities).find(
      (preset) => preset.value === tuning.profile,
    );
    if (selectedPreset && !selectedPreset.available) {
      toast.error(
        selectedPreset.reason ??
          "Выбранный пресет транспортной настройки сейчас недоступен",
      );
      return;
    }

    setBusy(true);
    try {
      const written = await configQueue.writeConfig((latest) =>
        ({ ...buildConfigPayload(latest, false, true), transport_tuning: clone(tuning) }),
      );
      // A reload queued ahead of this save may have reset the draft; show what was saved.
      setTuningDraft(clone(written.transport_tuning ?? { profile: "off", custom_overlay: null }));
      toast.success(
        "Транспортная настройка сохранена; конфиг Xray перегенерирован при установленной подписке",
      );
      await refreshStatus();
    } catch (err) {
      toast.error(String(err));
    } finally {
      setBusy(false);
    }
  }, [baselineConfig?.subscription_metadata?.capabilities, buildConfigPayload, configQueue, refreshStatus, tuningDraft]);

  const tunnelErrors = useMemo(() => validateTunnelSettings(tunnelDraft), [tunnelDraft]);

  const handleSaveTunnel = useCallback(async () => {
    if (hasTunnelSettingsErrors(validateTunnelSettings(tunnelDraft))) {
      toast.error("Исправьте ошибки в настройках туннеля");
      return;
    }
    setBusy(true);
    try {
      const written = await configQueue.writeConfig((latest) => ({
        ...buildConfigPayload(latest, false, true),
        tunnel: clone(tunnelDraft),
      }));
      setTunnelDraft(clone(written.tunnel ?? DEFAULT_TUNNEL_SETTINGS));
      toast.success("Настройки туннеля сохранены");
      await refreshStatus();
    } catch (err) {
      toast.error(ipcErrorCopy(err));
    } finally {
      setBusy(false);
    }
  }, [buildConfigPayload, configQueue, refreshStatus, tunnelDraft]);

  const handleSaveNetwork = useCallback(async () => {
    const portErr = validatePort(networkDraft.local_port);
    if (portErr) {
      setPortError(portErr);
      return;
    }
    setPortError(null);
    setBusy(true);
    try {
      await configQueue.writeConfig((latest) => buildConfigPayload(latest, false, true));
      toast.success("Настройки сохранены");
      await refreshStatus();
    } catch (err) {
      toast.error(String(err));
    } finally {
      setBusy(false);
    }
  }, [buildConfigPayload, configQueue, networkDraft.local_port, refreshStatus]);

  const handleApplyClick = useCallback(async () => {
    const portErr = validatePort(networkDraft.local_port);
    if (portErr) {
      setPortError(portErr);
      return;
    }
    if (!validateRulesList(whitelist, bypass)) return;

    setBusy(true);
    try {
      const summary = await api.computeApplySummary(
        { whitelist: baselineWhitelist, bypass: baselineBypass },
        { whitelist, bypass },
      );
      setApplySummary(summary);
      setApplyOpen(true);
    } catch (err) {
      toast.error(String(err));
    } finally {
      setBusy(false);
    }
  }, [baselineBypass, baselineWhitelist, bypass, networkDraft.local_port, whitelist]);

  const handleApplyConfirm = useCallback(async () => {
    setApplyOpen(false);
    setBusy(true);
    try {
      await configQueue.writeConfig(
        (latest) => buildConfigPayload(latest, true),
        () => api.saveRules(clone(whitelist), clone(bypass)),
      );
      setBaselineWhitelist(clone(whitelist));
      setBaselineBypass(clone(bypass));
      toast.success("Конфигурация и правила применены");
      await refreshStatus();
    } catch (err) {
      toast.error(String(err));
    } finally {
      setBusy(false);
    }
  }, [buildConfigPayload, bypass, configQueue, refreshStatus, whitelist]);

  useEffect(() => () => clearTimeout(subscriptionProgressTimeout.current), []);

  const runSubscriptionOp = useCallback(
    async (op: () => Promise<{ phases: SubscriptionProgress[] }>) => {
      clearTimeout(subscriptionProgressTimeout.current);
      setBusy(true);
      setSubscriptionProgress({ phase: "downloading", message: "Запуск…" });
      let unlisten: (() => void) | undefined;
      try {
        unlisten = await api.listenSubscriptionProgress(setSubscriptionProgress).catch((error: unknown) => {
          console.warn("[fracture] subscription progress listener failed", error);
          return undefined;
        });
        let result: { phases: SubscriptionProgress[] } | undefined;
        await loadInitial(async () => {
          result = await op();
        });
        const phases = result?.phases ?? [];
        const last = phases[phases.length - 1];
        if (last?.phase === "error") {
          setSubscriptionProgress(last);
          toast.error(last.message ?? "Операция с подпиской не удалась");
        } else {
          setSubscriptionProgress({ phase: "done", message: "Завершено" });
          toast.success("Подписка успешно обновлена");
        }
        await refreshStatus();
        return last?.phase !== "error";
      } catch (err) {
        setSubscriptionProgress({ phase: "error", message: String(err) });
        toast.error(String(err));
        return false;
      } finally {
        unlisten?.();
        setBusy(false);
        subscriptionProgressTimeout.current = setTimeout(() => setSubscriptionProgress(null), 4000);
      }
    },
    [loadInitial, refreshStatus],
  );

  const handleInstallSubscription = useCallback(async (draft = subscriptionDraft) => {
    const src = readSubscriptionSource(draft);
    if (!src) {
      toast.error("Укажите URL подписки или путь к локальному файлу");
      return false;
    }
    return runSubscriptionOp(() =>
      api.installSubscription({
        url: src.type === "url" ? src.url : null,
        localFile: src.type === "local_file" ? src.path : null,
      }),
    );
  }, [runSubscriptionOp, subscriptionDraft]);

  const handleUpdateSubscription = useCallback(() => {
    void runSubscriptionOp(() => api.updateSubscription());
  }, [runSubscriptionOp]);

  const handleDeleteSubscription = useCallback(async () => {
    setBusy(true);
    try {
      await loadInitial(() => api.deleteSubscription());
      toast.success("Подписка удалена");
      await refreshStatus();
    } catch (err) {
      toast.error(String(err));
    } finally {
      setBusy(false);
    }
  }, [loadInitial, refreshStatus]);

  const selectProfile = useCallback(
    async (tag: string) => {
      setBusy(true);
      try {
        await loadInitial(() => api.selectProfile(tag));
        await refreshStatus();
        toast.success("Профиль выбран");
      } catch (err) {
        toast.error(String(err));
      } finally {
        setBusy(false);
      }
    },
    [loadInitial, refreshStatus],
  );

  const handleUnregisterMacosDaemon = useCallback(async () => {
    try {
      await api.unregisterMacosDaemon();
      toast.success("Фоновая служба снята с регистрации");
      await refreshMacosDaemon();
      await refreshStatus();
    } catch (err) {
      toast.error(String(err));
    }
  }, [refreshMacosDaemon, refreshStatus]);

  const snapshot = status?.snapshot;
  const meta =
    snapshot?.service.subscription ??
    baselineConfig?.subscription_metadata ??
    null;

  const hasInstalledSubscription = useMemo(() => {
    return (
      (meta?.profile_count ?? 0) > 0 ||
      baselineConfig?.subscription_source != null
    );
  }, [baselineConfig?.subscription_source, meta?.profile_count]);

  const capabilities = useMemo<SubscriptionCapabilities | null>(
    () => baselineConfig?.subscription_metadata?.capabilities ?? null,
    [baselineConfig?.subscription_metadata?.capabilities],
  );

  const selectedProfileTagForPhase = baselineConfig?.selected_profile_tag ?? null;
  const connectionMode: ConnectionMode = baselineConfig?.connection_mode ?? "proxy";
  const connectionPhase: ConnectionPhase = desktopConnectionPhase({
    status,
    hasSubscription: hasInstalledSubscription,
    hasValidatedProfile: hasValidatedProfileSelection(
      capabilities,
      selectedProfileTagForPhase,
    ),
  });
  const relayScope = useMemo(
    () => ({
      mode: connectionMode,
      profile: selectedProfileTagForPhase,
      revision: meta?.last_update,
      modeSwitching,
      pendingConnectionMode,
    }),
    [connectionMode, selectedProfileTagForPhase, meta?.last_update, modeSwitching, pendingConnectionMode],
  );
  const relayFallback = useRelayFallback(relayScope, connectionPhase);
  const [pathPreference, setPathPreference] = useState<{ scope: string; id: string } | null>(null);
  const pendingPath = useRef<string | null>(null);
  const pathScope = JSON.stringify([connectionMode, selectedProfileTagForPhase, meta?.last_update]);
  const preferredPathId = pathPreference?.scope === pathScope ? pathPreference.id : null;
  const proxyEnabled = Boolean(snapshot?.proxy.enabled);
  const connection = useConnectionController({
    phase: connectionPhase,
    proxyEnabled,
    start: async ({ isCurrent }) => {
      const attempt = relayFallback.beginAttempt();
      if (attempt == null) return;
      if (!hasValidatedProfileSelection(capabilities, selectedProfileTagForPhase)) {
        toast.error("Выберите поддерживаемый профиль перед подключением");
        return;
      }
      setConnectError(null);
      const path = connectionMode === "proxy" ? pendingPath.current ?? preferredPathId : null;
      try {
        if (path !== null) {
          await api.connect(path !== "direct", path === "direct" ? null : path);
        } else {
          await api.connect(connectionMode === "proxy" && attempt.allowRelayFallback);
        }
      } catch (err) {
        if (isCurrent()) {
          if (connectionMode === "proxy" && path === null) relayFallback.reportFailure(attempt, err);
          const mode = baselineRef.current?.connection_mode ?? "proxy";
          setConnectError(connectErrorMessage(err, mode));
        }
        throw err;
      }
      if (!isCurrent()) {
        return;
      }
      // The effective mode comes from the post-connect status, not the stale baseline.
      let effectiveMode = baselineRef.current?.connection_mode ?? "proxy";
      try {
        const view = await api.getStatus();
        setStatus((prev) => applyOrderedStatus(prev, view));
        effectiveMode = view.snapshot.mode ?? effectiveMode;
      } catch (err) {
        console.warn("[fracture] post-connect status failed", err);
      }
      toast.success(connectedToast(effectiveMode));
      await refreshStatus();
    },
    stop: async () => {
      relayFallback.dismiss();
      await api.disconnect();
      toast.success("Подключение отключено");
      await refreshStatus();
    },
    onError: (err) => {
      toast.error(connectErrorMessage(err, baselineRef.current?.connection_mode ?? "proxy"));
      void refreshStatus();
    },
  });

  const supportedModes = snapshot?.supported_modes ?? null;
  const modeNotice = useMemo(
    () => unsupportedModeNotice(supportedModes, connectionMode),
    [supportedModes, connectionMode],
  );
  const connectionActive = isConnectionActivePhase(connection.displayPhase);
  const connectionDisconnecting = connection.displayPhase === "disconnecting";

  async function selectTransportPath(path: TransportPathMetrics) {
    if (
      pendingPath.current !== null || busy || connection.connectionBusy || modeSwitching || relayFallback.saving ||
      pendingConnectionMode || modeNotice || connection.policy.disabled ||
      path.availability === "unsupported_on_platform" || path.availability === "not_configured" ||
      (connectionMode !== "proxy" && path.kind !== "direct") ||
      !hasValidatedProfileSelection(capabilities, selectedProfileTagForPhase)
    ) return;

    pendingPath.current = path.id;
    setPathPreference({ scope: pathScope, id: path.id });
    try {
      if (connection.policy.intent === "stop") await connection.restart();
      else await connection.startIfIdle();
    } finally {
      pendingPath.current = null;
    }
  }

  const applyConnectionMode = useCallback(
    async (mode: ConnectionMode, reconnect: boolean) => {
      setModeSwitching(true);
      try {
        await configQueue.writeConfig((latest) => ({
          ...buildConfigPayload(latest, false, true),
          connection_mode: mode,
        }));
        if (reconnect) {
          // SaveConfig is the single round-trip: the service (follow_saved_mode)
          // switches the strategy and re-enables in place. No connect here.
          toast.success(
            mode === "tunnel" ? "Переподключено в режиме Туннель" : "Переподключено в режиме Прокси",
          );
        }
        await refreshStatus();
      } catch (err) {
        toast.error(ipcErrorCopy(err));
        void refreshStatus();
      } finally {
        setModeSwitching(false);
      }
    },
    [buildConfigPayload, configQueue, refreshStatus],
  );

  /** Idle: persist right away. Active: ask first (see confirmConnectionMode). */
  const requestConnectionMode = useCallback(
    async (mode: ConnectionMode) => {
      if (pendingPath.current !== null || modeSwitching || mode === connectionMode) return;
      if (connectionDisconnecting) {
        toast.info("Дождитесь завершения отключения и повторите");
        return;
      }
      if (connectionActive) {
        setPendingConnectionMode(mode);
        return;
      }
      await applyConnectionMode(mode, false);
    },
    [applyConnectionMode, connectionActive, connectionDisconnecting, connectionMode, modeSwitching],
  );

  const confirmConnectionMode = useCallback(async () => {
    const mode = pendingConnectionMode;
    setPendingConnectionMode(null);
    if (mode) await applyConnectionMode(mode, true);
  }, [applyConnectionMode, pendingConnectionMode]);

  const cancelConnectionMode = useCallback(() => setPendingConnectionMode(null), []);

  const routingRulesAvailable = useMemo(
    () => featureAvailability(capabilities, "routing_rules")?.state === "available",
    [capabilities],
  );

  const openSubscriptionsWithLocalFile = useCallback(() => {
    setSubscriptionDraft((draft) => ({ ...draft, sourceType: "local_file" }));
    setActiveScreen("subscriptions");
  }, []);

  const selectedProfileTag = useMemo(
    () => baselineConfig?.selected_profile_tag ?? null,
    [baselineConfig?.selected_profile_tag],
  );

  const profileSelectionNotice = useMemo(
    () =>
      baselineConfig?.subscription_metadata?.profile_selection_notice ?? null,
    [baselineConfig?.subscription_metadata?.profile_selection_notice],
  );

  const displayError =
    connectError ??
    statusError ??
    status?.recovery_message ??
    (status?.label === "error"
      ? snapshot?.engine.last_error ??
        snapshot?.service.last_error ??
        snapshot?.proxy.last_error
      : null);

  const isRecovering = status?.recovery_hint === "recovering";

  const progressPhase = subscriptionProgress?.phase ?? "downloading";
  const progressPct = phaseProgress(progressPhase);

  const isConnected = Boolean(
    status?.snapshot.proxy.enabled && status?.snapshot.engine.listening,
  );
  const isMac = platform === "macos";
  const isWin = platform === "windows";

  const loadOnboardingSources = useCallback(async () => {
    if (baselineRef.current) {
      return clone(baselineRef.current.onboarding ?? {});
    }
    const config = await api.getConfig();
    return clone(config.onboarding ?? {});
  }, []);

  const deriveDesktopReadiness = useCallback(
    (persisted: OnboardingPersistence) =>
      deriveDesktopOnboarding({
        bootstrapError,
        status,
        hasInstalledSubscription,
        capabilities,
        selectedProfileTag,
        isConnected,
        macosDaemon,
        macosServiceStale: macosServiceFreshness?.stale === true,
        platform,
        onboarding: persisted,
      }),
    [
      bootstrapError,
      status,
      hasInstalledSubscription,
      capabilities,
      selectedProfileTag,
      isConnected,
      macosDaemon,
      macosServiceFreshness,
      platform,
    ],
  );

  const onboarding = useOnboardingMachine({
    loadSources: loadOnboardingSources,
    save: saveOnboardingOnly,
    platform: "desktop",
    sourcesReady: allBootstrapSourcesLoaded,
    deriveReadiness: deriveDesktopReadiness,
    connected: isConnected,
    reloadSources: retryBootstrapSources,
  });

  onboardingPersistRef.current = onboarding.state.persisted;

  const navigateToSetupWizard = useCallback(() => {
    setNavigationExplicit(true);
    setActiveScreenState("setup-wizard");
    onboarding.reopen();
  }, [onboarding.reopen]);

  const onboardingPersistence = onboarding.state.persisted;
  const onboardingReadiness = deriveDesktopReadiness(onboardingPersistence);

  const retryBootstrap = useCallback(async () => {
    setBusy(true);
    try {
      await onboarding.retry();
    } catch (err) {
      setBootstrapError(String(err));
      setStatusError(String(err));
    } finally {
      setBusy(false);
    }
  }, [onboarding]);

  const visibleScreen = resolveVisibleWizardScreen(
    activeScreen,
    onboarding.state.wizardOpen,
    "setup-wizard",
    navigationExplicit,
    bootstrapError !== null,
  );

  return {
    activeScreen: visibleScreen,
    setActiveScreen,
    status,
    statusError,
    bootstrapError: onboarding.bootstrapError ?? bootstrapError,
    baselineConfig,
    baselineWhitelist,
    baselineBypass,
    networkDraft,
    setNetworkDraft,
    subscriptionDraft,
    setSubscriptionDraft,
    whitelist,
    setWhitelist,
    bypass,
    setBypass,
    portError,
    setPortError,
    busy,
    connectionBusy: connection.connectionBusy,
    connectionPhase: connection.displayPhase,
    connectionPolicy: {
      ...connection.policy,
      disabled: connection.policy.disabled || busy ||
        (connection.policy.intent === "start" && relayFallback.saving),
    },
    subscriptionProgress,
    applyOpen,
    setApplyOpen,
    applySummary,
    macosDaemon,
    macosServiceFreshness,
    serviceError,
    appBuild,
    tuningDraft,
    setTuningDraft,
    tunnelDraft,
    setTunnelDraft,
    tunnelErrors,
    handleSaveTunnel,
    connectionMode,
    supportedModes,
    modeNotice,
    pendingConnectionMode,
    modeSwitching,
    requestConnectionMode,
    confirmConnectionMode,
    cancelConnectionMode,
    platform,
    isMac,
    isWin,
    bypassPreview,
    snapshot,
    meta,
    displayError,
    isRecovering,
    progressPhase: progressPhase as SubscriptionProgressPhase,
    progressPct,
    isConnected,
    formatDate,
    servicesToText,
    parseServicesText,
    PHASE_LABELS,
    refreshStatus,
    refreshMacosDaemon,
    retryBootstrap,
    registerMacosDaemon,
    installUnsignedMacosDaemon,
    upgradeMacosService,
    openMacosLoginItems,
    openWindowsServices,
    openLogs,
    navigateToSetupWizard,
    openSubscriptionsWithLocalFile,
    handleSaveTuning,
    handleSaveNetwork,
    handleApplyClick,
    handleApplyConfirm,
    handleInstallSubscription,
    handleUpdateSubscription,
    handleDeleteSubscription,
    hasInstalledSubscription,
    capabilities,
    routingRulesAvailable,
    selectedProfileTag,
    profileSelectionNotice,
    selectProfile,
    handleUnregisterMacosDaemon,
    handleConnectionToggle: connection.toggle,
    preferredPathId,
    selectTransportPath,
    relayFallback: {
      ...relayFallback,
      disabled: connection.connectionBusy || connection.policy.intent === "stop",
      showOffer: !connection.connectionBusy && !connection.policy.disabled &&
        connection.policy.intent === "start" && !modeNotice && relayFallback.showOffer,
      retry: () => relayFallback.retry(connection.startIfIdle),
    },
    onboardingReadiness,
    onboardingPersistence,
    onboardingViewStep: onboarding.state.viewStep,
    onboardingBootstrap: onboarding.state.bootstrap,
    onboardingCanAdvance: onboarding.canAdvance,
    onboardingNext: onboarding.next,
    onboardingBack: onboarding.back,
    onboardingGoto: onboarding.goto,
    dismissOnboarding: onboarding.dismiss,
    completeOnboarding: onboarding.complete,
    setOnboardingWizardStep: onboarding.goto,
    shouldShowOnboardingWizard: onboarding.shouldShowOnboardingWizard,
    persistOnboardingDraft: onboarding.persistDraft,
  };
}

export type DesktopAppState = ReturnType<typeof useDesktopApp>;
