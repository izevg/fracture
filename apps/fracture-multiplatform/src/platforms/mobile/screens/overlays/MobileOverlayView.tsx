import { NeoButton } from "@/design-system/neo";
import { PermissionsView } from "@/features/permissions";
import { UpdateAvailableView, WhatsNewView } from "@/features/settings";
import { TvQrPairingPanel } from "@/platforms/mobile/screens/tv/TvQrPairingPanel";
import type { MobileOverlay, MobileVariant } from "@/platforms/mobile/state/navigation";
import type { UseMobileAppReturn } from "@/platforms/mobile/useMobileApp";
import appPackage from "@/../package.json";
import { MobileLogPanel } from "./MobileLogPanel";

export function MobileOverlayView({ app, overlay, variant }: { app: UseMobileAppReturn; overlay: MobileOverlay; variant: MobileVariant }) {
  switch (overlay.kind) {
    case "permissions":
      return <PermissionsView variant={variant} onContinue={app.closeOverlay} />;
    case "logs":
      return <MobileLogPanel app={app} readOnly />;
    case "pairing":
      return (
        <div className="mx-auto grid w-full max-w-3xl">
          <TvQrPairingPanel key={overlay.mode} mode={overlay.mode} onReceive={app.receiveTvPairing} onComplete={app.closeOverlay} />
        </div>
      );
    case "update": {
      const offer = overlay.offer;
      function dismissVersion(version: string) {
        app.update.skip(version);
        app.closeOverlay();
      }
      return (
        <>
          <UpdateAvailableView
            variant={variant}
            isAndroid
            offer={offer}
            installedVersion={appPackage.version}
            onRemindLater={() => {
              app.update.dismiss(offer.version);
              app.closeOverlay();
            }}
            onSkipVersion={dismissVersion}
          />
          {variant !== "tablet" && (
            <NeoButton variant="ghost" className="self-center" onClick={() => dismissVersion(offer.version)}>Пропустить эту версию</NeoButton>
          )}
        </>
      );
    }
    case "whats-new":
      return <WhatsNewView
        variant={variant}
        installed={!overlay.offer}
        version={overlay.offer?.version ?? appPackage.version}
        notes={overlay.offer?.notes ?? ""}
        buildNumber={overlay.offer?.build_number}
        xrayVersion={overlay.offer?.xray_version ?? app.runtime?.xray_version}
        onContinue={overlay.offer ? app.closeOverlay : () => app.navigateTo("connection")}
        onOpenSettings={() => app.navigateTo("advanced")}
      />;
  }
}
