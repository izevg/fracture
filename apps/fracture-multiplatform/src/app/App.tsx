import { useEffect } from "react";
import {
  Content as ModalContent, Description as ModalDescription, Overlay,
  Portal, Root as Modal, Title as ModalTitle,
} from "@radix-ui/react-dialog";

import { NeoScreenFrame } from "@/design-system/neo";
import { runWizardBack } from "@/features/navigation";
import { PermissionsView } from "@/features/permissions";
import { ApplyDialog, UpdateAvailableView, WhatsNewView } from "@/features/settings";
import {
  DesktopAdvancedScreen, DesktopConnectionScreen, DesktopRoutingScreen,
  DesktopSetupWizardScreen, DesktopSubscriptionsScreen,
} from "@/platforms/desktop/screens";
import { DesktopServiceSetup } from "@/platforms/desktop/screens/setup/DesktopServiceSetup";
import { DesktopHeader } from "@/platforms/desktop/shell/DesktopHeader";
import { DesktopSidebar } from "@/platforms/desktop/shell/DesktopSidebar";
import { desktopReleaseNotes, useDesktopRelease } from "@/platforms/desktop/state/useDesktopRelease";
import { useDesktopApp } from "@/platforms/desktop/useDesktopApp";

export function DesktopApp() {
  const app = useDesktopApp();
  const release = useDesktopRelease();
  const version = app.appBuild?.version ?? app.macosServiceFreshness?.app_build.version;
  const openUpdate = () => { if (release.visibleNotice) release.openUpdate(release.visibleNotice); };
  const goToSettings = () => app.setActiveScreen("advanced");
  const { activeScreen, setActiveScreen } = app;

  useEffect(() => {
    function onEscape(event: KeyboardEvent) {
      if (event.key !== "Escape" || event.defaultPrevented || document.querySelector('[role="dialog"]')) return;
      if (activeScreen === "setup-wizard") {
        if (runWizardBack() === "unhandled") setActiveScreen("connection");
      } else if (activeScreen === "permissions" || activeScreen === "whats-new") {
        setActiveScreen("advanced");
      } else if (activeScreen === "service-setup") {
        setActiveScreen("connection");
      } else {
        return;
      }
      event.preventDefault();
    }
    window.addEventListener("keydown", onEscape);
    return () => window.removeEventListener("keydown", onEscape);
  }, [activeScreen, setActiveScreen]);

  function screen() {
    switch (app.activeScreen) {
      case "subscriptions": return <DesktopSubscriptionsScreen {...app} />;
      case "routing": return <DesktopRoutingScreen {...app} />;
      case "advanced": return <DesktopAdvancedScreen {...app} automaticUpdate={release.visibleNotice} onOpenUpdate={release.openUpdate} />;
      case "setup-wizard": return <DesktopSetupWizardScreen {...app} />;
      case "service-setup":
        return (
          <NeoScreenFrame data-screen="desktop-service-setup" title="Системный сервис" mainClassName="justify-center">
            <DesktopServiceSetup {...app} serviceBuild={app.snapshot?.service.build}
              ready={app.onboardingReadiness.permissions_ready} error={app.serviceError ?? app.bootstrapError} />
          </NeoScreenFrame>
        );
      case "permissions":
        return (
          <NeoScreenFrame data-screen="desktop-permissions" title="Права и защита">
            <PermissionsView variant="desktop" onContinue={goToSettings} />
          </NeoScreenFrame>
        );
      case "whats-new":
        return (
          <NeoScreenFrame data-screen="desktop-whats-new" title="Что нового" mainClassName="justify-center">
            <WhatsNewView variant="desktop" version={version ?? "—"} notes={version ? desktopReleaseNotes(version) : ""}
              buildNumber={app.appBuild?.git_sha.slice(0, 7)} xrayVersion={app.snapshot?.engine.xray_version}
              onContinue={() => app.setActiveScreen("connection")} onOpenSettings={goToSettings} />
          </NeoScreenFrame>
        );
      default: return <DesktopConnectionScreen {...app} shellHeading />;
    }
  }

  return (
    <div className="flex h-full min-h-0 w-full overflow-hidden">
      <DesktopSidebar activeScreen={app.activeScreen} onboardingPending={app.shouldShowOnboardingWizard}
        onNavigate={app.setActiveScreen} onSetup={app.navigateToSetupWizard} />
      <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
        <DesktopHeader {...app} updateVersion={release.visibleNotice?.version} onOpenUpdate={openUpdate} />
        {screen()}
      </div>
      <ApplyDialog open={app.applyOpen} summary={app.applySummary} onOpenChange={app.setApplyOpen}
        onConfirm={() => void app.handleApplyConfirm()} />

      {release.openOffer && (
        <Modal open onOpenChange={(open) => { if (!open) release.closeUpdate(); }}>
          <Portal>
            <Overlay className="fixed inset-0 z-50 bg-black/65" />
            <ModalContent
              className="fixed inset-x-4 top-1/2 z-50 mx-auto max-h-[calc(100dvh-2rem)] max-w-[680px] -translate-y-1/2 overflow-y-auto rounded-xl"
              onPointerDownOutside={(event) => event.preventDefault()}
            >
              <ModalTitle className="sr-only">Обновление Fracture</ModalTitle>
              <ModalDescription className="sr-only">Сведения о новой версии и установка обновления.</ModalDescription>
              <UpdateAvailableView variant="desktop" installedVersion={version ?? "—"} offer={release.openOffer}
                onRemindLater={() => { if (release.openOffer) release.remindLater(release.openOffer.version); }}
                onSkipVersion={release.skipVersion} />
            </ModalContent>
          </Portal>
        </Modal>
      )}
    </div>
  );
}
