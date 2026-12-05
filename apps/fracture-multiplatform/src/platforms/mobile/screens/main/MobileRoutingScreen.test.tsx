import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("sonner", () => ({
  toast: { error: vi.fn(), success: vi.fn(), info: vi.fn(), warning: vi.fn() },
}));

vi.mock("@/shared/ipc/tauri", async () => {
  const m = await import("@/shared/ipc/mock");
  return { ...m, isTauriRuntime: () => true };
});

import { useMobileApp } from "@/platforms/mobile/useMobileApp";
import { __resetMockState } from "@/shared/ipc/mock";

import { MobileRoutingScreen } from "./MobileRoutingScreen";

function Harness() {
  const app = useMobileApp();
  return <MobileRoutingScreen app={app} />;
}

const flush = () => act(async () => {});

function buttonByText(container: HTMLElement, text: string) {
  return Array.from(container.querySelectorAll("button")).find((b) =>
    b.textContent?.includes(text),
  ) as HTMLButtonElement | undefined;
}

describe("MobileRoutingScreen", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT =
      true;
    localStorage.clear();
    __resetMockState("wizard-first-run");
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    await act(async () => {
      root.render(<Harness />);
    });
    await flush();
    await flush();
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
  });

  it("opens editable domain and network rules from the mode tab", async () => {
    expect(container.textContent).toContain("Режим маршрутизации");
    await act(async () => buttonByText(container, "Правила")?.click());
    expect(container.textContent).toContain("Whitelist");
    expect(container.textContent).toContain("Обход (bypass)");
    expect(container.querySelectorAll("input").length).toBeGreaterThan(0);
    expect(container.textContent).not.toContain("Комментарий");
  });

  it("shows the unsaved indicator after adding a rule and clears it on discard", async () => {
    await act(async () => buttonByText(container, "Правила")?.click());
    expect(container.querySelector('[data-testid="routing-dirty"]')).toBeNull();
    const input = container.querySelector("input") as HTMLInputElement;
    await act(async () => {
      const setter = Object.getOwnPropertyDescriptor(
        HTMLInputElement.prototype,
        "value",
      )!.set!;
      setter.call(input, "example.com");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => {
      buttonByText(container, "Добавить")!.click();
    });
    expect(container.querySelector('[data-testid="routing-dirty"]')).not.toBeNull();
    expect(buttonByText(container, "Сохранить")!.disabled).toBe(false);
    await act(async () => {
      buttonByText(container, "Отменить")!.click();
    });
    expect(container.querySelector('[data-testid="routing-dirty"]')).toBeNull();
  });
});
