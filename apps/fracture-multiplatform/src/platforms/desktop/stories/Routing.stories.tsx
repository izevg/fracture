import type { Meta, StoryObj } from "@storybook/react-vite";
import { expect, fn, mocked } from "storybook/test";

import { DesktopRoutingScreen } from "@/platforms/desktop/screens";
import { getRules } from "@/shared/ipc/tauri";

import { DesktopStoryCanvas, mockDesktopStory } from "./fixtures/DesktopStoryCanvas";

const meta = {
  title: "Desktop/Routing",
  parameters: { layout: "fullscreen" },
  beforeEach() {
    mockDesktopStory();
    mocked(getRules).mockResolvedValue({
      whitelist: [],
      bypass: [{ id: "bank", kind: "domain", value: "*.tbank.ru", comment: null, enabled: true }],
    });
  },
  args: { onSave: fn(), isWin: false },
  render: ({ onSave, isWin }) => (
    <DesktopStoryCanvas screen="routing">
      {(app) => <DesktopRoutingScreen {...app} isWin={isWin} isMac={!isWin}
        routingRulesAvailable={app.hasInstalledSubscription}
        handleSaveNetwork={async () => { onSave(app.networkDraft); }} />}
    </DesktopStoryCanvas>
  ),
} satisfies Meta<{ onSave: (draft: unknown) => void; isWin: boolean }>;

export default meta;
type Story = StoryObj<typeof meta>;

export const MacOS: Story = {
  play: async ({ canvas, userEvent }) => {
    await userEvent.click(await canvas.findByRole("button", { name: /Локальные сети/ }));
    await userEvent.click(canvas.getByRole("tab", { name: "IP/CIDR" }));
    await expect(canvas.getByText("192.168.0.0/16", { exact: true })).toBeVisible();
    await userEvent.click(canvas.getByRole("button", { name: "Удалить правило 192.168.0.0/16" }));
    await expect(canvas.queryByText("192.168.0.0/16", { exact: true })).not.toBeInTheDocument();
    await expect(canvas.getByRole("button", { name: "Применить правила" })).toBeEnabled();
  },
};

export const Windows: Story = {
  args: { isWin: true },
  play: async ({ args, canvas, userEvent }) => {
    const winHttp = await canvas.findByRole("switch", { name: "Управлять прокси WinHTTP" });
    await expect(winHttp).toBeChecked();
    await userEvent.click(winHttp);
    await userEvent.click(canvas.getByRole("button", { name: "Сохранить сеть" }));
    await expect(args.onSave).toHaveBeenCalledWith(expect.objectContaining({ manage_winhttp: false }));
  },
};

export const NoSubscription: Story = {
  beforeEach() { mockDesktopStory("no-subscription"); },
  play: async ({ canvas }) => {
    await expect(await canvas.findByRole("button", { name: "Открыть серверы" })).toBeVisible();
  },
};
