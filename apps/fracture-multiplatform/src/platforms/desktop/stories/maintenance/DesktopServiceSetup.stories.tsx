import type { Meta, StoryObj } from "@storybook/react-vite";
import { expect, fn } from "storybook/test";

import {
  DesktopServiceSetup,
  type DesktopServiceSetupProps,
} from "@/platforms/desktop/screens/setup/DesktopServiceSetup";
import type { MacosDaemonRegistrationView, MacosServiceFreshnessView } from "@/types";

const daemon = {
  status: "enabled",
  plist_name: "io.fracture.service.plist",
  message: "Фоновая служба доступна.",
} satisfies MacosDaemonRegistrationView;

const appBuild = { version: "1.2.1", git_sha: "b6eaed8" };
const fresh = {
  app_build: appBuild,
  service_build: appBuild,
  install_kind: "signed",
  stale: false,
  bundled_service_mtime_ms: null,
  installed_service_mtime_ms: null,
} satisfies MacosServiceFreshnessView;

const meta = {
  title: "Desktop/Service setup",
  component: DesktopServiceSetup,
  args: {
    isMac: true,
    isWin: false,
    busy: false,
    ready: false,
    error: null,
    macosDaemon: daemon,
    macosServiceFreshness: null,
    registerMacosDaemon: fn(),
    installUnsignedMacosDaemon: fn(),
    upgradeMacosService: fn(),
    openMacosLoginItems: fn<DesktopServiceSetupProps["openMacosLoginItems"]>().mockResolvedValue(undefined),
    openWindowsServices: fn(),
    openLogs: fn(),
    retryBootstrap: fn(),
    handleUnregisterMacosDaemon: fn(),
  },
} satisfies Meta<typeof DesktopServiceSetup>;

export default meta;
type Story = StoryObj<typeof meta>;
type Canvas = Parameters<NonNullable<Story["play"]>>[0]["canvas"];

async function serviceActions(canvas: Canvas) {
  const details = canvas.getByText("Сведения и диагностика").closest("details");
  await expect(details).toBeInTheDocument();
  await expect(details).not.toHaveAttribute("open");
  await expect(canvas.getByText("Открыть логи")).not.toBeVisible();
  return canvas.queryAllByRole("button").filter((button) => !button.closest("details"));
}

export const Missing: Story = {
  args: { macosDaemon: { ...daemon, status: "not_registered" } },
  play: async ({ args, canvas, userEvent }) => {
    const install = canvas.getByRole("button", { name: "Установить службу" });
    await expect(await serviceActions(canvas)).toEqual([install]);
    await userEvent.click(install);
    await expect(args.installUnsignedMacosDaemon).toHaveBeenCalledTimes(1);
  },
};

export const Approval: Story = {
  args: { macosDaemon: { ...daemon, status: "requires_approval" } },
  play: async ({ args, canvas, userEvent }) => {
    const settings = canvas.getByRole("button", { name: "Открыть системные настройки" });
    await expect(await serviceActions(canvas)).toEqual([settings]);
    await userEvent.click(settings);
    await expect(args.openMacosLoginItems).toHaveBeenCalledTimes(1);

    const check = await canvas.findByRole("button", { name: "Проверить службу" });
    await expect(await serviceActions(canvas)).toEqual([check]);
    await userEvent.click(check);
    await expect(args.retryBootstrap).toHaveBeenCalledTimes(1);
  },
};

export const Stale: Story = {
  args: { macosServiceFreshness: { ...fresh, stale: true } },
  play: async ({ args, canvas, userEvent }) => {
    const upgrade = canvas.getByRole("button", { name: "Обновить службу" });
    await expect(await serviceActions(canvas)).toEqual([upgrade]);
    await userEvent.click(upgrade);
    await expect(args.upgradeMacosService).toHaveBeenCalledTimes(1);
  },
};

export const Ready: Story = {
  args: { macosServiceFreshness: fresh, ready: true },
  play: async ({ canvas }) => {
    await expect(canvas.getByText("Фоновая служба работает. Можно продолжить настройку.")).toBeVisible();
    await expect(await serviceActions(canvas)).toHaveLength(0);
  },
};
