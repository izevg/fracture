import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { NeoSwitch } from "@/design-system/neo/controls/NeoSwitch";

describe("NeoSwitch", () => {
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

  it("toggles on Enter", () => {
    const onCheckedChange = vi.fn();
    act(() => {
      root.render(
        <NeoSwitch checked={false} onCheckedChange={onCheckedChange} />,
      );
    });

    const input = container.querySelector("input");
    expect(input).not.toBeNull();

    act(() => {
      input?.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Enter", bubbles: true }),
      );
    });

    expect(onCheckedChange).toHaveBeenCalledWith(true);
  });
});
