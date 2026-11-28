import { storybookTest } from "@storybook/addon-vitest/vitest-plugin";
import { playwright } from "@vitest/browser-playwright";
import { fileURLToPath } from "node:url";
import { defineConfig } from "vitest/config";

import appConfig from "../vite.config";

export default defineConfig((env) => {
  const { plugins, resolve } = appConfig(env);

  return {
    plugins: [
      ...(plugins ?? []),
      storybookTest({
        configDir: fileURLToPath(new URL(".", import.meta.url)),
        storybookScript: "pnpm storybook --no-open",
      }),
    ],
    resolve,
    test: {
      name: "storybook",
      browser: {
        enabled: true,
        provider: playwright(),
        headless: true,
        instances: [{ browser: "chromium" }],
        screenshotFailures: false,
      },
    },
  };
});
