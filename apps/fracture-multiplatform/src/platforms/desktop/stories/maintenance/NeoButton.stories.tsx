import type { Meta, StoryObj } from "@storybook/react-vite";
import { expect, fn } from "storybook/test";

import { NeoButton } from "@/design-system/neo";

const meta = {
  title: "Design system/NeoButton",
  component: NeoButton,
} satisfies Meta<typeof NeoButton>;

export default meta;

export const BlueAction: StoryObj<typeof meta> = {
  args: {
    variant: "secondary",
    children: "Релизы на GitHub",
    className: "min-h-11",
    onClick: fn(),
  },
  play: async ({ args, canvas, userEvent }) => {
    await userEvent.click(canvas.getByRole("button", { name: "Релизы на GitHub" }));
    await expect(args.onClick).toHaveBeenCalledTimes(1);
  },
};
