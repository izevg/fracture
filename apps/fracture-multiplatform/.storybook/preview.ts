import type { Preview } from "@storybook/react-vite";
import { createElement } from "react";
import { sb } from "storybook/test";

import { NeoThemeProvider } from "@/design-system/neo/NeoThemeProvider";
import "../src/index.css";

sb.mock(import("../src/shared/ipc/tauri.ts"));

const preview: Preview = {
  decorators: [(Story) => createElement(NeoThemeProvider, null, createElement(Story))],
};

export default preview;
