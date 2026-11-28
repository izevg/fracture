import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { ConnectionMode } from "@/types";

import { ConnectionModeSwitch } from "@/features/connection/mode/ConnectionModeSwitch";

describe("ConnectionModeSwitch", () => {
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

  function render(props: Partial<React.ComponentProps<typeof ConnectionModeSwitch>> = {}) {
    const handlers = { onSelect: vi.fn(), onConfirm: vi.fn(), onCancel: vi.fn() };
    act(() => {
      root.render(
        <ConnectionModeSwitch mode="proxy" pendingMode={null} {...handlers} {...props} />,
      );
    });
    return handlers;
  }

  const radios = () =>
    Array.from(container.querySelectorAll<HTMLButtonElement>('[role="radio"]'));

  it("is a radiogroup with roving tabindex and the current mode checked", () => {
    render({ mode: "tunnel" });
    expect(container.querySelector('[role="radiogroup"]')).not.toBeNull();
    const [proxy, tunnel] = radios();
    expect(proxy.getAttribute("aria-checked")).toBe("false");
    expect(tunnel.getAttribute("aria-checked")).toBe("true");
    expect(proxy.tabIndex).toBe(-1);
    expect(tunnel.tabIndex).toBe(0);
    expect(tunnel.className).toContain("bg-secondary-container");
    expect(tunnel.className).not.toContain("primary-fixed");
  });

  it("selects on click and moves selection with arrow keys", () => {
    const { onSelect } = render({ mode: "proxy" });
    const [proxy, tunnel] = radios();
    act(() => tunnel.click());
    expect(onSelect).toHaveBeenLastCalledWith("tunnel");
    act(() => {
      proxy.dispatchEvent(
        new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true, cancelable: true }),
      );
    });
    expect(onSelect).toHaveBeenLastCalledWith("tunnel");
    expect(document.activeElement).toBe(tunnel);
  });

  it("does not fire while disabled", () => {
    const { onSelect } = render({ disabled: true });
    act(() => radios()[1].click());
    expect(onSelect).not.toHaveBeenCalled();
  });

  it("shows the reconnect confirm for a pending mode", () => {
    const { onConfirm, onCancel } = render({ mode: "proxy", pendingMode: "tunnel" as ConnectionMode });
    const dialog = document.body.querySelector('[role="dialog"]');
    expect(dialog?.textContent).toContain("Переподключиться в режиме Туннель?");
    const buttons = Array.from(dialog!.querySelectorAll("button"));
    act(() => buttons.find((b) => b.textContent === "Переподключить")!.click());
    expect(onConfirm).toHaveBeenCalledTimes(1);
    act(() => buttons.find((b) => b.textContent === "Отмена")!.click());
    expect(onCancel).toHaveBeenCalledTimes(1);
  });

  it("unsupported option: aria-disabled, focusable, helper text, never selects", () => {
    const { onSelect } = render({ mode: "proxy", supportedModes: ["proxy"] });
    const [proxy, tunnel] = radios();
    expect(tunnel.getAttribute("aria-disabled")).toBe("true");
    expect(tunnel.disabled).toBe(false);
    expect(tunnel.title).toContain("Туннель недоступен");
    expect(proxy.getAttribute("aria-disabled")).toBeNull();
    expect(container.textContent).toContain("Туннель недоступен на этой платформе");
    act(() => tunnel.click());
    expect(onSelect).not.toHaveBeenCalled();
    act(() => {
      proxy.dispatchEvent(
        new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true, cancelable: true }),
      );
    });
    expect(onSelect).not.toHaveBeenCalled();
  });

  it("empty supportedModes (old service) leaves every mode enabled", () => {
    const { onSelect } = render({ mode: "proxy", supportedModes: [] });
    const [, tunnel] = radios();
    expect(tunnel.getAttribute("aria-disabled")).toBeNull();
    act(() => tunnel.click());
    expect(onSelect).toHaveBeenCalledWith("tunnel");
  });
});
