import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { DEFAULT_TUNNEL_SETTINGS, validateTunnelSettings } from "@/shared/validation/validation";
import type { TunnelSettings } from "@/types";

import { TunnelSettingsPanel } from "@/features/connection/mode/tunnel/TunnelSettingsPanel";
import { TunnelStatusPanel } from "@/features/connection/mode/tunnel/TunnelStatusPanel";

describe("tunnel panels", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
  });

  function renderSettings(value: TunnelSettings) {
    const onChange = vi.fn();
    act(() => {
      root.render(
        <TunnelSettingsPanel
          value={value}
          errors={validateTunnelSettings(value)}
          onChange={onChange}
        />,
      );
    });
    return onChange;
  }

  it("surfaces validation errors with aria-invalid", () => {
    renderSettings({ ...DEFAULT_TUNNEL_SETTINGS, mtu: 100, bypass_cidrs: ["bad"] });
    const mtu = container.querySelector<HTMLInputElement>("#tunnel-mtu")!;
    expect(mtu.getAttribute("aria-invalid")).toBe("true");
    expect(container.querySelector("#tunnel-mtu-err")?.textContent).toContain("1280");
    expect(container.querySelector("#tunnel-bypass-err-0")).not.toBeNull();
  });

  it("emits the updated settings when the IPv6 switch is toggled", () => {
    const onChange = renderSettings(DEFAULT_TUNNEL_SETTINGS);
    act(() => container.querySelector<HTMLInputElement>("#tunnel-ipv6")!.click());
    expect(onChange).toHaveBeenCalledWith({ ...DEFAULT_TUNNEL_SETTINGS, ipv6: true });
  });

  it("adds and removes DNS entries", () => {
    const onChange = renderSettings(DEFAULT_TUNNEL_SETTINGS);
    const add = Array.from(container.querySelectorAll("button")).find(
      (b) => b.textContent === "Добавить DNS",
    )!;
    act(() => add.click());
    expect(onChange).toHaveBeenLastCalledWith({
      ...DEFAULT_TUNNEL_SETTINGS,
      dns_servers: [...DEFAULT_TUNNEL_SETTINGS.dns_servers, ""],
    });
    act(() =>
      container.querySelector<HTMLButtonElement>('[aria-label="Удалить DNS-сервер 1"]')!.click(),
    );
    expect(onChange).toHaveBeenLastCalledWith({
      ...DEFAULT_TUNNEL_SETTINGS,
      dns_servers: DEFAULT_TUNNEL_SETTINGS.dns_servers.slice(1),
    });
  });

  it("renders TunnelStatus fields and last_error", () => {
    act(() => {
      root.render(
        <TunnelStatusPanel
          tunnel={{
            interface: "utun7",
            routes_applied: true,
            dns_overridden: false,
            physical_interface: "en0",
            last_error: "route add failed",
          }}
        />,
      );
    });
    const text = container.textContent ?? "";
    expect(text).toContain("utun7");
    expect(text).toContain("en0");
    expect(text).toContain("route add failed");
    expect(container.querySelector('[role="alert"]')).not.toBeNull();
  });

  it("shows degraded DNS as a non-error row", () => {
    act(() => {
      root.render(
        <TunnelStatusPanel
          tunnel={{
            interface: "utun7",
            routes_applied: true,
            dns_overridden: false,
            physical_interface: "en0",
            last_error: null,
            dns_degraded: "no_managed_service",
          }}
        />,
      );
    });
    expect(container.textContent).toContain("DNS: системный (нет сетевых служб)");
    expect(container.querySelector('[role="alert"]')).toBeNull();
  });

  it("explains an absent tunnel", () => {
    act(() => root.render(<TunnelStatusPanel tunnel={null} />));
    expect(container.textContent).toContain("ещё не поднят");
  });
});
