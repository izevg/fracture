import type { StorybookConfig } from "@storybook/react-vite";

const config: StorybookConfig = {
  framework: "@storybook/react-vite",
  stories: ["../src/platforms/**/*.stories.tsx"],
  addons: ["@storybook/addon-vitest"],
};

export default config;
