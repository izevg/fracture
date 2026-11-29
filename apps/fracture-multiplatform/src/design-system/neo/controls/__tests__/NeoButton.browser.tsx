import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, test, vi } from "vitest";
import { page, userEvent } from "vitest/browser";

import { NeoButton } from "@/design-system/neo";
import { NeoThemeProvider } from "@/design-system/neo/NeoThemeProvider";
import "@/index.css";

function contrast(foreground: string, background: string, surface: string) {
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = 1;
  const sample = canvas.getContext("2d", { willReadFrequently: true });
  if (!sample) throw new Error("Cannot sample computed CSS colors");
  const context = sample;

  function paint(color: string) {
    context.fillStyle = color;
    context.fillRect(0, 0, 1, 1);
  }

  function luminance() {
    const [red, green, blue] = context.getImageData(0, 0, 1, 1).data;
    const linear = (byte: number) => {
      const channel = byte / 255;
      return channel <= 0.04045 ? channel / 12.92 : ((channel + 0.055) / 1.055) ** 2.4;
    };
    return 0.2126 * linear(red) + 0.7152 * linear(green) + 0.0722 * linear(blue);
  }

  paint(surface);
  paint(background);
  const backgroundLuminance = luminance();
  paint(foreground);
  const foregroundLuminance = luminance();
  return (Math.max(foregroundLuminance, backgroundLuminance) + 0.05)
    / (Math.min(foregroundLuminance, backgroundLuminance) + 0.05);
}

afterEach(() => vi.unstubAllGlobals());

test.each([
  { variant: "secondary", label: "Релизы на GitHub", action: "the blue GitHub release action" },
  { variant: "primary", label: "Подключиться", action: "the primary action" },
  { variant: "ghost", label: "Открыть диагностику", action: "the ghost action" },
  { variant: "destructive", label: "Удалить профиль", action: "the destructive action" },
] as const)("$action meets text contrast at rest, on hover and with keyboard focus", async ({ variant, label }) => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);

  try {
    act(() => root.render(
      <NeoThemeProvider>
        <main className="bg-surface-container p-8">
          <button type="button">Перед действием</button>
          <NeoButton variant={variant}>{label}</NeoButton>
        </main>
      </NeoThemeProvider>,
    ));

    const locator = page.getByRole("button", { name: label });
    const button = locator.element();
    const surface = getComputedStyle(page.getByRole("main").element()).backgroundColor;

    function expectReadable(state: string) {
      const { color, backgroundColor } = getComputedStyle(button);
      expect(contrast(color, backgroundColor, surface), state).toBeGreaterThanOrEqual(4.5);
    }

    expectReadable("default");

    await locator.hover();
    expect(button.matches(":hover")).toBe(true);
    await Promise.all(button.getAnimations().map((animation) => animation.finished));
    expectReadable("pointer hover");
    await locator.unhover();

    await page.getByRole("button", { name: "Перед действием" }).click();
    await userEvent.keyboard("{Tab}");
    expect(button.matches(":focus-visible")).toBe(true);
    await Promise.all(button.getAnimations().map((animation) => animation.finished));
    expectReadable("keyboard focus");
    const { outlineColor, outlineWidth, outlineStyle } = getComputedStyle(button);
    expect(outlineStyle).toBe("solid");
    expect(parseFloat(outlineWidth)).toBeGreaterThan(0);
    expect(contrast(outlineColor, surface, surface)).toBeGreaterThanOrEqual(3);
  } finally {
    act(() => root.unmount());
    container.remove();
  }
});
