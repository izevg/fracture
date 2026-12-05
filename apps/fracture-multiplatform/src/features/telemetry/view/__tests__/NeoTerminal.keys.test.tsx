import { createElement } from "react";
import { createRoot } from "react-dom/client";
import { act } from "react";
import { describe, expect, it } from "vitest";

import { NeoTerminal } from "@/features/telemetry/view/NeoTerminal";

function setup() {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  act(() => {
    root.render(createElement(NeoTerminal, { lines: [] }));
  });
  const log = host.querySelector<HTMLElement>('[role="log"]');
  if (!log) throw new Error("no log");
  return { log, cleanup: () => { act(() => root.unmount()); host.remove(); } };
}

function press(el: HTMLElement, key: string): boolean {
  const ev = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true });
  el.dispatchEvent(ev);
  return ev.defaultPrevented;
}

describe("NeoTerminal arrow keys", () => {
  it("lets Up/Down through at the scroll limits and consumes mid-scroll", () => {
    const { log, cleanup } = setup();
    Object.defineProperty(log, "clientHeight", { value: 100, configurable: true });
    Object.defineProperty(log, "scrollHeight", { value: 500, configurable: true });
    log.scrollBy = () => undefined;
    log.scrollTop = 0;
    expect(press(log, "ArrowUp")).toBe(false);
    expect(press(log, "ArrowDown")).toBe(true);
    log.scrollTop = 400;
    expect(press(log, "ArrowDown")).toBe(false);
    expect(press(log, "ArrowUp")).toBe(true);
    cleanup();
  });

  it("pauses auto-scroll when user scrolls up and resumes via jump-to-bottom pill", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    let locked = false;
    const renderWith = (lines: string[]) => {
      act(() => {
        root.render(
          createElement(NeoTerminal, {
            lines,
            autoScroll: true,
            autoScrollLocked: locked,
            onAutoScrollLockedChange: (next) => {
              locked = next;
              renderWith(lines);
            },
          }),
        );
      });
    };

    renderWith(["line-1", "line-2"]);
    await Promise.resolve();
    const log = host.querySelector<HTMLElement>('[role="log"]');
    if (!log) throw new Error("no log");
    Object.defineProperty(log, "clientHeight", { value: 100, configurable: true });
    Object.defineProperty(log, "scrollHeight", { value: 600, configurable: true });

    // User scrolls up away from bottom -> pauses auto-scroll
    log.scrollTop = 120;
    act(() => {
      log.dispatchEvent(new Event("scroll"));
    });
    expect(locked).toBe(true);

    // New lines arrive -> scrollTop must stay at 120 (not snap to 600)
    renderWith(["line-1", "line-2", "line-3"]);
    expect(log.scrollTop).toBe(120);

    // Clicking "К новым" jumps back to bottom and resumes auto-scroll
    const jumpBtn = Array.from(host.querySelectorAll("button")).find((b) =>
      (b.textContent ?? "").includes("К новым"),
    );
    expect(jumpBtn?.textContent).toContain("К новым ↓ (1)");
    act(() => {
      jumpBtn?.click();
    });
    expect(locked).toBe(false);
    expect(log.scrollTop).toBe(600);

    act(() => root.unmount());
    host.remove();
  });
});
