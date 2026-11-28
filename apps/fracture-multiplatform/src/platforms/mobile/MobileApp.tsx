import { useCallback, useEffect, useRef, useState } from "react";
import {
  Home,
  Route,
  Rss,
  Settings2,
  Signal,
  Wrench,
} from "lucide-react";

import {
  NeoBadge,
  NeoBottomNav,
  NeoButton,
  NeoNavRail,
  NeoScreenFrame,
  type NeoNavItem,
} from "@/design-system/neo";
import {
  MobileAdvancedScreen,
  MobileConnectionScreen,
  MobileRoutingScreen,
  MobileSetupWizardScreen,
  MobileSubscriptionsScreen,
} from "@/platforms/mobile/screens";
import {
  useMobileApp,
  vpnPhaseBadgeLabel,
  type MobileScreenId,
} from "@/platforms/mobile/useMobileApp";
import { useInputModality } from "@/features/focus";
import { useNavMode, type NavDeviceProfile } from "@/features/navigation";
import {
  useFocusOnScreenChange,
  useReturnFocusToNav,
} from "@/features/focus";
import { getTabbable } from "@/shared/ui/focus/rovingFocus";
import { getDeviceProfile } from "@/shared/ipc/tauri";
import {
  closeOpenSheets,
  hasOpenSheet,
  resolveBack,
  runWizardBack,
} from "@/features/navigation";
import { cn } from "@/shared/ui/utils";

const MAIN_NAV_IDS: MobileScreenId[] = [
  "connection",
  "subscriptions",
  "routing",
  "advanced",
];

const NAVIGABLE_IDS: readonly MobileScreenId[] = [
  ...MAIN_NAV_IDS,
  "setup-wizard",
];

function isMobileScreenId(id: string): id is MobileScreenId {
  return NAVIGABLE_IDS.some((item) => item === id);
}

function buildNavItems(active: MobileScreenId): NeoNavItem[] {
  const mainActive = MAIN_NAV_IDS.includes(active) ? active : "connection";

  return [
    {
      id: "connection",
      label: "Подключение",
      icon: <Home className={mainActive === "connection" ? "fill-current" : undefined} />,
      active: mainActive === "connection",
    },
    {
      id: "subscriptions",
      label: "Подписки",
      icon: <Rss className={mainActive === "subscriptions" ? "fill-current" : undefined} />,
      active: mainActive === "subscriptions",
    },
    {
      id: "routing",
      label: "Маршруты",
      icon: <Route className={mainActive === "routing" ? "fill-current" : undefined} />,
      active: mainActive === "routing",
    },
    {
      id: "advanced",
      label: "Настройки",
      icon: (
        <Settings2
          className={mainActive === "advanced" ? "fill-current" : undefined}
        />
      ),
      active: mainActive === "advanced",
    },
  ];
}

function buildWizardFooter(active: boolean): NeoNavItem[] {
  return [
    {
      id: "setup-wizard",
      label: "Мастер",
      icon: <Wrench className={active ? "text-primary-fixed" : undefined} />,
      active,
    },
  ];
}

