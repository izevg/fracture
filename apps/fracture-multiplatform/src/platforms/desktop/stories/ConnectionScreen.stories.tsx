import type { Meta, StoryObj } from "@storybook/react-vite";
import { expect } from "storybook/test";

import { DesktopConnectionScreen } from "@/platforms/desktop/screens";

import { DesktopStoryCanvas, mockDesktopStory } from "./fixtures/DesktopStoryCanvas";

const meta = {
  title: "Desktop/Connection screen",
  parameters: { layout: "fullscreen" },
  render: () => (
    <DesktopStoryCanvas screen="connection">
      {(app) => <DesktopConnectionScreen {...app} shellHeading />}
    </DesktopStoryCanvas>
  ),
  beforeEach() { mockDesktopStory(); },
} satisfies Meta;

export default meta;

export const Connected: StoryObj<typeof meta> = {
  play: async ({ canvas }) => {
    await expect(await canvas.findByRole("button", { name: "Отключить" })).toBeVisible();
    await expect(canvas.getByRole("heading", { name: "Телеметрия сессии" })).toBeVisible();
    await expect(canvas.getByRole("heading", { name: "Активные правила" })).toBeVisible();
    await expect(canvas.queryByText("XRAY_LOG_STREAM")).not.toBeInTheDocument();
  },
};

export const Offline: StoryObj<typeof meta> = {
  beforeEach() { mockDesktopStory("configured-offline"); },
  play: async ({ canvas }) => {
    await expect(await canvas.findByRole("button", { name: "Подключить" })).toBeEnabled();
  },
};
