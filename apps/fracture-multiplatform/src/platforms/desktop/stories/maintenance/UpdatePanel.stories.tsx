import type { Meta, StoryObj } from "@storybook/react-vite";
import { expect, mocked } from "storybook/test";

import { UpdatePanel } from "@/features/settings";
import {
  checkDesktopUpdate,
  getAutomaticUpdateChecks,
  installDesktopUpdate,
  openExternalUrl,
  openDesktopReleases,
} from "@/shared/ipc/tauri";
import type { DesktopUpdate } from "@/types";

const offer = {
  status: "available",
  version: "1.2.1",
  notes: [
    "## Исправления",
    "",
    "- Повышена надёжность **обновления приложения**.",
    "- Улучшена читаемость кнопок.",
    "",
    "[Список релизов](https://github.com/izevg/fracture/releases)",
  ].join("\n"),
  can_install: true,
  staged: false,
} satisfies DesktopUpdate;

const meta = {
  title: "Desktop/Updates",
  component: UpdatePanel,
  beforeEach() {
    mocked(getAutomaticUpdateChecks).mockResolvedValue(false);
    mocked(checkDesktopUpdate).mockResolvedValue(offer);
    mocked(installDesktopUpdate).mockResolvedValue(undefined);
    mocked(openDesktopReleases).mockResolvedValue(undefined);
    mocked(openExternalUrl).mockResolvedValue(undefined);
  },
} satisfies Meta<typeof UpdatePanel>;

export default meta;
type Story = StoryObj<typeof meta>;

export const Available: Story = {
  args: { automaticOffer: offer },
  play: async ({ canvas, userEvent }) => {
    await expect(canvas.getByRole("heading", { name: "Доступна версия 1.2.1" })).toBeVisible();
    const heading = canvas.getByRole("heading", { name: "Исправления", level: 4 });
    await expect(heading).not.toBeVisible();
    await userEvent.click(canvas.getByText("Что изменилось"));
    await expect(heading).toBeVisible();
    await expect(canvas.getAllByRole("listitem")).toHaveLength(2);
    await userEvent.click(canvas.getByRole("link", { name: "Список релизов" }));
    await expect(openExternalUrl).toHaveBeenCalledWith("https://github.com/izevg/fracture/releases");
  },
};

export const ManualCheckAndInstall: Story = {
  play: async ({ canvas, userEvent }) => {
    await userEvent.click(canvas.getByRole("button", { name: "Проверить обновления" }));
    await userEvent.click(await canvas.findByRole("button", { name: "Скачать и установить" }));
    await expect(canvas.getByRole("status")).toHaveTextContent("Обновление передано установщику.");
    await expect(installDesktopUpdate).toHaveBeenCalledTimes(1);
    await expect(installDesktopUpdate).toHaveBeenCalledWith("1.2.1");
  },
};

export const ManualDownload: Story = {
  args: { automaticOffer: { ...offer, can_install: false } },
  play: async ({ canvas, userEvent }) => {
    await expect(canvas.getByText("Для этой установки загрузите пакет на GitHub.")).toBeVisible();
    await expect(canvas.queryByRole("button", { name: "Скачать и установить" })).not.toBeInTheDocument();
    await userEvent.click(canvas.getByRole("button", { name: "Релизы на GitHub" }));
    await expect(openDesktopReleases).toHaveBeenCalledTimes(1);
  },
};

export const AndroidStaged: Story = {
  args: { automaticOffer: { ...offer, staged: true }, isAndroid: true },
  play: async ({ canvas }) => {
    await expect(canvas.getByText("Пакет скачан и проверен.")).toBeVisible();
    await expect(canvas.getByText("Подтвердите установку в системном окне Android.")).toBeVisible();
    await expect(canvas.getByRole("button", { name: "Установить и перезапустить" })).toBeEnabled();
  },
};
