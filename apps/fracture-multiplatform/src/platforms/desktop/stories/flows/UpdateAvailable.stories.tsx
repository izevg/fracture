import type { Meta, StoryObj } from "@storybook/react-vite";
import { expect, fn, mocked } from "storybook/test";

import { UpdateAvailableView } from "@/features/settings";
import { releaseOffer } from "@/platforms/desktop/stories/fixtures/DesktopStoryCanvas";
import { installDesktopUpdate, onUpdateProgress } from "@/shared/ipc/tauri";

const meta = {
  title: "Desktop/Update available",
  component: UpdateAvailableView,
  args: { variant: "desktop", offer: releaseOffer, installedVersion: "1.2.0", onRemindLater: fn(), onSkipVersion: fn() },
  decorators: [(Story) => <div className="grid min-h-dvh place-items-center bg-surface p-5"><Story /></div>],
  parameters: { layout: "fullscreen" },
} satisfies Meta<typeof UpdateAvailableView>;

export default meta;
type Story = StoryObj<typeof meta>;

export const Available: Story = {
  play: async ({ args, canvas, userEvent }) => {
    await userEvent.click(canvas.getByRole("button", { name: "Пропустить эту версию" }));
    await expect(args.onSkipVersion).toHaveBeenCalledWith("1.3.0");
  },
};

export const Downloading: Story = {
  beforeEach() {
    mocked(onUpdateProgress).mockImplementation(async (receive) => {
      receive({ phase: "downloading", percent: 64, downloaded_bytes: 30_976_000, total_bytes: 48_400_000 });
      return () => {};
    });
    mocked(installDesktopUpdate).mockImplementation(() => new Promise(() => {}));
  },
  play: async ({ canvas, userEvent }) => {
    await userEvent.click(canvas.getByRole("button", { name: "Установить и перезапустить" }));
    await expect(await canvas.findByText("64%")).toBeVisible();
  },
};
