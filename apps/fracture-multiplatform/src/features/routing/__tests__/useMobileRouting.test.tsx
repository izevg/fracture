import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@/shared/ipc/tauri", async () => {
  const m = await import("@/shared/ipc/mock");
  return { ...m, isTauriRuntime: () => true };
});

import * as api from "@/shared/ipc/tauri";
import { __resetMockState } from "@/shared/ipc/mock";

import {
  inferRuleKind,
  useMobileRouting,
  type UseMobileRoutingReturn,
} from "@/features/routing/useMobileRouting";

let latest: UseMobileRoutingReturn;
const reconnect = vi.fn(async () => true);

let active = true;

function Probe() {
  latest = useMobileRouting({ reconnect, active });
  return null;
}

const flush = () => act(async () => {});

describe("useMobileRouting", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT =
      true;
    __resetMockState("wizard-first-run");
    reconnect.mockClear();
    active = true;
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    await act(async () => {
      root.render(<Probe />);
    });
    await flush();
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
  });

  const addBypass = (value: string) =>
    act(async () => {
      latest.setBypass([
        ...latest.draft!.bypass,
        {
          id: crypto.randomUUID(),
          enabled: true,
          comment: null,
          value,
          kind: inferRuleKind(value),
        },
      ]);
    });

  it("loads the persisted routing as a clean draft", () => {
    expect(latest.loaded).toBe(true);
    expect(latest.dirty).toBe(false);
    expect(latest.draft?.bypass).toEqual([]);
  });

  it("marks dirty on edit and restores baseline on discard", async () => {
    await addBypass("example.com");
    expect(latest.dirty).toBe(true);
    await act(async () => latest.discard());
    expect(latest.dirty).toBe(false);
    expect(latest.draft?.bypass).toEqual([]);
  });

  it("blocks save on invalid and duplicate rules", async () => {
    await addBypass("not a domain!");
    expect(latest.validationError).toContain("Bypass");
    let ok = true;
    await act(async () => {
      ok = await latest.save();
    });
    expect(ok).toBe(false);

    await act(async () => latest.discard());
    await addBypass("example.com");
    await addBypass("example.com");
    expect(latest.validationError).toContain("дубликат");
  });

  it("saves, becomes clean, and reports requires_reconnect only when connected", async () => {
    await addBypass("example.com");
    await act(async () => {
      await latest.save();
    });
    expect(latest.dirty).toBe(false);
    expect(latest.needsReconnect).toBe(false);
    expect((await api.getAndroidRouting()).bypass).toEqual(["example.com"]);
  });

  it("raises the reconnect flag and clears it after applyAndReconnect", async () => {
    await act(async () => {
      await api.startAndroidVpn();
    });
    await addBypass("10.0.0.0/8");
    await act(async () => {
      await latest.save();
    });
    expect(latest.needsReconnect).toBe(true);
    await act(async () => {
      await latest.applyAndReconnect();
    });
    expect(reconnect).toHaveBeenCalledTimes(1);
    expect(latest.needsReconnect).toBe(false);
  });

  it("keeps the banner when the controller declines the restart", async () => {
    reconnect.mockResolvedValueOnce(false);
    await act(async () => {
      await api.startAndroidVpn();
    });
    await addBypass("10.0.0.0/8");
    await act(async () => {
      await latest.save();
    });
    await act(async () => {
      await latest.applyAndReconnect();
    });
    expect(latest.needsReconnect).toBe(true);
  });

  it("hides the banner and never reconnects when the VPN is not active", async () => {
    await act(async () => {
      await api.startAndroidVpn();
    });
    await addBypass("example.com");
    await act(async () => {
      await latest.save();
    });
    expect(latest.needsReconnect).toBe(true);
    active = false;
    await act(async () => {
      root.render(<Probe />);
    });
    expect(latest.needsReconnect).toBe(false);
    await act(async () => {
      await latest.applyAndReconnect();
    });
    expect(reconnect).not.toHaveBeenCalled();
  });

  it("keeps the banner and reports the error when reconnect fails", async () => {
    await act(async () => {
      await api.startAndroidVpn();
    });
    await addBypass("example.com");
    await act(async () => {
      await latest.save();
    });
    reconnect.mockRejectedValueOnce(new Error("boom"));
    await act(async () => {
      await latest.applyAndReconnect();
    });
    expect(latest.needsReconnect).toBe(true);
    expect(latest.saveError).not.toBeNull();
  });
});

describe("inferRuleKind", () => {
  it.each([
    ["10.0.0.0/8", "cidr"],
    ["::1", "ip"],
    ["1.2.3.4", "ip"],
    ["1.2.3", "domain"],
    ["host:8080", "domain"],
    ["999.1.1.1", "domain"],
    ["*.example.com", "domain"],
    ["example.com", "domain"],
  ])("%s -> %s", (value, kind) => {
    expect(inferRuleKind(value)).toBe(kind);
  });
});
