import type { Meta, StoryObj } from "@storybook/react-vite";
import { expect, screen, within } from "storybook/test";

import { __setMockSupportedModes } from "@/shared/ipc/mock";

import { DesktopStoryCanvas, mockDesktopStory } from "./fixtures/DesktopStoryCanvas";

const meta = {
  title: "Desktop/Connection mode",
  parameters: { layout: "fullscreen" },
  render: () => <DesktopStoryCanvas screen="connection">{() => null}</DesktopStoryCanvas>,
  beforeEach() { mockDesktopStory(); },
} satisfies Meta;

export default meta;
type Story = StoryObj<typeof meta>;

export const ReconnectConfirmation: Story = {
  play: async ({ canvas, userEvent }) => {
    await expect(await canvas.findByRole("button", { name: /Сервис.*OK/ })).toBeVisible();
    await userEvent.click(canvas.getByText("TUN", { exact: true }));
    const dialog = await screen.findByRole("dialog", { name: "Переподключиться в режиме TUN?" });
    await userEvent.click(within(dialog).getByRole("button", { name: "Отмена" }));
    await expect(canvas.getByRole("radio", { name: "Прокси", checked: true })).toBeChecked();
    await expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  },
};

export const ProxyOnly: Story = {
  beforeEach() { __setMockSupportedModes(["proxy"]); },
  play: async ({ canvas }) => {
    await expect(await canvas.findByRole("button", { name: /Сервис.*OK/ })).toBeVisible();
    await expect(canvas.getByRole("radio", { name: "TUN" })).toBeDisabled();
  },
};
