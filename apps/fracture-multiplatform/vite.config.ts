import path from "node:path";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";
import { defineConfig } from "vitest/config";

const host = process.env.TAURI_DEV_HOST;
const mockIpcEnabled = process.env.VITE_MOCK_IPC === "true";

export default defineConfig(({ command }) => {
  const isBuild = command === "build";
  // Mock IPC only for serve (dev:web). Prod build always folds __MOCK_IPC__ to false.
  const mockIpcDefine = !isBuild && mockIpcEnabled;

  return {
    plugins: [tailwindcss(), react()],
    define: {
      __MOCK_IPC__: JSON.stringify(mockIpcDefine),
    },
    clearScreen: false,
    server: {
      port: 1420,
      strictPort: true,
      host: host || false,
      hmr: host ? { protocol: "ws", host, port: 1421 } : undefined,
      watch: {
        ignored: ["**/src-tauri/**"],
      },
    },
    envPrefix: ["VITE_", "TAURI_"],
    resolve: {
      alias: {
        "@": path.resolve(__dirname, "./src"),
        // Prod: rewrite mock module to empty stub so chunk name has no "mock".
        ...(isBuild
          ? {
              [path.resolve(__dirname, "./src/shared/ipc/mock.ts")]: path.resolve(
                __dirname,
                "./src/shared/ipc/fixtures/empty.ts",
              ),
            }
          : {}),
      },
    },
    build: {
      target:
        process.env.TAURI_ENV_PLATFORM === "windows" ? "chrome105" : "safari13",
      minify: !process.env.TAURI_ENV_DEBUG ? "esbuild" : false,
      sourcemap: Boolean(process.env.TAURI_ENV_DEBUG),
    },
    test: {
      environment: "jsdom",
      globals: true,
      include: ["src/**/*.test.ts", "src/**/*.test.tsx"],
    },
  };
});
