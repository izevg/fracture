import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { MacosServiceUpgradeBanner } from "@/design-system/neo";
import {
  __resetMockMacosService,
  __setMockMacosService,
  getAppBuild,
  getMacosServiceFreshness,
} from "@/shared/ipc/mock";

import { VersionRow } from "../VersionRow";

async function mount(root: Root, onUpgrade: () => void = () => {}) {
  const [app, freshness] = [await getAppBuild(), await getMacosServiceFreshness()];
  await act(async () => {
    root.render(
      <>
        <VersionRow appBuild={app} serviceBuild={freshness.service_build} />
        <MacosServiceUpgradeBanner
          freshness={freshness}
          onUpgrade={onUpgrade}
        />
      </>,
    );
  });
}

describe("VersionRow + mismatch banner with mock IPC", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    __resetMockMacosService();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    __resetMockMacosService();
  });

  it("match: both builds shown, no banner", async () => {
    await mount(root);
    expect(container.textContent).toContain("App 1.0.6 (b6eaed8) · Service 1.0.6 (b6eaed8)");
    expect(container.querySelector('[role="status"]')).toBeNull();
  });

  it("updates a mismatched service from the banner without opening the wizard", async () => {
    __setMockMacosService({ buildScenario: "mismatch" });
    const upgrade = vi.fn();
    await mount(root, upgrade);

    const banner = container.querySelector('[role="status"]');
    const button = banner?.querySelector("button");
    await act(async () => { button?.click(); });

    expect(container.textContent).toContain("Service 1.0.5 (5b1e76b)");
    expect(button?.textContent).toBe("Обновить службу");
    expect(upgrade).toHaveBeenCalledOnce();
    expect(banner?.querySelectorAll("button")).toHaveLength(1);
  });

  it("unknown: service shown as unavailable, no banner", async () => {
    __setMockMacosService({ buildScenario: "unknown" });
    await mount(root);
    expect(container.textContent).toContain("App 1.0.6 (b6eaed8) · Service unavailable");
    expect(container.querySelector('[role="status"]')).toBeNull();
  });
});
