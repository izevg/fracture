import { useEffect, useId, useState } from "react";
import { Battery, Bell, Download, LockKeyhole, Network, Settings, Shield, ShieldCheck, type LucideIcon } from "lucide-react";

import { NeoBadge, NeoButton, NeoPanel } from "@/design-system/neo";
import {
  checkAndroidVpnPermission,
  getAndroidPermissionStatus,
  getDesktopPermissionsStatus,
  listenAndroidPermissionStatusChanged,
  openAndroidSettings,
  openMacosSettings,
  prepareAndroidVpn,
} from "@/shared/ipc/tauri";
import { cn } from "@/shared/ui/utils";
import type { AndroidPermissionStatus, DesktopPermissionsStatus, FeatureVariant, MacosSettingsPane } from "@/types";

type PermissionRow = {
  title: string;
  description: string;
  icon: LucideIcon;
  ready: boolean | null;
  action?: { label: string; run: () => Promise<void> };
};

const macosLinks: ReadonlyArray<{ pane: MacosSettingsPane; label: string; icon: LucideIcon }> = [
  { pane: "login_items", label: "Системный сервис / Login Items", icon: Settings },
  { pane: "network", label: "Сеть и прокси", icon: Network },
  { pane: "notifications", label: "Уведомления", icon: Bell },
  { pane: "privacy_security", label: "Конфиденциальность", icon: LockKeyhole },
];

export interface PermissionsViewProps {
  variant: FeatureVariant;
  onContinue?: () => void;
  onSkip?: () => void;
}

