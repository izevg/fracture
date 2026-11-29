import type { Meta, StoryObj } from "@storybook/react-vite";
import { expect, fn } from "storybook/test";

import { MacosServiceUpgradeBanner } from "@/design-system/neo";
import type { MacosServiceFreshnessView } from "@/types";

const appBuild = { version: "1.2.1", git_sha: "b6eaed8" };
const fresh = {
  app_build: appBuild,
  service_build: appBuild,
  install_kind: "signed",
  stale: false,
  bundled_service_mtime_ms: null,
  installed_service_mtime_ms: null,
} satisfies MacosServiceFreshnessView;

const mismatch = {
  ...fresh,
  service_build: { version: "1.2.0", git_sha: "5b1e76b" },
};

const meta = {
  title: "Desktop/macOS service banner",
  component: MacosServiceUpgradeBanner,
  args: { freshness: mismatch, onUpgrade: fn() },
} satisfies Meta<typeof MacosServiceUpgradeBanner>;

export default meta;
type Story = StoryObj<typeof meta>;

export const Fresh: Story = {
  args: { freshness: fresh },
  play: async ({ canvas }) => {
    await expect(canvas.queryByRole("status")).not.toBeInTheDocument();
  },
};

export const BuildMismatch: Story = {
  play: async ({ args, canvas, userEvent }) => {
    await expect(canvas.getByRole("status")).toBeVisible();
    await expect(canvas.getAllByRole("button")).toHaveLength(1);
    await userEvent.click(canvas.getByRole("button", { name: "Обновить службу" }));
    await expect(args.onUpgrade).toHaveBeenCalledTimes(1);
  },
};

export const Busy: Story = {
  args: { busy: true },
  play: async ({ canvas }) => {
    await expect(canvas.getByRole("button", { name: "Обновить службу" })).toBeDisabled();
  },
};
