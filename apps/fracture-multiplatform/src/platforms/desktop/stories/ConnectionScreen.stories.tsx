import type { Meta, StoryObj } from "@storybook/react-vite";
import { expect, fn } from "storybook/test";

import { DesktopConnectionScreen } from "@/platforms/desktop/screens/main/DesktopConnectionScreen";
import { getDesktopFixture } from "@/shared/ipc/fixtures/desktop";

const { config, status } = getDesktopFixture("connected");
const meta = {
  title: "Desktop/Connection screen",
  component: DesktopConnectionScreen,
  args: {
    status,
    snapshot: status.snapshot,
    meta: config.subscription_metadata,
    displayError: null,
    isRecovering: false,
    bootstrapError: null,
    isConnected: true,
    busy: false,
    connectionPhase: "connected",
    connectionBusy: false,
    connectionPolicy: { disabled: false, intent: "stop" },
    handleConnectionToggle: fn(),
    relayFallback: {
      enabled: false,
      ready: true,
      saving: false,
      disabled: true,
      showOffer: false,
      setEnabled: fn(),
      retry: fn(),
      dismiss: fn(),
      beginAttempt: fn(),
      reportFailure: fn(),
    },
    navigateToSetupWizard: fn(),
    capabilities: config.subscription_metadata?.capabilities ?? null,
    selectedProfileTag: config.selected_profile_tag ?? null,
    profileSelectionNotice: null,
    selectProfile: fn(),
    hasInstalledSubscription: true,
    setActiveScreen: fn(),
    connectionMode: "proxy",
    supportedModes: ["proxy", "tunnel"],
    modeNotice: null,
    pendingConnectionMode: null,
    modeSwitching: false,
    requestConnectionMode: fn(),
    confirmConnectionMode: fn(),
    cancelConnectionMode: fn(),
    openSubscriptionsWithLocalFile: fn(),
  },
} satisfies Meta<typeof DesktopConnectionScreen>;

export default meta;

export const Connected: StoryObj<typeof meta> = {
  play: async ({ canvas, canvasElement }) => {
    await expect(canvas.getByRole("button", { name: "Подключено", pressed: true })).toBeVisible();

    // These effects trigger paint when animated. Verify the browser's cascade
    // keeps them finite on the connected screen.
    const effects = [
      [".neo-animate-pulse-glow", "neo-pulse-glow"],
      [".neo-status-pulse", "neo-status-pulse"],
      [".neo-terminal-cursor-pulse", "neo-terminal-cursor-pulse"],
      [".neo-topology-line", "neo-topology-dash"],
    ];
    for (const [selector, animationName] of effects) {
      const elements = Array.from(canvasElement.querySelectorAll(selector));
      await expect(elements.length, selector).toBeGreaterThan(0);
      for (const element of elements) {
        const style = getComputedStyle(element);
        await expect(style.animationName, selector).toBe(animationName);
        await expect(style.animationIterationCount, selector).toBe("1");
      }
    }
  },
};
