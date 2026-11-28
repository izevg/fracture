import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { NeoConnectionToggle } from "@/design-system/neo/controls/NeoConnectionToggle";

describe("NeoConnectionToggle busy vs connecting", () => {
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

  it("keeps Stop enabled during connecting phase", () => {
    const onToggle = vi.fn();
    act(() => {
      root.render(
        <NeoConnectionToggle
          phase="connecting"
          connected={false}
          connecting
          disabled={false}
          label="Подключение…"
          onToggle={onToggle}
        />,
      );
    });

    const button = container.querySelector("button");
    expect(button?.disabled).toBe(false);
    expect(button?.getAttribute("aria-busy")).toBe("true");
    expect(button?.className).toContain("border-secondary-fixed");
    act(() => {
      button?.click();
    });
    expect(onToggle).toHaveBeenCalledTimes(1);
  });

  it("keeps the button enabled while connecting when disabled is false", () => {
    // Arrange / Act — connecting is visual/a11y only
    act(() => {
      root.render(
        <NeoConnectionToggle
          connected={false}
          connecting
          disabled={false}
          label="Подключение"
          onToggle={vi.fn()}
        />,
      );
    });

    // Assert — defect: disabled={disabled || isConnecting} would fail this
    const button = container.querySelector("button");
    expect(button).not.toBeNull();
    expect(button?.disabled).toBe(false);
    expect(button?.getAttribute("aria-busy")).toBe("true");
  });

  it("disables the button when disabled is passed (IPC busy)", () => {
    // Arrange / Act — caller wires busy into disabled
    act(() => {
      root.render(
        <NeoConnectionToggle
          connected={false}
          connecting
          disabled
          label="Подключение"
          onToggle={vi.fn()}
        />,
      );
    });

    // Assert
    const button = container.querySelector("button");
    expect(button).not.toBeNull();
    expect(button?.disabled).toBe(true);
    expect(button?.getAttribute("aria-busy")).toBe("true");
  });

  it("renders visible label under the circle with title for long text", () => {
    // Arrange
    const label = "Требуется разрешение VPN на устройстве";

    // Act
    act(() => {
      root.render(
        <NeoConnectionToggle
          connected={false}
          label={label}
          onToggle={vi.fn()}
        />,
      );
    });

    // Assert — defect: label inside fixed circle would clip; missing title loses full text
    const button = container.querySelector("button");
    expect(button?.getAttribute("aria-label")).toBe(label);
    expect(button?.textContent ?? "").not.toContain(label);

    const visible = container.querySelector("span.truncate");
    expect(visible).not.toBeNull();
    expect(visible?.textContent).toBe(label);
    expect(visible?.getAttribute("title")).toBe(label);
  });
});
