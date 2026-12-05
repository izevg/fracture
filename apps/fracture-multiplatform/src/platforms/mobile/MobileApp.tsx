import { useCallback, useEffect, useRef, useState } from "react";
import { ArrowLeft, Download, Home, Route, Rss, Settings2, Wrench } from "lucide-react";

import {
  DpadHintBar, NeoBottomNav, NeoBrandMark, NeoButton, NeoNavRail, NeoScreenFrame, type NeoNavItem,
} from "@/design-system/neo";
import { useFocusOnScreenChange, useInputModality, useReturnFocusToNav } from "@/features/focus";
import {
  closeOpenSheets, hasOpenSheet, resolveBack, runWizardBack, useNavMode, type NavDeviceProfile, type NavMode,
} from "@/features/navigation";
import {
  MobileAdvancedScreen, MobileConnectionScreen, MobileRoutingScreen, MobileSetupWizardScreen, MobileSubscriptionsScreen,
} from "./screens";
import type { AppRoutingEntry } from "./screens/main/MobileRoutingScreen";
import { MobileOverlayView } from "./screens/overlays/MobileOverlayView";
import { useMobileApp, type UseMobileAppReturn } from "./useMobileApp";
import type { MobileScreenId, MobileVariant } from "./state/navigation";
import { getDeviceProfile } from "@/shared/ipc/tauri";
import { getTabbable } from "@/shared/ui/focus/rovingFocus";
import "./shell/mobile.css";

const tabs = [
  { id: "connection", title: "Главная", Icon: Home },
  { id: "subscriptions", title: "Серверы", Icon: Rss },
  { id: "routing", title: "Маршруты", Icon: Route },
  { id: "advanced", title: "Настройки", Icon: Settings2 },
] as const;

const variants: Record<NavMode, MobileVariant> = { bottom: "mobile", rail: "tablet", tv: "tv" };

export function MobileApp() {
  const app = useMobileApp();
  const [deviceProfile, setDeviceProfile] = useState<NavDeviceProfile | null>(null);
  const navMode = useNavMode(deviceProfile);

  useEffect(() => {
    let disposed = false;
    void getDeviceProfile().then((profile) => {
      if (!disposed) setDeviceProfile(profile);
    }).catch((error: unknown) => {
      console.warn("[fracture] getDeviceProfile failed", error);
    });
    return () => { disposed = true; };
  }, []);

  return <MobileAppFrame app={app} navMode={navMode} />;
}