export function MobileApp() {
  const app = useMobileApp();
  const {
    screen,
    navigateTo,
    runtime,
    shouldShowOnboardingWizard,
  } = app;
  const [deviceProfile, setDeviceProfile] = useState<NavDeviceProfile | null>(null);
  const navMode = useNavMode(deviceProfile);

  const isWizard = screen === "setup-wizard";
  const showNav = !isWizard;
  const useRail = showNav && navMode !== "bottom";
  const navPlacement = !showNav ? "none" : useRail ? "rail" : "bottom";

  const screenRef = useRef(screen);
  screenRef.current = screen;
  const navigateRef = useRef(navigateTo);
  navigateRef.current = navigateTo;
  const mainRef = useRef<HTMLElement | null>(null);
  const [mainEl, setMainEl] = useState<HTMLElement | null>(null);
  const setMain = useCallback((node: HTMLElement | null) => {
    mainRef.current = node;
    setMainEl(node);
  }, []);
  const modalityRef = useInputModality();
  const navRef = useRef<HTMLElement>(null);

  useEffect(() => {
    let cancelled = false;
    void getDeviceProfile()
      .then((profile) => {
        if (!cancelled) {
          setDeviceProfile(profile);
        }
      })
      .catch((error: unknown) => {
        console.warn("[fracture] getDeviceProfile failed", error);
      });
    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => {
    const handler = () => {
      const current = screenRef.current;
      const action = resolveBack({
        screen: current,
        wizardOpen: current === "setup-wizard",
        sheetOpen: hasOpenSheet(),
      });

      switch (action) {
        case "close-sheet":
          closeOpenSheets();
          return "handled";
        case "wizard-back":
          if (runWizardBack() === "handled") {
            return "handled";
          }
          navigateRef.current("connection");
          return "handled";
        case "go-connection":
          navigateRef.current("connection");
          return "handled";
        default:
          return "unhandled";
      }
    };

    window.__fractureBack = handler;
    return () => {
      if (window.__fractureBack === handler) {
        delete window.__fractureBack;
      }
    };
  }, []);

  const keyboardDriven = useCallback(
    () => navMode === "tv" || modalityRef.current === "keyboard",
    [navMode, modalityRef],
  );

  useFocusOnScreenChange({
    screen,
    container: mainEl,
    navMode,
    navRef,
    shouldMoveFocus: keyboardDriven,
  });

  const onMainKeyDown = useReturnFocusToNav({
    content: mainEl,
    navRef,
    enabled: useRail,
  });

  const focusFirstContent = useCallback(() => {
    const first = mainRef.current ? getTabbable(mainRef.current)[0] : undefined;
    first?.focus();
  }, []);

  const headerTitle =
    screen === "connection" || screen === "subscriptions" ? (
      <div className="flex items-center gap-2">
        <Signal className="size-6 shrink-0 text-primary-fixed" aria-hidden />
        <span className="truncate font-display text-headline-lg-mobile tracking-tighter text-primary-fixed md:text-headline-lg neo-text-glow-primary">
          Fracture
        </span>
      </div>
    ) : isWizard ? undefined : (
      <span className="truncate font-display text-headline-lg-mobile tracking-tighter text-primary-fixed md:text-headline-lg neo-text-glow-primary">
        Fracture
      </span>
    );

  const headerActions = (
    <div className="flex items-center gap-2">
      {runtime && !isWizard && (
        <NeoBadge variant="meta" className="hidden sm:inline-flex">
          {vpnPhaseBadgeLabel(runtime.vpn_phase)}
        </NeoBadge>
      )}
      {!isWizard && (
        <NeoButton
          variant="ghost"
          size="icon"
          aria-label="Мастер настройки"
          onClick={() => navigateTo("setup-wizard")}
        >
          <Wrench
            className={cn(
              "size-5",
              shouldShowOnboardingWizard &&
                "text-primary-fixed neo-text-glow-primary",
            )}
          />
        </NeoButton>
      )}
      {isWizard && (
        <NeoButton
          variant="ghost"
          size="sm"
          onClick={() => {
            if (runWizardBack() === "handled") {
              return;
            }
            navigateTo("connection");
          }}
        >
          Назад
        </NeoButton>
      )}
    </div>
  );

  const navItems = buildNavItems(screen);
  const onNavSelect = (id: string) => {
    if (isMobileScreenId(id)) {
      navigateTo(id);
    }
  };

  return (
    <NeoScreenFrame
      title={headerTitle}
      actions={headerActions}
      layout={screen === "connection" ? "split" : "stack"}
      navPlacement={navPlacement}
      mainRef={setMain}
      onMainKeyDown={onMainKeyDown}
      rail={
        useRail ? (
          <NeoNavRail
            ref={navRef}
            items={navItems}
            footerItems={buildWizardFooter(false)}
            onItemSelect={onNavSelect}
            onArrowIntoContent={focusFirstContent}
          />
        ) : undefined
      }
      bottom={
        showNav && !useRail ? (
          <NeoBottomNav ref={navRef} items={navItems} onItemSelect={onNavSelect} />
        ) : undefined
      }
    >
      {screen === "connection" && (
        <MobileConnectionScreen app={app} navMode={navMode} />
      )}
      {screen === "subscriptions" && <MobileSubscriptionsScreen app={app} />}
      {screen === "routing" && <MobileRoutingScreen app={app} />}
      {screen === "advanced" && <MobileAdvancedScreen app={app} />}
      {screen === "setup-wizard" && <MobileSetupWizardScreen app={app} />}
      {!MAIN_NAV_IDS.includes(screen) && screen !== "setup-wizard" && (
        <MobileConnectionScreen app={app} navMode={navMode} />
      )}
    </NeoScreenFrame>
  );
}
