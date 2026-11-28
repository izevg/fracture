import { createElement, useRef } from "react";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  applyRovingKey,
  getTabbable,
  isFirstTabbable,
  nextRovingIndex,
  resolveRovingKey,
  syncRovingTabIndex,
  useRovingFocus,
} from "@/shared/ui/focus/rovingFocus";

describe("rovingFocus helpers", () => {
  it("wraps the active index", () => {
    expect(nextRovingIndex(0, -1, 3)).toBe(2);
    expect(nextRovingIndex(2, 1, 3)).toBe(0);
    expect(nextRovingIndex(0, 1, 0)).toBe(0);
  });

  it("maps rail arrows to move/cross and bottom bar to horizontal move", () => {
    expect(resolveRovingKey("ArrowDown", "vertical")).toEqual({
      type: "move",
      delta: 1,
    });
    expect(resolveRovingKey("ArrowRight", "vertical")).toEqual({
      type: "cross-end",
    });
    expect(resolveRovingKey("ArrowLeft", "horizontal")).toEqual({
      type: "move",
      delta: -1,
    });
    expect(resolveRovingKey("ArrowUp", "horizontal")).toBeNull();
  });

  it("applies move and leaves cross on the current index", () => {
    const items = [{}, {}, {}] as HTMLElement[];
    expect(
      applyRovingKey({
        key: "ArrowDown",
        orientation: "vertical",
        items,
        activeIndex: 0,
      }),
    ).toEqual({ action: { type: "move", delta: 1 }, nextIndex: 1 });
    expect(
      applyRovingKey({
        key: "ArrowRight",
        orientation: "vertical",
        items,
        activeIndex: 1,
      }),
    ).toEqual({ action: { type: "cross-end" }, nextIndex: 1 });
  });

  it("syncs a single tab stop and detects the leftmost tabbable", () => {
    const root = document.createElement("div");
    const first = document.createElement("button");
    const second = document.createElement("button");
    first.setAttribute("data-roving-item", "");
    second.setAttribute("data-roving-item", "");
    root.append(first, second);
    document.body.append(root);

    syncRovingTabIndex([first, second], 1);
    expect(first.tabIndex).toBe(-1);
    expect(second.tabIndex).toBe(0);
    expect(isFirstTabbable(root, first)).toBe(true);
    expect(isFirstTabbable(root, second)).toBe(false);
    expect(getTabbable(root)).toEqual([first, second]);

    root.remove();
  });
});

function RailProbe({
  onCrossEnd,
}: {
  onCrossEnd?: () => void;
}) {
  const ref = useRef<HTMLDivElement>(null);
  useRovingFocus({
    containerRef: ref,
    orientation: "vertical",
    activeId: "a",
    onCrossEnd,
  });
  return createElement(
    "div",
    { ref, "data-testid": "rail" },
    createElement("button", { "data-roving-item": "", "aria-current": "page" }, "a"),
    createElement("button", { "data-roving-item": "" }, "b"),
  );
}

describe("useRovingFocus", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT =
      true;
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

  it("moves Down and reports Right as cross-end", () => {
    const onCrossEnd = vi.fn();
    act(() => {
      root.render(createElement(RailProbe, { onCrossEnd }));
    });

    const rail = container.querySelector("[data-testid='rail']") as HTMLDivElement;
    const [first, second] = Array.from(rail.querySelectorAll("button"));
    expect(first.tabIndex).toBe(0);
    expect(second.tabIndex).toBe(-1);

    act(() => {
      rail.dispatchEvent(
        new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }),
      );
    });
    expect(document.activeElement).toBe(second);
    expect(second.tabIndex).toBe(0);

    act(() => {
      rail.dispatchEvent(
        new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }),
      );
    });
    expect(onCrossEnd).toHaveBeenCalledTimes(1);
  });
});
