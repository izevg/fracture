import type { Meta, StoryObj } from "@storybook/react-vite";
import { expect } from "storybook/test";

import { DesktopSetupWizardScreen } from "@/platforms/desktop/screens";
import { DesktopStoryCanvas, mockDesktopStory } from "@/platforms/desktop/stories/fixtures/DesktopStoryCanvas";
import type { WizardStepId } from "@/types";

const meta = {
  title: "Desktop/Setup wizard",
  parameters: { layout: "fullscreen" },
  args: { step: "profile" },
  render: ({ step }) => (
    <DesktopStoryCanvas screen="setup-wizard">
      {(app) => <DesktopSetupWizardScreen {...app} onboardingViewStep={step} />}
    </DesktopStoryCanvas>
  ),
  beforeEach() { mockDesktopStory("configured-offline"); },
} satisfies Meta<{ step: WizardStepId }>;

export default meta;
type Story = StoryObj<typeof meta>;

export const ServerSelection: Story = {
  play: async ({ canvas }) => {
    await expect(await canvas.findByText("Системный сервис запущен")).toBeVisible();
    await expect(canvas.getByRole("button", { name: "Проверить связь" })).toBeEnabled();
  },
};

export const ImportSubscription: Story = {
  args: { step: "subscription" },
  beforeEach() { mockDesktopStory("no-subscription"); },
  play: async ({ canvas }) => {
    await expect(await canvas.findByLabelText("URL подписки")).toBeVisible();
  },
};

export const QuickCheck: Story = {
  args: { step: "connect" },
  play: async ({ canvas, userEvent }) => {
    const check = canvas.getByRole("button", { name: "Быстрая проверка" });
    await expect(check).toBeEnabled();
    await userEvent.click(check);
    await expect(await canvas.findByRole("button", { name: "Повторить проверку" })).toBeVisible();
  },
};
