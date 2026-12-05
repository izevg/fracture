import { useEffect, useState } from "react";
import { mocked } from "storybook/test";
import { MobileAppFrame } from "@/platforms/mobile/MobileApp";
import { useMobileApp } from "@/platforms/mobile/useMobileApp";
import type { MobileOverlay, MobileScreenId, MobileVariant, UpdateOffer } from "@/platforms/mobile/state/navigation";
import * as api from "@/shared/ipc/tauri";
import * as mock from "@/shared/ipc/mock";
import type { AndroidStoredSubscriptionView, LogEvent, ProfileDescriptor } from "@/types";

const layout = {
  mobile: { width: 390, height: 844, mode: "bottom" },
  tablet: { width: 1024, height: 768, mode: "rail" },
  tv: { width: 1280, height: 720, mode: "tv" },
} as const;

export const updateOffer: UpdateOffer = {
  status: "available",
  version: "2.0.0",
  download_size_bytes: 48_400_000,
  build_number: "1304",
  xray_version: "25.1.30",
  installer_source: "sideload",
  can_install: true,
  staged: true,
  notes: [
    "### Добавлено\n- Сравнение путей Direct, сигнального канала ICE и сигнального канала WebRTC.",
    "### Улучшено\n- Сохранение событий Xray между переподключениями.",
    "### Исправлено\n- Восстановление туннеля после выхода из сна.",
  ].join("\n\n"),
};

const sampleProfiles: ProfileDescriptor[] = [
  { tag: "selectel-by", display_name: "Selectel → BY", protocol: "vless", transport: "xhttp", security: "reality", supported: true },
  { tag: "fvds-moscow", display_name: "FVDS Москва", protocol: "vless", transport: "tcp", security: "reality", supported: true },
];

const logLines: LogEvent[] = [
  { id: 1, timestamp_ms: 1796506684000, level: "info", source: "xray", message: "core: Xray 25.1.30 started" },
  { id: 2, timestamp_ms: 1796506685000, level: "info", source: "xray", message: "reality: uTLS chrome ready" },
  { id: 3, timestamp_ms: 1796506742000, level: "warn", source: "vpn", message: "ICE: RTT spike on relay-msk-02" },
  { id: 4, timestamp_ms: 1796506812000, level: "info", source: "vpn", message: "adapter: ICE signaling channel preserved" },
  { id: 5, timestamp_ms: 1796506813000, level: "info", source: "xray", message: "xhttp: stream connected (42 ms)" },
];

export interface MobileScreenStoryProps {
  variant: MobileVariant;
  screen: MobileScreenId;
  overlay?: MobileOverlay;
}

function withSampleServers(stored: AndroidStoredSubscriptionView | null) {
  if (!stored) return null;
  const tag = sampleProfiles[0]?.tag ?? null;
  const capabilities = { ...stored.capabilities, profiles: sampleProfiles, supported_profile_count: sampleProfiles.length, unsupported_profile_count: 0 };
  return {
    ...stored,
    selected_profile_tag: tag,
    capabilities,
    preview: { ...stored.preview, capabilities, profile_count: sampleProfiles.length, selected_profile_tag: tag },
  };
}