export function PermissionsView({ variant, onContinue, onSkip }: PermissionsViewProps) {
  const headingId = useId();
  const desktop = variant === "desktop";
  const tv = variant === "tv";
  const [desktopStatus, setDesktopStatus] = useState<DesktopPermissionsStatus | null>(null);
  const [androidStatus, setAndroidStatus] = useState<AndroidPermissionStatus | null>(null);
  const [vpnReady, setVpnReady] = useState<boolean | null>(null);
  const [pendingAction, setPendingAction] = useState<string | null>(null);
  const [loadError, setLoadError] = useState(false);
  const [actionError, setActionError] = useState(false);
  const [loadAttempt, setLoadAttempt] = useState(0);

  useEffect(() => {
    let disposed = false;
    let revision = 0;
    let unlisten: (() => void) | undefined;
    async function refresh(eventStatus?: AndroidPermissionStatus) {
      const run = ++revision;
      try {
        if (desktop) {
          const status = await getDesktopPermissionsStatus();
          if (disposed || run !== revision) return;
          setDesktopStatus(status);
        } else {
          const [status, vpn] = await Promise.all([
            eventStatus ?? getAndroidPermissionStatus(),
            checkAndroidVpnPermission(),
          ]);
          if (disposed || run !== revision) return;
          setAndroidStatus(status);
          setVpnReady(vpn.granted);
        }
        setLoadError(false);
      } catch (error) {
        console.warn("[fracture] permission status load failed", error);
        if (!disposed && run === revision) setLoadError(true);
      }
    }

    if (!desktop) {
      void listenAndroidPermissionStatusChanged((status) => {
        if (disposed) return;
        setAndroidStatus(status);
        void refresh(status);
      }).then((cleanup) => {
        if (disposed) cleanup();
        else unlisten = cleanup;
      }).catch((error: unknown) => {
        console.warn("[fracture] permission status listener failed", error);
      });
    }

    function onVisibilityChange() {
      if (document.visibilityState === "visible") void refresh();
    }
    const onFocus = () => void refresh();

    void refresh();
    window.addEventListener("focus", onFocus);
    document.addEventListener("visibilitychange", onVisibilityChange);
    return () => {
      disposed = true;
      unlisten?.();
      window.removeEventListener("focus", onFocus);
      document.removeEventListener("visibilitychange", onVisibilityChange);
    };
  }, [desktop, loadAttempt]);

  async function runAction(title: string, action: () => Promise<void>) {
    setPendingAction(title);
    setActionError(false);
    try {
      await action();
    } catch (error) {
      console.warn("[fracture] permission action failed", error);
      setActionError(true);
    } finally {
      setPendingAction(null);
    }
  }

  async function requestVpn() {
    if (vpnReady) await openAndroidSettings("vpn_settings");
    else setVpnReady((await prepareAndroidVpn()).granted);
  }

  async function openDesktopPane(pane: MacosSettingsPane) {
    await openMacosSettings(pane);
    setDesktopStatus(await getDesktopPermissionsStatus());
  }

  const serviceReady = desktopStatus
    ? desktopStatus.service_installed && !desktopStatus.service_needs_approval && !desktopStatus.service_version_mismatch
    : null;
  const rows: PermissionRow[] = desktop ? [
    {
      title: "Виртуальный интерфейс TUN", icon: Network,
      description: "Направляет сетевой трафик через системный туннель.",
      ready: desktopStatus?.tun_capable ?? null,
      action: {
        label: "Проверить",
        run: async () => {
          setDesktopStatus(await getDesktopPermissionsStatus());
          setLoadError(false);
        },
      },
    },
    {
      title: "Kill Switch (Firewall)", icon: LockKeyhole,
      description: "Блокирует трафик при разрыве защищённого соединения.",
      ready: desktopStatus?.kill_switch_capable ?? null,
      action: desktopStatus?.platform === "macos"
        ? { label: "Настройки Firewall", run: () => openDesktopPane("firewall") }
        : undefined,
    },
  ] : [
    {
      title: "VPN-профиль", icon: Shield,
      description: "Разрешает Fracture устанавливать защищённое VPN-соединение.",
      ready: vpnReady,
      action: { label: vpnReady ? "Настройки VPN" : "Разрешить", run: requestVpn },
    },
    {
      title: tv ? "Работа без сна" : "Энергосбережение", icon: Battery,
      description: "Позволяет Fracture сохранять соединение в фоновом режиме.",
      ready: androidStatus?.battery_optimization_ignored ?? null,
      action: {
        label: androidStatus?.battery_optimization_ignored ? "Настройки" : "Разрешить",
        run: async () => {
          await openAndroidSettings(androidStatus?.battery_optimization_ignored
            ? "battery_optimization_settings"
            : "battery_optimization_request");
        },
      },
    },
  ];

  if (!desktop && !tv) {
    const notificationsReady = androidStatus?.notifications_enabled ?? null;
    rows.splice(1, 0, {
      title: "Уведомления", icon: Bell,
      description: "Показывают состояние соединения и действия с VPN.",
      ready: notificationsReady,
      action: {
        label: notificationsReady ? "Настройки" : "Разрешить",
        run: async () => {
          if (!notificationsReady && (androidStatus?.sdk_version ?? 0) >= 33) {
            const result = await openAndroidSettings("request_notifications_permission");
            if (result.opened !== "none") return;
          }
          await openAndroidSettings("app_notifications");
        },
      },
    });
  }

  if (!desktop && androidStatus && androidStatus.installer_source !== "play_store" && !androidStatus.can_install_packages) {
    rows.push({
      title: "Установка обновлений", icon: Download,
      description: "Разрешает установку новых версий из Fracture.",
      ready: false,
      action: { label: "Разрешить", run: async () => { await openAndroidSettings("install_unknown_apps"); } },
    });
  }

  const showService = desktopStatus?.platform === "macos";
  const ready = rows.filter((row) => row.ready === true).length;
  const total = rows.length;
  const title = desktop ? "Системные права и защита"
    : tv ? "Разрешения Android TV"
      : variant === "tablet" ? "Разрешения Android" : "Разрешения системы";

  return (
    <NeoPanel
      role="region"
      aria-labelledby={headingId}
      elevated
      className={cn("mx-auto grid w-full max-w-[640px] gap-4 p-4", variant !== "mobile" && "p-6", tv && "max-w-4xl p-8")}
    >
      <header className="flex flex-wrap items-center justify-between gap-2">
        <h2 id={headingId} className="flex items-center gap-2 font-display text-headline-lg-mobile text-on-surface">
          <ShieldCheck className="size-6 shrink-0 text-primary-fixed" aria-hidden /> {title}
        </h2>
        <NeoBadge variant="connected" className="rounded-full tabular-nums">
          {ready} из {total} {desktop ? "выдано" : "готово"}
        </NeoBadge>
      </header>
      <div className={cn("grid gap-3", tv && "grid-cols-2")}>
        {rows.map(({ title: rowTitle, description, icon: Icon, ready: available, action }) => (
          <article key={rowTitle} className={cn("flex flex-wrap items-start gap-3 rounded-lg border border-outline-variant/30 bg-surface-container-low p-4", tv && "flex-col gap-4")}>
            <Icon className="size-5 shrink-0 text-tertiary-fixed" aria-hidden />
            <div className="min-w-36 flex-1">
              <h3 className="font-display font-semibold text-on-surface">{rowTitle}</h3>
              <p className="mt-1 text-sm text-on-surface-variant">{description}</p>
              <NeoBadge variant={available ? "connected" : "default"} className="mt-2">
                {available === null ? "Неизвестно" : available ? "Готово" : desktop ? "Недоступно" : "Требуется"}
              </NeoBadge>
            </div>
            {action && (
              <NeoButton
                type="button"
                aria-label={rowTitle}
                disabled={pendingAction !== null}
                variant={available ? "ghost" : "secondary"}
                className={tv ? "min-h-12 w-full" : "min-h-11"}
                onClick={() => void runAction(rowTitle, action.run)}
              >
                {pendingAction === rowTitle ? "Открываем…" : action.label}
              </NeoButton>
            )}
          </article>
        ))}
      </div>
      {showService && (
        <div className="grid gap-2 rounded-lg border border-outline-variant/30 bg-surface-container-low p-3">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <h3 className="font-display font-semibold text-on-surface">Системные настройки macOS</h3>
            <NeoBadge variant={serviceReady ? "connected" : "default"}>
              {serviceReady ? "Сервис готов" : desktopStatus.service_needs_approval ? "Требуется одобрение"
                : desktopStatus.service_version_mismatch ? "Требуется обновление сервиса" : "Сервис не установлен"}
            </NeoBadge>
          </div>
          {macosLinks.map(({ pane, label, icon: Icon }) => (
            <NeoButton
              key={pane}
              type="button"
              variant="ghost"
              disabled={pendingAction !== null}
              className="min-h-11 justify-start"
              onClick={() => void runAction(label, () => openDesktopPane(pane))}
            >
              <Icon aria-hidden className="size-4" /> {label}
            </NeoButton>
          ))}
        </div>
      )}
      {loadError && (
        <div className="flex flex-wrap items-center gap-2">
          <p role="alert" className="text-sm text-error">Не удалось получить системные разрешения.</p>
          <NeoButton variant="secondary" onClick={() => setLoadAttempt((attempt) => attempt + 1)}>Повторить</NeoButton>
        </div>
      )}
      {actionError && <p role="alert" className="text-sm text-error">Не удалось открыть системные настройки.</p>}
      {(onContinue || onSkip) && (
        <footer className="flex flex-wrap justify-end gap-2">
          {onSkip && <NeoButton type="button" variant="ghost" className={tv ? "min-h-12" : "min-h-11"} onClick={onSkip}>Настроить позже</NeoButton>}
          {onContinue && (
            <NeoButton type="button" className={tv ? "min-h-12" : "min-h-11"} onClick={onContinue}>
              {desktop ? "Готово, к подключению" : "Продолжить"}
            </NeoButton>
          )}
        </footer>
      )}
    </NeoPanel>
  );
}
