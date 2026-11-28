import { StrictMode } from "react";
import { createRoot } from "react-dom/client";

import { NeoThemeProvider } from "@/design-system/neo/NeoThemeProvider";

import { AppShell } from "@/app/AppShell";
import "./index.css";

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <NeoThemeProvider>
      <AppShell />
    </NeoThemeProvider>
  </StrictMode>,
);
