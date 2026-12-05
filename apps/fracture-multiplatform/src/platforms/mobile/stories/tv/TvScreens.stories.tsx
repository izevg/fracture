import type { Meta, StoryObj } from "@storybook/react-vite";
import { MobileScreenStory, setupMobileStory, updateOffer } from "../fixtures/MobileScreenStory";

const meta = {
  title: "Android TV/Screens",
  component: MobileScreenStory,
  args: { variant: "tv", screen: "connection" },
  beforeEach: setupMobileStory,
  parameters: {
    layout: "fullscreen",
    viewport: {
      options: { fracture: { name: "Android TV 1280 × 720", styles: { width: "1280px", height: "720px" } } },
    },
  },
  globals: { viewport: { value: "fracture", isRotated: false } },
} satisfies Meta<typeof MobileScreenStory>;

export default meta;
type Story = StoryObj<typeof meta>;

export const Connection: Story = {};
export const Servers: Story = { args: { screen: "subscriptions" } };
export const Routing: Story = { args: { screen: "routing" } };
export const Settings: Story = { args: { screen: "advanced" } };
export const Permissions: Story = { args: { screen: "advanced", overlay: { kind: "permissions" } } };
export const UpdateAvailable: Story = { args: { overlay: { kind: "update", offer: updateOffer } } };
export const WhatsNew: Story = { args: { overlay: { kind: "whats-new", offer: updateOffer } } };
export const TvQrSetup: Story = { args: { screen: "setup-wizard" } };
