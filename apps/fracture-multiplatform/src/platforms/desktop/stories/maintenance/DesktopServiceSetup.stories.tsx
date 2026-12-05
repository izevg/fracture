import type { Meta, StoryObj } from "@storybook/react-vite";
import { expect, fn } from "storybook/test";

import { DesktopServiceSetup } from "@/platforms/desktop/screens/setup/DesktopServiceSetup";
import type { MacosDaemonRegistrationView, MacosServiceFreshnessView } from "@/types";

const daemon = {
  status: "enabled", plist_name: "io.fracture.service.plist", message: "Фоновая служба доступна.",
} satisfies MacosDaemonRegistrationView;
const appBuild = { version: "1.2.0", git_sha: "b6eaed8" };
const fresh = {
  app_build: appBuild, service_build: appBuild, install_kind: "signed", stale: false,
  bundled_service_mtime_ms: null, installed_service_mtime_ms: null,
} satisfies MacosServiceFreshnessView;

const meta = {
  title: "Desktop/Service setup",
  component: DesktopServiceSetup,
  decorators: [(Story) => <div className="grid min-h-dvh place-items-center bg-surface p-5"><Story /></div>],
  parameters: { layout: "fullscreen" },
  args: {
    isMac: true, isWin: false, busy: false, ready: false, error: null, macosDaemon: daemon,
    macosServiceFreshness: null, registerMacosDaemon: fn(), installUnsignedMacosDaemon: fn(),
    upgradeMacosService: fn(), openMacosLoginItems: fn().mockResolvedValue(undefined),
    openWindowsServices: fn(), openLogs: fn(), retryBootstrap: fn(), handleUnregisterMacosDaemon: fn(),
  },
} satisfies Meta<typeof DesktopServiceSetup>;

export default meta;
type Story = StoryObj<typeof meta>;

export const Stale: Story = {
  args: {
    macosServiceFreshness: { ...fresh, stale: true, service_build: { version: "1.1.0", git_sha: "7a66a87" } },
    error: "Запрос прав администратора отменён.",
  },
  play: async ({ args, canvas, userEvent }) => {
    await expect(canvas.getByRole("alert")).toHaveTextContent("Запрос прав администратора отменён");
    await expect(canvas.getByRole("cell", { name: /1\.1\.0/ })).toBeVisible();
    await userEvent.click(canvas.getByRole("button", { name: "Обновить службу" }));
    await expect(args.upgradeMacosService).toHaveBeenCalledTimes(1);
  },
};

export const Approval: Story = {
  args: { macosDaemon: { ...daemon, status: "requires_approval" } },
  play: async ({ args, canvas, userEvent }) => {
    await userEvent.click(canvas.getByRole("button", { name: "Открыть Login Items" }));
    await expect(args.openMacosLoginItems).toHaveBeenCalledTimes(1);
    await userEvent.click(canvas.getByRole("button", { name: "Проверить снова" }));
    await expect(args.retryBootstrap).toHaveBeenCalledTimes(1);
  },
};

export const Missing: Story = {
  args: { macosDaemon: { ...daemon, status: "not_registered" } },
  play: async ({ args, canvas, userEvent }) => {
    await userEvent.click(canvas.getByRole("button", { name: "Установить службу" }));
    await expect(args.installUnsignedMacosDaemon).toHaveBeenCalledTimes(1);
  },
};

export const Ready: Story = {
  args: { macosServiceFreshness: fresh, ready: true },
  play: async ({ canvas }) => {
    await expect(canvas.getByRole("heading", { name: "Системный сервис работает" })).toBeVisible();
  },
};
