import type { Meta, StoryObj } from "@storybook/react-vite";
import { useState, type ComponentProps } from "react";
import { expect, fn } from "storybook/test";

import { DEFAULT_MIXED_PORT } from "@/shared/constants";
import { parseServicesText, servicesToText } from "@/shared/validation";
import type { BypassEntry, NetworkDraft, WhitelistEntry } from "@/types";

import { DesktopRoutingScreen } from "../screens";

type RoutingProps = ComponentProps<typeof DesktopRoutingScreen>;
type FixtureProps = Pick<
  RoutingProps,
  "hasInstalledSubscription" | "isWin" | "setActiveScreen" | "handleApplyClick"
> & {
  onSaveNetwork: (draft: NetworkDraft) => void;
};

function RoutingFixture({
  hasInstalledSubscription,
  isWin,
  setActiveScreen,
  handleApplyClick,
  onSaveNetwork,
}: FixtureProps) {
  const [whitelist, setWhitelist] = useState<WhitelistEntry[]>([]);
  const [bypass, setBypass] = useState<BypassEntry[]>([]);
  const [portError, setPortError] = useState<string | null>(null);
  const [networkDraft, setNetworkDraft] = useState<NetworkDraft>({
    local_port: DEFAULT_MIXED_PORT,
    managed_network_services: ["Wi-Fi"],
    manage_winhttp: false,
  });

  return (
    <DesktopRoutingScreen
      whitelist={whitelist}
      setWhitelist={setWhitelist}
      bypass={bypass}
      setBypass={setBypass}
      networkDraft={networkDraft}
      setNetworkDraft={setNetworkDraft}
      portError={portError}
      setPortError={setPortError}
      busy={false}
      bypassPreview="—"
      isMac={!isWin}
      isWin={isWin}
      servicesToText={servicesToText}
      parseServicesText={parseServicesText}
      handleApplyClick={handleApplyClick}
      handleSaveNetwork={async () => onSaveNetwork(networkDraft)}
      capabilities={null}
      routingRulesAvailable
      hasInstalledSubscription={hasInstalledSubscription}
      setActiveScreen={setActiveScreen}
    />
  );
}

const meta = {
  title: "Desktop/Routing",
  component: RoutingFixture,
  parameters: { layout: "fullscreen" },
  args: {
    hasInstalledSubscription: true,
    isWin: false,
    handleApplyClick: fn<RoutingProps["handleApplyClick"]>().mockResolvedValue(undefined),
    setActiveScreen: fn<RoutingProps["setActiveScreen"]>(),
    onSaveNetwork: fn<FixtureProps["onSaveNetwork"]>(),
  },
} satisfies Meta<typeof RoutingFixture>;

export default meta;
type Story = StoryObj<typeof meta>;

export const Windows: Story = {
  args: { isWin: true },
  play: async ({ args, canvas, userEvent }) => {
    const winHttp = canvas.getByRole("checkbox", { name: /Управлять прокси WinHTTP/ });
    const save = canvas.getByRole("button", { name: "Сохранить сетевые настройки" });

    await userEvent.click(winHttp);
    await userEvent.click(save);

    await expect(winHttp).toBeChecked();
    await expect(args.onSaveNetwork).toHaveBeenCalledTimes(1);
    await expect(args.onSaveNetwork).toHaveBeenCalledWith({
      local_port: DEFAULT_MIXED_PORT,
      managed_network_services: ["Wi-Fi"],
      manage_winhttp: true,
    });
  },
};

export const NoSubscription: Story = {
  args: { hasInstalledSubscription: false },
  play: async ({ args, canvas, userEvent }) => {
    const subscriptions = canvas.getByRole("button", { name: "Открыть подписки" });

    await userEvent.click(subscriptions);

    await expect(args.setActiveScreen).toHaveBeenCalledTimes(1);
    await expect(args.setActiveScreen).toHaveBeenCalledWith("subscriptions");
    await expect(canvas.queryByRole("heading", { name: "Белый список" })).not.toBeInTheDocument();
  },
};

export const MacOS: Story = {
  play: async ({ canvas, userEvent }) => {
    const port = canvas.getByRole("spinbutton", { name: "Локальный порт" });

    await userEvent.clear(port);
    await userEvent.type(port, "0");

    await expect(port).toHaveValue(0);
    await expect(canvas.getByText("Port must be between 1 and 65535")).toBeVisible();
  },
};
