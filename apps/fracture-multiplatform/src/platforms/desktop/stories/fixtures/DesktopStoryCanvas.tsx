import type { ReactNode } from "react";
import { mocked } from "storybook/test";

import { DesktopHeader } from "@/platforms/desktop/shell/DesktopHeader";
import { DesktopSidebar } from "@/platforms/desktop/shell/DesktopSidebar";
import { useDesktopApp, type DesktopAppState, type DesktopScreenId } from "@/platforms/desktop/useDesktopApp";
import type { MockScenario } from "@/shared/ipc/fixtures/desktop";
import * as mock from "@/shared/ipc/mock";
import * as api from "@/shared/ipc/tauri";
import type { DesktopUpdate, LogEvent } from "@/types";

export const releaseOffer = {
  status: "available", version: "1.3.0", can_install: true, staged: false,
  download_size_bytes: 48_400_000, build_number: "1304", xray_version: "25.1.30",
  notes: [
    "### Новое", "- Сигнальный канал WebRTC для резервного маршрута.",
    "- Сравнение задержки и скорости путей подключения.",
    "### Улучшено", "- Логи Xray сохраняются между переподключениями.",
    "- Ускорен запуск XHTTP и REALITY.",
    "### Исправлено", "- Восстановление системного прокси после отключения.",
  ].join("\n"),
} satisfies DesktopUpdate;

export function mockDesktopStory(scenario: MockScenario = "connected") {
  mock.__resetMockState(scenario);
  if (scenario === "connected") void mock.compareTransportPaths(true);
  mocked(api.isTauriRuntime).mockReturnValue(true);
  mocked(api.getAppBuild).mockResolvedValue({ version: "1.2.0", git_sha: "42db9cf" });
  mocked(api.getConfig).mockImplementation(mock.getConfig);
  mocked(api.saveConfig).mockImplementation(mock.saveConfig);
  mocked(api.getStatus).mockImplementation(mock.getStatus);
  mocked(api.getRules).mockImplementation(mock.getRules);
  mocked(api.saveRules).mockImplementation(mock.saveRules);
  mocked(api.getMacosDaemonStatus).mockImplementation(mock.getMacosDaemonStatus);
  mocked(api.getMacosServiceFreshness).mockImplementation(mock.getMacosServiceFreshness);
  mocked(api.listenStatusUpdated).mockImplementation(mock.listenStatusUpdated);
  mocked(api.listenSystemDidWake).mockImplementation(mock.listenSystemDidWake);
  mocked(api.getAllowRelayFallback).mockImplementation(mock.getAllowRelayFallback);
  mocked(api.getMetrics).mockImplementation(mock.getMetrics);
  mocked(api.getMetricsHistory).mockImplementation(mock.getMetricsHistory);
  mocked(api.getTransportPaths).mockImplementation(mock.getTransportPaths);
  mocked(api.compareTransportPaths).mockImplementation(mock.compareTransportPaths);
  mocked(api.connect).mockImplementation(mock.connect);
  mocked(api.disconnect).mockImplementation(mock.disconnect);
  mocked(api.getVkAuthStatus).mockImplementation(mock.getVkAuthStatus);
  mocked(api.getAutomaticUpdateChecks).mockResolvedValue(true);
  mocked(api.previewXrayConfig).mockImplementation(mock.previewXrayConfig);
  mocked(api.selectProfile).mockImplementation(mock.selectProfile);
  mocked(api.installSubscription).mockImplementation(mock.installSubscription);
  mocked(api.listenSubscriptionProgress).mockImplementation(mock.listenSubscriptionProgress);
  mocked(api.updateSubscription).mockImplementation(mock.updateSubscription);
  mocked(api.deleteSubscription).mockImplementation(mock.deleteSubscription);
  mocked(api.getDesktopPermissionsStatus).mockImplementation(mock.getDesktopPermissionsStatus);
  mocked(api.openMacosSettings).mockImplementation(mock.openMacosSettings);

  const startedAt = Date.now() - 180_000;
  const entries: LogEvent[] = [
    { id: 1, timestamp_ms: startedAt, source: "service", level: "info", message: "Xray 25.1.30 запущен" },
    { id: 2, timestamp_ms: startedAt + 1000, source: "xray", level: "info", message: "REALITY: соединение установлено (42 мс)" },
    { id: 3, timestamp_ms: startedAt + 3000, source: "xray", level: "warn", message: "Сигнальный канал Сигнальный канал ICE · повышенная задержка" },
    { id: 4, timestamp_ms: startedAt + 5000, source: "xray", level: "info", message: "Маршрутизация: локальная сеть → Direct" },
    { id: 5, timestamp_ms: startedAt + 6000, source: "service", level: "info", message: "Сигнальный канал WebRTC · резервный маршрут готов" },
  ];
  mocked(api.tailLogs).mockImplementation(async (args) => ({
    events: entries.filter((entry) => !args?.afterId || entry.id > args.afterId),
    next_cursor: 5,
  }));
}

export function DesktopStoryCanvas({ screen, children }: {
  screen: DesktopScreenId;
  children: (app: DesktopAppState) => ReactNode;
}) {
  const app = useDesktopApp();
  return (
    <div className="flex h-dvh w-full overflow-hidden bg-surface text-on-surface">
      <DesktopSidebar activeScreen={screen} onboardingPending={false}
        onNavigate={app.setActiveScreen} onSetup={app.navigateToSetupWizard} />
      <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
        <DesktopHeader {...app} activeScreen={screen} updateVersion={releaseOffer.version} onOpenUpdate={() => {}} />
        {children(app)}
      </div>
    </div>
  );
}