export function MobileAppFrame({ app, navMode, routingApplications }: {
  app: UseMobileAppReturn;
  navMode: NavMode;
  routingApplications?: { entries: readonly AppRoutingEntry[]; onToggle: (id: string) => void };
}) {
  const { screen, overlay, navigateTo } = app;
  const variant = variants[navMode];
  const isWizard = screen === "setup-wizard";
  const standalone = isWizard || Boolean(overlay);
  const showRail = !standalone && variant !== "mobile";
  const [main, setMain] = useState<HTMLElement | null>(null);
  const [dialog, setDialog] = useState<HTMLElement | null>(null);
  const dialogNav = useRef<HTMLElement>(null);
  const modality = useInputModality();
  const navRef = useRef<HTMLElement>(null);
  const backAction = useRef<() => "handled" | "unhandled">(() => "unhandled");

  backAction.current = () => {
    if (hasOpenSheet()) {
      closeOpenSheets();
      return "handled";
    }
    const focused = document.activeElement;
    if (focused instanceof HTMLElement && focused.closest('[role="dialog"]')) {
      focused.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
      return "handled";
    }
    if (overlay) {
      app.closeOverlay();
      return "handled";
    }
    const action = resolveBack({ screen, wizardOpen: isWizard, sheetOpen: false });
    if (action === "wizard-back" && runWizardBack() === "handled") return "handled";
    if (action === "wizard-back" || action === "go-connection") {
      navigateTo("connection");
      return "handled";
    }
    return "unhandled";
  };

  useEffect(() => {
    const back = () => backAction.current();
    function onEscape(event: KeyboardEvent) {
      if (event.key !== "Escape" || event.defaultPrevented) return;
      if (document.activeElement?.closest('[role="dialog"]')) return;
      if (back() === "handled") event.preventDefault();
    }
    window.__fractureBack = back;
    window.addEventListener("keydown", onEscape);
    return () => {
      if (window.__fractureBack === back) delete window.__fractureBack;
      window.removeEventListener("keydown", onEscape);
    };
  }, []);

  const keyboardDriven = useCallback(
    () => navMode === "tv" || modality.current === "keyboard",
    [navMode, modality],
  );

  useFocusOnScreenChange({
    screen: overlay?.kind ?? screen,
    container: main,
    navMode,
    navRef,
    shouldMoveFocus: keyboardDriven,
  });

  const spatialNavigation = useReturnFocusToNav({
    content: dialog ?? main,
    navRef: dialog ? dialogNav : navRef,
    enabled: showRail || variant === "tv",
  });

  const items: NeoNavItem[] = tabs.map(({ id, title, Icon }) => ({
    id,
    label: id === "connection" && variant === "tv" ? "Подключение" : title,
    icon: <Icon aria-hidden />,
    active: screen === id,
  }));

  function selectTab(id: string) {
    const target: MobileScreenId | undefined = id === "setup-wizard"
      ? id
      : tabs.find((tab) => tab.id === id)?.id;
    if (target) navigateTo(target);
  }

  const offer = app.update?.banner;
  const notice = !standalone && offer && (
    <NeoButton
      variant="secondary"
      className="min-h-11 w-full justify-start rounded-none border-x-0 font-semibold"
      onClick={() => app.openOverlay({ kind: "update", offer })}
    >
      <Download aria-hidden className="size-4" /> Доступно обновление {offer.version}
    </NeoButton>
  );
  const header = variant === "tv" && !standalone ? undefined : (
    <header className="sticky top-0 z-20 border-b border-outline-variant/35 bg-surface/90 backdrop-blur-md">
      <div className="flex min-h-14 items-center justify-between gap-3 px-4">
        {variant === "mobile" && screen === "connection" && !standalone ? (
          <div className="flex items-center gap-2">
            <NeoBrandMark />
            <span className="font-display text-lg font-semibold">Подключение</span>
          </div>
        ) : <NeoBrandMark showWordmark wordmarkClassName="font-display text-lg tracking-tight text-primary-fixed" />}
        {!standalone && (
          <NeoButton variant="ghost" size="icon" aria-label="Мастер настройки" onClick={() => navigateTo("setup-wizard")}>
            <Wrench className="size-5" aria-hidden />
          </NeoButton>
        )}
      </div>
      {variant === "mobile" && notice}
    </header>
  );

  return (
    <NeoScreenFrame
      className="fracture-mobile-ui"
      data-mobile-variant={variant}
      header={header}
      navPlacement={!isWizard && variant !== "mobile" ? "rail" : standalone ? "none" : "bottom"}
      onFocusCapture={variant === "tv" ? (event) => {
        if (event.target instanceof HTMLElement) setDialog(event.target.closest('[role="dialog"]'));
      } : undefined}
      mainClassName={variant === "tv" ? "px-7 pt-4" : undefined}
      mainRef={setMain}
      onMainKeyDown={spatialNavigation}
      rail={showRail ? (
        <NeoNavRail
          ref={navRef}
          variant={variant === "tv" ? "tv" : "tablet"}
          items={items}
          footerItems={variant === "tablet" ? [{ id: "setup-wizard", label: "Мастер", icon: <Wrench aria-hidden />, active: false }] : []}
          onItemSelect={selectTab}
          onArrowIntoContent={() => { if (main) getTabbable(main)[0]?.focus(); }}
        />
      ) : undefined}
      bottom={!standalone && variant === "mobile" ? (
        <NeoBottomNav ref={navRef} items={items} onItemSelect={selectTab} />
      ) : undefined}
      footer={variant === "tv" ? <DpadHintBar className="px-4" hints="▲▼ Выбор · ◀▶ Колонка · OK Подтвердить · ↩ Назад" /> : undefined}
    >
      {variant !== "mobile" && notice}
      {overlay ? (
        <>
          <NeoButton variant="ghost" className="min-h-11 self-start" onClick={app.closeOverlay}>
            <ArrowLeft aria-hidden className="size-4" /> Назад
          </NeoButton>
          <MobileOverlayView app={app} overlay={overlay} variant={variant} />
        </>
      ) : null}
      <div hidden={Boolean(overlay)}>
        {screen === "setup-wizard" ? (
          <MobileSetupWizardScreen app={app} variant={variant} />
        ) : screen === "subscriptions" ? (
          <MobileSubscriptionsScreen app={app} variant={variant} />
        ) : screen === "routing" ? (
          <MobileRoutingScreen app={app} variant={variant} applications={routingApplications} />
        ) : screen === "advanced" ? (
          <MobileAdvancedScreen app={app} variant={variant} />
        ) : (
          <MobileConnectionScreen app={app} variant={variant} navMode={navMode} />
        )}
      </div>
    </NeoScreenFrame>
  );
}
