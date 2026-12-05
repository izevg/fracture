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

import { __resetMockState, __setMockMacosService } from "@/shared/ipc/mock";
import type { WizardStepId } from "@/features/onboarding/machine";
import { useDesktopApp } from "@/platforms/desktop/useDesktopApp";

import { DesktopSetupWizardScreen } from "./DesktopSetupWizardScreen";

function Harness() {
  const app = useDesktopApp();
  if (app.activeScreen !== "setup-wizard") {
    return (
      <div data-testid="left-wizard">
        {app.onboardingPersistence.dismissed_at ?? "none"}
      </div>
    );
  }
  return <DesktopSetupWizardScreen {...app} />;
}

describe("DesktopSetupWizardScreen machine wiring", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT =
      true;
    localStorage.clear();
    __resetMockState("no-subscription");
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => {
      root.unmount();
    });
    container.remove();
  });

  it("advances from subscription to server selection and returns to subscription", async () => {
    __resetMockState("configured-offline");
    function ReopenHarness() {
      const app = useDesktopApp();
      return app.activeScreen === "setup-wizard" ? <DesktopSetupWizardScreen {...app} />
        : <button type="button" onClick={app.navigateToSetupWizard}>Открыть мастер</button>;
    }
    await act(async () => {
      root.render(<ReopenHarness />);
    });
    await act(async () => container.querySelector("button")?.click());
    await vi.waitFor(() => {
      expect(container.textContent).toContain("Подключите подписку");
    });

    const next = Array.from(container.querySelectorAll("button")).find((btn) =>
      btn.textContent?.includes("Далее"),
    );
    expect(next).toBeTruthy();
    await act(async () => {
      next?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    });

    expect(container.textContent).toContain("Выберите сервер");
    expect(container.textContent).toContain("Системный сервис запущен");

    const back = Array.from(container.querySelectorAll("button")).find(
      (btn) =>
        btn.textContent?.includes("Назад") &&
        !btn.textContent?.includes("Пропустить"),
    );
    await act(async () => {
      back?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    });

    expect(container.textContent).toContain("Подключите подписку");
  });

  it("Закрыть мастер dismisses the wizard", async () => {
    await act(async () => {
      root.render(<Harness />);
    });
    await vi.waitFor(() => {
      expect(container.textContent).toContain("Закрыть мастер");
    });

    const close = Array.from(container.querySelectorAll("button")).find((btn) =>
      btn.textContent?.includes("Закрыть мастер"),
    );
    await act(async () => {
      close?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    });

    const left = container.querySelector("[data-testid=left-wizard]");
    expect(left).toBeTruthy();
    expect(left?.textContent).not.toBe("none");
    expect(left?.textContent?.length).toBeGreaterThan(4);
  });

  it("invalid view step falls back to the first step, never the last", async () => {
    function InvalidStepHarness() {
      const app = useDesktopApp();
      return (
        <DesktopSetupWizardScreen
          {...app}
          onboardingViewStep={"bogus" as unknown as WizardStepId}
        />
      );
    }
    await act(async () => {
      root.render(<InvalidStepHarness />);
    });
    await vi.waitFor(() => {
      expect(container.textContent).toContain("Подключите подписку");
    });
    expect(container.textContent).not.toContain("Подключение к сервису");
  });

  it("opening the wizard after a service update lands on permissions, not connect", async () => {
    vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Mozilla/5.0 (Macintosh)");
    __resetMockState("configured-offline");
    type App = ReturnType<typeof useDesktopApp>;
    const ref: { current: App | null } = { current: null };
    function BannerHarness() {
      const app = useDesktopApp();
      ref.current = app;
      return app.activeScreen === "setup-wizard" ? (
        <DesktopSetupWizardScreen {...app} />
      ) : (
        <button type="button" onClick={app.navigateToSetupWizard}>
          open-wizard
        </button>
      );
    }
    await act(async () => {
      root.render(<BannerHarness />);
    });
    await vi.waitFor(() => {
      expect(ref.current?.onboardingBootstrap).toBe("ready");
    });
    await act(async () => {
      ref.current?.onboardingGoto("connect");
    });
    expect(ref.current?.onboardingViewStep).toBe("connect");

    __setMockMacosService({ stale: true, installKind: "unsigned_launchd" });
    await act(async () => {
      await ref.current?.refreshMacosDaemon();
    });
    const open = Array.from(container.querySelectorAll("button")).find(
      (btn) => btn.textContent === "open-wizard",
    );
    await act(async () => {
      open?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    });
    expect(ref.current?.onboardingViewStep).toBe("permissions");
    expect(container.textContent).toContain("Подготовка среды");
    const actions = Array.from(container.querySelectorAll("button"))
      .filter((button) => !button.closest("details"));
    expect(actions.filter((button) => button.textContent === "Обновить службу")).toHaveLength(1);
    expect(actions.some((button) => button.textContent?.includes("Снять регистрацию"))).toBe(false);
    vi.restoreAllMocks();
  });
});
