import { Home, Route, Rss, Settings2, Wand2 } from "lucide-react";

import { ApplyDialog, useDesktopUpdateNotice } from "@/features/settings";
import {
  DesktopAdvancedScreen,
  DesktopConnectionScreen,
  DesktopRoutingScreen,
  DesktopSetupWizardScreen,
  DesktopSubscriptionsScreen,
} from "@/platforms/desktop/screens";
import { NeoButton, NeoSidebar, MacosServiceUpgradeBanner, NeoBrandMark } from "@/design-system/neo";
import {
  useDesktopApp,
  type DesktopScreenId,
} from "@/platforms/desktop/useDesktopApp";
import { cn } from "@/shared/ui/utils";

export function DesktopApp() {
  const app = useDesktopApp();
  const updateNotice = useDesktopUpdateNotice();

  const navItems = [
    {
      id: "connection" as const,
      label: "Подключение",
      icon: <Home className="size-6" />,
      active: app.activeScreen === "connection",
    },
    {
      id: "subscriptions" as const,
      label: "Подписки",
      icon: <Rss className="size-6" />,
      active: app.activeScreen === "subscriptions",
    },
    {
      id: "routing" as const,
      label: "Маршрутизация",
      icon: <Route className="size-6" />,
      active: app.activeScreen === "routing",
    },
    {
      id: "advanced" as const,
      label: "Расширенные",
      icon: <Settings2 className="size-6" />,
      active: app.activeScreen === "advanced",
    },
  ];

  const footerItems = [
    {
      id: "setup-wizard" as const,
      label: "Мастер настройки",
      icon: (
        <Wand2
          className={cn(
            "size-6",
            app.shouldShowOnboardingWizard &&
              app.activeScreen !== "setup-wizard" &&
              "text-primary-fixed neo-text-glow-primary",
          )}
        />
      ),
      active: app.activeScreen === "setup-wizard",
    },
  ];

  const handleNav = (id: string) => {
    if (id === "setup-wizard") {
      app.navigateToSetupWizard();
      return;
    }
    app.setActiveScreen(id as DesktopScreenId);
  };

  const renderScreen = () => {
    switch (app.activeScreen) {
      case "connection":
        return <DesktopConnectionScreen {...app} />;
      case "subscriptions":
        return <DesktopSubscriptionsScreen {...app} />;
      case "routing":
        return <DesktopRoutingScreen {...app} />;
      case "advanced":
        return <DesktopAdvancedScreen {...app} automaticUpdate={updateNotice} />;
      case "setup-wizard":
        return <DesktopSetupWizardScreen {...app} />;
      default:
        // Unknown screen id must never blank the main pane (black/empty shell).
        return <DesktopConnectionScreen {...app} />;
    }
  };

  return (
    <div className="flex h-full min-h-0 w-full overflow-hidden">
      <NeoSidebar
        brand={<NeoBrandMark showWordmark />}
        items={navItems}
        footerItems={footerItems}
        onItemSelect={handleNav}
      />

      <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
        {app.isMac && (
          <MacosServiceUpgradeBanner
            freshness={app.macosServiceFreshness}
            busy={app.busy}
            onUpgradeUnsigned={() => void app.installUnsignedMacosDaemon()}
            onRegisterSigned={() => void app.registerMacosDaemon()}
            onOpenSetupWizard={app.navigateToSetupWizard}
          />
        )}
        {updateNotice && app.activeScreen !== "advanced" ? (
          <div className="flex items-center justify-between gap-2 border-b border-outline-variant px-4 py-1">
            <p className="text-sm text-on-surface">{`Доступна версия ${updateNotice.version}`}</p>
            <NeoButton variant="secondary" onClick={() => app.setActiveScreen("advanced")}>
              Обновления
            </NeoButton>
          </div>
        ) : null}
        {renderScreen()}
      </div>

      <ApplyDialog
        open={app.applyOpen}
        summary={app.applySummary}
        onOpenChange={app.setApplyOpen}
        onConfirm={() => void app.handleApplyConfirm()}
      />
    </div>
  );
}
