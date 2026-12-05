import type { Meta, StoryObj } from "@storybook/react-vite";
import { expect } from "storybook/test";

import { DesktopAdvancedScreen } from "@/platforms/desktop/screens";
import { DesktopStoryCanvas, mockDesktopStory, releaseOffer } from "@/platforms/desktop/stories/fixtures/DesktopStoryCanvas";

const meta = {
  title: "Desktop/Settings and diagnostics",
  parameters: { layout: "fullscreen" },
  render: () => <DesktopStoryCanvas screen="advanced">
    {(app) => <DesktopAdvancedScreen {...app} automaticUpdate={releaseOffer} onOpenUpdate={() => {}} />}
  </DesktopStoryCanvas>,
  beforeEach() { mockDesktopStory(); },
} satisfies Meta;

export default meta;

export const Connected: StoryObj<typeof meta> = {
  play: async ({ canvas }) => {
    await expect(await canvas.findByText(/соединение установлено/)).toBeVisible();
    await expect(canvas.getByText("XRAY_LOG_STREAM")).toBeVisible();
    await expect(canvas.getByRole("button", { name: "Права и защита" })).toBeVisible();
  },
};
