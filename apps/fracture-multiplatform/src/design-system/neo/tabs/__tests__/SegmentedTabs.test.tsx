import { act, useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { SegmentedTabs } from "../SegmentedTabs";

const options = [
  { value: "bypass", label: "Обход", count: 6 },
  { value: "proxy", label: "Прокси", count: 2, panelId: "proxy-panel" },
  { value: "empty", label: "Пусто", count: 0 },
] as const;

describe("SegmentedTabs", () => {
  let container: HTMLDivElement;
  let root: ReturnType<typeof createRoot>;

  beforeEach(() => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    vi.unstubAllGlobals();
  });

  it("labels the tablist, displays counts and selects a tab on click", () => {
    const onChange = vi.fn();
    act(() => root.render(
      <SegmentedTabs options={options} value="bypass" onValueChange={onChange} aria-label="Маршруты" />,
    ));
    const list = container.querySelector('[role="tablist"]');
    const [bypass, proxy, empty] = container.querySelectorAll<HTMLButtonElement>('[role="tab"]');

    expect(list?.getAttribute("aria-label")).toBe("Маршруты");
    expect(bypass?.textContent).toBe("Обход · 6");
    expect(bypass?.getAttribute("aria-selected")).toBe("true");
    expect(bypass?.tabIndex).toBe(0);
    expect(proxy?.getAttribute("aria-controls")).toBe("proxy-panel");
    expect(proxy?.tabIndex).toBe(-1);
    expect(proxy?.classList.contains("neo-focus-ring")).toBe(true);
    expect(empty?.textContent).toBe("Пусто · 0");

    act(() => proxy?.click());
    expect(onChange).toHaveBeenCalledExactlyOnceWith("proxy");
  });

  it("wraps focus and selection with arrow keys and supports Home and End", () => {
    function RoutingTabs() {
      const [value, setValue] = useState<(typeof options)[number]["value"]>("bypass");
      return <SegmentedTabs options={options} value={value} onValueChange={setValue} aria-label="Маршруты" />;
    }

    act(() => root.render(<RoutingTabs />));
    const [bypass, proxy, empty] = container.querySelectorAll<HTMLButtonElement>('[role="tab"]');
    bypass?.focus();

    for (const [key, tab] of [
      ["ArrowLeft", empty], ["ArrowRight", bypass], ["ArrowRight", proxy],
      ["End", empty], ["Home", bypass],
    ] as const) {
      const event = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true });
      act(() => document.activeElement?.dispatchEvent(event));

      expect(event.defaultPrevented).toBe(true);
      expect(document.activeElement).toBe(tab);
      expect(tab?.tabIndex).toBe(0);
      expect(tab?.getAttribute("aria-selected")).toBe("true");
      expect(container.querySelectorAll('[role="tab"][tabindex="0"]')).toHaveLength(1);
    }
  });
});
