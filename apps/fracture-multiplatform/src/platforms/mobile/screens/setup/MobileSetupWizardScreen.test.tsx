import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { registerWizardBackHandler } from "@/features/navigation";

vi.mock("sonner", () => ({
  toast: { error: vi.fn(), success: vi.fn(), info: vi.fn(), warning: vi.fn() },
}));

vi.mock("@/shared/ipc/tauri", async () => {
  const m = await import("@/shared/ipc/mock");
  return { ...m, isTauriRuntime: () => true };
});

import { __resetMockState } from "@/shared/ipc/mock";
import { useMobileApp } from "@/platforms/mobile/useMobileApp";

import { MobileSetupWizardScreen } from "./MobileSetupWizardScreen";

function Harness() {
  const app = useMobileApp();
  return <MobileSetupWizardScreen app={app} />;
}

describe("MobileSetupWizardScreen machine wiring", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT =
      true;
    registerWizardBackHandler(null);
    localStorage.clear();
    __resetMockState("wizard-first-run");
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => {
      root.unmount();
    });
    container.remove();
    registerWizardBackHandler(null);
  });

  it("clicks through welcome → permissions and Back stays on welcome", async () => {
    await act(async () => {
      root.render(<Harness />);
    });
    await vi.waitFor(() => {
      expect(container.textContent).toContain("Добро пожаловать");
    });

    const next = Array.from(container.querySelectorAll("button")).find((btn) =>
      btn.textContent?.includes("Далее"),
    );
    expect(next).toBeTruthy();
    await act(async () => {
      next?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    });

    expect(container.textContent).toContain("Подготовка среды");
    expect(container.textContent).not.toContain("Добро пожаловать в Fracture");

    const back = Array.from(container.querySelectorAll("button")).find((btn) =>
      btn.textContent?.includes("Назад"),
    );
    await act(async () => {
      back?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    });

    expect(container.textContent).toContain("Добро пожаловать");
  });
});