export async function setupMobileStory({ args }: { args: MobileScreenStoryProps }) {
  const wizard = args.screen === "setup-wizard";
  mock.__resetMockState(wizard ? "wizard-first-run" : "connected");
  await mock.saveAndroidRouting({
    whitelist: ["proxy.example"],
    bypass: ["192.168.0.0/16", "example.test"],
    transport_tuning: { profile: "off" },
  });
  mocked(api.getMobileRuntimeStatus).mockImplementation(async () => ({ ...await mock.getMobileRuntimeStatus(), xray_version: "25.1.30" }));
  mocked(api.getMobileOnboarding).mockImplementation(mock.getMobileOnboarding);
  mocked(api.saveMobileOnboarding).mockImplementation(mock.saveMobileOnboarding);
  mocked(api.getAndroidVpnStatus).mockImplementation(mock.getAndroidVpnStatus);
  mocked(api.listenAndroidVpnStatusChanged).mockImplementation(mock.listenAndroidVpnStatusChanged);
  mocked(api.getAndroidPermissionStatus).mockImplementation(async () => ({
    sdk_version: 34, notifications_enabled: false, battery_optimization_ignored: false,
    can_install_packages: true, installer_source: "sideload",
  }));
  mocked(api.listenAndroidPermissionStatusChanged).mockImplementation(mock.listenAndroidPermissionStatusChanged);
  mocked(api.checkAndroidVpnPermission).mockImplementation(mock.checkAndroidVpnPermission);
  mocked(api.prepareAndroidVpn).mockImplementation(mock.prepareAndroidVpn);
  mocked(api.openAndroidSettings).mockImplementation(mock.openAndroidSettings);
  mocked(api.getStoredAndroidSubscription).mockImplementation(async () => withSampleServers(await mock.getStoredAndroidSubscription()));
  mocked(api.previewAndroidXrayConfig).mockImplementation(mock.previewAndroidXrayConfig);
  mocked(api.installAndroidSubscription).mockImplementation(mock.installAndroidSubscription);
  mocked(api.deleteAndroidSubscription).mockImplementation(mock.deleteAndroidSubscription);
  mocked(api.updateAndroidSubscription).mockImplementation(mock.updateAndroidSubscription);
  mocked(api.selectAndroidProfile).mockImplementation(mock.selectAndroidProfile);
  mocked(api.getAndroidRouting).mockImplementation(mock.getAndroidRouting);
  mocked(api.saveAndroidRouting).mockImplementation(mock.saveAndroidRouting);
  mocked(api.getAllowRelayFallback).mockImplementation(mock.getAllowRelayFallback);
  mocked(api.setAllowRelayFallback).mockImplementation(mock.setAllowRelayFallback);
  mocked(api.startAndroidVpn).mockImplementation(mock.startAndroidVpn);
  mocked(api.stopAndroidVpn).mockImplementation(mock.stopAndroidVpn);
  mocked(api.getAndroidVpnMetrics).mockImplementation(mock.getAndroidVpnMetrics);
  mocked(api.getAndroidVpnMetricsHistory).mockImplementation(mock.getAndroidVpnMetricsHistory);
  mocked(api.onAndroidVpnMetrics).mockImplementation(mock.onAndroidVpnMetrics);
  mocked(api.getAndroidTransportPaths).mockImplementation(async () => {
    const snapshot = await mock.getAndroidTransportPaths(true);
    const measurements = { direct: [42, 4_875_000], vk_turn: [68, 3_062_500], telemost_sfu: [81, 2_275_000] };
    return {
      ...snapshot,
      paths: snapshot.paths.map((path) => ({
        ...path,
        state: "reachable",
        ping_ms: measurements[path.kind][0],
        download_bps: measurements[path.kind][1],
      })),
    };
  });
  mocked(api.compareAndroidTransportPaths).mockImplementation(() => mock.compareAndroidTransportPaths(true));
  mocked(api.getAndroidVpnLogs).mockResolvedValue({ events: logLines, next_cursor: null });
  mocked(api.getVkAuthStatus).mockResolvedValue({ connected: args.variant !== "tv", user_id: "4821" });
  mocked(api.startTvPairing).mockImplementation(mock.startTvPairing);
  mocked(api.stopTvPairing).mockImplementation(mock.stopTvPairing);
  mocked(api.onTvPairingReceived).mockImplementation(mock.onTvPairingReceived);
  mocked(api.checkDesktopUpdate).mockResolvedValue(updateOffer);
  mocked(api.getDesktopUpdateNotice).mockResolvedValue(null);
  mocked(api.listenDesktopUpdateNotice).mockImplementation(mock.listenDesktopUpdateNotice);
  mocked(api.onUpdateProgress).mockImplementation(mock.onUpdateProgress);
  mocked(api.installDesktopUpdate).mockImplementation(mock.installDesktopUpdate);
}

export function MobileScreenStory({ screen, variant, overlay }: MobileScreenStoryProps) {
  const frame = layout[variant];
  const app = useMobileApp({ screen, overlay: overlay ?? null, explicit: true });
  const [apps, setApps] = useState([
    { id: "kinopoisk", label: "Кинопоиск", direct: true },
    { id: "youtube", label: "YouTube", direct: false },
    { id: "kodi", label: "Kodi / LAN", direct: true },
    { id: "browser", label: "Браузер", direct: false },
  ]);

  useEffect(() => {
    const root = document.documentElement;
    const previousMode = root.dataset.navMode;
    root.dataset.navMode = frame.mode;
    return () => {
      if (previousMode) root.dataset.navMode = previousMode;
      else delete root.dataset.navMode;
    };
  }, [frame.mode]);

  return (
    <div
      className={`flex overflow-hidden bg-surface ${variant === "tv" ? "px-12 py-7" : ""}`}
      style={{ width: frame.width, height: frame.height, maxWidth: "100vw" }}
      data-nav-mode={frame.mode}
    >
      <MobileAppFrame
        app={app}
        navMode={frame.mode}
        routingApplications={{
          entries: apps,
          onToggle: (id) => setApps((previous) => previous.map((entry) => (
            entry.id === id ? { ...entry, direct: !entry.direct } : entry
          ))),
        }}
      />
    </div>
  );
}
