import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("sonner", () => ({
  toast: { error: vi.fn(), success: vi.fn(), info: vi.fn() },
}));

vi.mock("@/shared/ipc/tauri", async () => {
  const m = await import("@/shared/ipc/mock");
  return { ...m, isTauriRuntime: () => true };
});

import * as api from "@/shared/ipc/tauri";
import { __resetMockState } from "@/shared/ipc/mock";

import { DesktopApp } from "./App";

describe("DesktopApp sidebar wizard entry", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    localStorage.clear();
    __resetMockState("configured-offline");
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
  });

  it("clicking «Мастер настройки» opens the wizard and silent-complete stays off while visible", async () => {
    await act(async () => {
      root.render(<DesktopApp />);
    });
    await vi.waitFor(() => {
      expect(container.textContent).toContain("Мастер настройки");
    });
    const before = (await api.getConfig()).onboarding?.completed_at ?? null;

    const item = Array.from(container.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("Мастер настройки"),
    );
    expect(item).toBeDefined();
    await act(async () => {
      item!.click();
    });

    await vi.waitFor(() => {
      expect(container.textContent).toMatch(/Добро пожаловать|Шаг|Далее/);
    });
    await act(async () => {
      await new Promise((r) => setTimeout(r, 150));
    });
    // Wizard still visible and no silent completion rewrote onboarding.
    expect(container.textContent).toMatch(/Добро пожаловать|Шаг|Далее/);
    expect((await api.getConfig()).onboarding?.completed_at ?? null).toBe(before);
  });
});
