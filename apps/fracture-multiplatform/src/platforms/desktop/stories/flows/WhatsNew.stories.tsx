import type { Meta, StoryObj } from "@storybook/react-vite";
import { expect, fn } from "storybook/test";

import { WhatsNewView } from "@/features/settings";
import { releaseOffer } from "@/platforms/desktop/stories/fixtures/DesktopStoryCanvas";

const meta = {
  title: "Desktop/What's new",
  component: WhatsNewView,
  args: {
    variant: "desktop", version: releaseOffer.version, notes: releaseOffer.notes, buildNumber: releaseOffer.build_number,
    xrayVersion: releaseOffer.xray_version, releaseDate: "Декабрь 2026", onContinue: fn(), onOpenSettings: fn(),
  },
  decorators: [(Story) => <div className="grid min-h-dvh place-items-center bg-surface p-5"><Story /></div>],
  parameters: { layout: "fullscreen" },
} satisfies Meta<typeof WhatsNewView>;

export default meta;

export const Installed: StoryObj<typeof meta> = {
  play: async ({ canvas }) => {
    await expect(canvas.getByRole("heading", { name: "Что нового в Fracture v1.3.0" })).toBeVisible();
    await expect(canvas.getByText("[Новое]", { exact: true })).toBeVisible();
    await expect(canvas.getByText("[Улучшено]", { exact: true })).toBeVisible();
    await expect(canvas.getByText("[Исправлено]", { exact: true })).toBeVisible();
  },
};
