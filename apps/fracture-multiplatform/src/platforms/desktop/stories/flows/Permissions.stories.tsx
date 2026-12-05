import type { Meta, StoryObj } from "@storybook/react-vite";
import { expect, fn, mocked } from "storybook/test";

import { PermissionsView } from "@/features/permissions";
import { getDesktopPermissionsStatus, openMacosSettings } from "@/shared/ipc/tauri";

const meta = {
  title: "Desktop/Permissions and security",
  component: PermissionsView,
  args: { variant: "desktop", onContinue: fn() },
  decorators: [(Story) => <div className="grid min-h-dvh place-items-center bg-surface p-5"><Story /></div>],
  parameters: { layout: "fullscreen" },
  beforeEach() {
    mocked(getDesktopPermissionsStatus).mockResolvedValue({
      platform: "macos", service_installed: true, service_needs_approval: true,
      service_version_mismatch: false, tun_capable: false, kill_switch_capable: false,
    });
    mocked(openMacosSettings).mockResolvedValue(undefined);
  },
} satisfies Meta<typeof PermissionsView>;

export default meta;

export const MacOS: StoryObj<typeof meta> = {
  play: async ({ canvas, userEvent }) => {
    await userEvent.click(await canvas.findByRole("button", { name: "Kill Switch (Firewall)" }));
    await expect(openMacosSettings).toHaveBeenCalledWith("firewall");
  },
};
