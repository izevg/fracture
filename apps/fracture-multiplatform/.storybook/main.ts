import type { StorybookConfig } from "@storybook/react-vite";

const config: StorybookConfig = {
  framework: "@storybook/react-vite",
  stories: ["../src/platforms/desktop/stories/**/*.stories.tsx"],
  addons: ["@storybook/addon-vitest"],
};

export default config;
