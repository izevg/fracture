import { House, Route, Server, Settings2, WandSparkles } from "lucide-react";

import { NeoBrandMark, NeoSidebar } from "@/design-system/neo";
import type { DesktopScreenId } from "@/platforms/desktop/useDesktopApp";
import { cn } from "@/shared/ui/utils";

const pages = [
  { id: "connection", label: "Подключение", icon: House },
  { id: "subscriptions", label: "Серверы", icon: Server },
  { id: "routing", label: "Маршрутизация", icon: Route },
  { id: "advanced", label: "Настройки", icon: Settings2 },
] as const;

export function DesktopSidebar({ activeScreen, onboardingPending, onNavigate, onSetup }: {
  activeScreen: DesktopScreenId;
  onboardingPending: boolean;
  onNavigate: (screen: DesktopScreenId) => void;
  onSetup: () => void;
}) {
  return (
    <NeoSidebar
      brand={<NeoBrandMark showWordmark />}
      items={pages.map(({ id, label, icon: Icon }) => ({
        id, label, icon: <Icon />, active: activeScreen === id
          || (id === "advanced" && (activeScreen === "permissions" || activeScreen === "whats-new")),
      }))}
      footerItems={[{
        id: "setup-wizard", label: "Мастер настройки", active: activeScreen === "setup-wizard",
        icon: <WandSparkles className={cn(onboardingPending && "text-primary-fixed")} />,
      }]}
      onItemSelect={(id) => {
        const page = pages.find((item) => item.id === id);
        if (page) onNavigate(page.id);
        if (id === "setup-wizard") onSetup();
      }}
    />
  );
}
