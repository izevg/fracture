import { defineConfig } from "vitest/config";

import unitConfig from "./vite.config";

export default defineConfig((env) => {
  // @storybook/addon-vitest sets this flag when discovering projects for its test panel.
  if (process.env.VITEST_STORYBOOK === "true") {
    return { test: { projects: ["./.storybook/vitest.config.ts"] } };
  }

  return unitConfig(env);
});
