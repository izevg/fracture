import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { getDesktopFixture } from "@/shared/ipc/fixtures/desktop";
import type { AppConfig, StatusView } from "@/types";

vi.mock("sonner", () => ({
  toast: {
    error: vi.fn(),
    success: vi.fn(),
    info: vi.fn(),
  },
}));

vi.mock("@/shared/ipc/tauri", async () => {
  const m = await import("@/shared/ipc/mock");
  return {
    ...m,
    // Vitest keeps __MOCK_IPC__ false; force Tauri path so the hook bootstraps.
    isTauriRuntime: () => true,
  };
});

import { __resetMockState } from "@/shared/ipc/mock";

import { useDesktopApp } from "@/platforms/desktop/useDesktopApp";

type ProbeSnapshot = {
  baselineConfig: AppConfig | null;
  status: StatusView | null;
};

let latest: ProbeSnapshot = {
  baselineConfig: null,
  status: null,
};

function Probe() {
  const { baselineConfig, status } = useDesktopApp();
  latest = { baselineConfig, status };
  return null;
}

describe("useDesktopApp mock IPC", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    // Enable React act() without @testing-library/react.
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT =
      true;
    localStorage.clear();
    __resetMockState("connected");
    latest = { baselineConfig: null, status: null };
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

  it("fills baselineConfig and status from connected desktop fixture after settle", async () => {
    // Arrange
    const fixture = getDesktopFixture("connected");

    // Act — mount hook against mock adapter
    await act(async () => {
      root.render(<Probe />);
    });

    await vi.waitFor(() => {
      expect(latest.baselineConfig).not.toBeNull();
      expect(latest.status).not.toBeNull();
    });

    // Assert — falsifies hook ignoring mock / failing on invoke
    expect(latest.baselineConfig?.selected_profile_tag).toBe(
      fixture.config.selected_profile_tag,
    );
    expect(latest.baselineConfig?.selected_profile_tag).toBe("proxy-reality-1");
    expect(latest.status?.label).toBe(fixture.status.label);
    expect(latest.status?.label).toBe("connected");
  });
});
