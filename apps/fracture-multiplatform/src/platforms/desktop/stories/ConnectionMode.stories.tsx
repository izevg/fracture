import type { Meta, StoryObj } from "@storybook/react-vite";
import { useState, type ComponentProps } from "react";
import { expect, screen, within } from "storybook/test";

import { ConnectionModeSwitch } from "@/features/connection";
import type { ConnectionMode } from "@/types";

type FixtureProps = Pick<ComponentProps<typeof ConnectionModeSwitch>, "supportedModes">;

function ConnectedModeFixture({ supportedModes }: FixtureProps) {
  const [mode, setMode] = useState<ConnectionMode>("proxy");
  const [pendingMode, setPendingMode] = useState<ConnectionMode | null>(null);

  return (
    <ConnectionModeSwitch
      mode={mode}
      activeMode={mode}
      supportedModes={supportedModes}
      pendingMode={pendingMode}
      onSelect={(nextMode) => {
        if (nextMode !== mode) setPendingMode(nextMode);
      }}
      onCancel={() => setPendingMode(null)}
      onConfirm={() => {
        if (pendingMode) setMode(pendingMode);
        setPendingMode(null);
      }}
    />
  );
}

const meta = {
  title: "Desktop/Connection mode",
  component: ConnectedModeFixture,
} satisfies Meta<typeof ConnectedModeFixture>;

export default meta;
type Story = StoryObj<typeof meta>;

export const ReconnectConfirmation: Story = {
  args: { supportedModes: ["proxy", "tunnel"] },
  play: async ({ canvas, userEvent }) => {
    await userEvent.click(canvas.getByRole("radio", { name: "Туннель" }));
    const dialog = await screen.findByRole("dialog", { name: /Переподключиться в режиме Туннель/ });
    await userEvent.click(within(dialog).getByRole("button", { name: "Отмена" }));

    await expect(canvas.getByRole("radio", { name: "Прокси", checked: true })).toBeVisible();
    await expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  },
};

export const ProxyOnly: Story = {
  args: { supportedModes: ["proxy"] },
  play: async ({ canvas }) => {
    await expect(canvas.getByRole("radio", { name: "Туннель" })).toHaveAttribute("aria-disabled", "true");
  },
};
