import { playwright } from "@vitest/browser-playwright";
import { defineConfig } from "vitest/config";

import appConfig from "../vite.config";

export default defineConfig((env) => {
  const { plugins, resolve } = appConfig(env);

  return {
    plugins,
    resolve,
    test: {
      name: "browser",
      include: ["src/**/*.browser.tsx"],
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
