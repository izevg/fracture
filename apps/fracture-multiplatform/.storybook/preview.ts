import type { Preview } from "@storybook/react-vite";
import { createElement } from "react";

import { NeoThemeProvider } from "@/design-system/neo/NeoThemeProvider";
import "../src/index.css";

const preview: Preview = {
  decorators: [(Story) => createElement(NeoThemeProvider, null, createElement(Story))],
};

export default preview;
