import type { Meta, StoryObj } from "@storybook/react-vite";
import { expect, screen, within } from "storybook/test";

import { DesktopSubscriptionsScreen } from "@/platforms/desktop/screens";
import { DesktopStoryCanvas, mockDesktopStory } from "@/platforms/desktop/stories/fixtures/DesktopStoryCanvas";

const meta = {
  title: "Desktop/Servers and subscriptions",
  parameters: { layout: "fullscreen" },
  render: () => <DesktopStoryCanvas screen="subscriptions">{(app) => <DesktopSubscriptionsScreen {...app} />}</DesktopStoryCanvas>,
  beforeEach() { mockDesktopStory(); },
} satisfies Meta;

export default meta;
type Story = StoryObj<typeof meta>;

export const Configured: Story = {
  play: async ({ canvas, userEvent }) => {
    await expect(await canvas.findByRole("heading", { name: /Серверы подписки/ })).toBeVisible();
    await expect(canvas.getByText("Стандартный", { exact: true })).toBeVisible();
    await userEvent.click(canvas.getByRole("button", { name: "Заменить" }));
    const dialog = await screen.findByRole("dialog", { name: "Заменить подписку" });
    await expect(within(dialog).getByLabelText("URL подписки")).toBeVisible();
    await userEvent.click(within(dialog).getByRole("button", { name: "Отмена" }));
    await userEvent.click(canvas.getByRole("button", { name: "Удалить" }));
    await expect(await screen.findByRole("dialog", { name: "Удалить подписку?" })).toBeVisible();
    await userEvent.click(screen.getByRole("button", { name: "Отмена" }));
  },
};

export const Empty: Story = {
  beforeEach() { mockDesktopStory("no-subscription"); },
  play: async ({ canvas, userEvent }) => {
    await userEvent.click(canvas.getByRole("button", { name: "Добавить" }));
    const dialog = await screen.findByRole("dialog", { name: "Добавить подписку или сервер" });
    await userEvent.click(within(dialog).getByRole("button", { name: "Импортировать локальный файл" }));
    await expect(within(dialog).getByLabelText("Путь к локальному файлу")).toBeVisible();
    await userEvent.click(within(dialog).getByRole("button", { name: "Отмена" }));
  },
};
