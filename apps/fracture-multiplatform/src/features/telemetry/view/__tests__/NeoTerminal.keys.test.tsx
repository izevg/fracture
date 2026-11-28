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
});
