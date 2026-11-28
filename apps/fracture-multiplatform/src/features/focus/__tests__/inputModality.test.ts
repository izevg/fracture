import { createElement, act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it } from "vitest";

import { useInputModality, type InputModality } from "@/features/focus/inputModality";

function mount() {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const host = document.createElement("div");
  const root = createRoot(host);
  let read: () => InputModality = () => "pointer";
  function Probe() {
    const ref = useInputModality();
    read = () => ref.current;
    return null;
  }
  act(() => root.render(createElement(Probe)));
  return { read: () => read(), unmount: () => act(() => root.unmount()) };
}

function keydown(init: KeyboardEventInit & { keyCode?: number }) {
  document.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, ...init }));
}

describe("useInputModality", () => {
  it("D-pad keys switch to keyboard", () => {
    const m = mount();
    keydown({ key: "ArrowDown" });
    expect(m.read()).toBe("keyboard");
    m.unmount();
  });

  it("IME keydowns (keyCode 229 / Unidentified / composing) keep pointer", () => {
    const m = mount();
    keydown({ key: "a", keyCode: 229 });
    keydown({ key: "Unidentified" });
    keydown({ key: "a", isComposing: true });
    expect(m.read()).toBe("pointer");
    m.unmount();
  });
});
