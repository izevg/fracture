import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { NeoButton } from "@/design-system/neo/controls/NeoButton";

describe("NeoButton wrap", () => {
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

  it("applies wrap classes so long labels can break instead of nowrap", () => {
    // Arrange / Act
    act(() => {
      root.render(
        <div style={{ width: 200 }}>
          <NeoButton wrap>Сохранить подписку и профиль</NeoButton>
        </div>,
      );
    });

    // Assert — defect: missing wrap would keep whitespace-nowrap from Button base
    const button = container.querySelector("button");
    expect(button).not.toBeNull();
    expect(button?.className).toMatch(/whitespace-normal/);
    expect(button?.className).toMatch(/break-words/);
    expect(button?.className).not.toMatch(/whitespace-nowrap/);
  });

  it("keeps nowrap by default (no blast radius)", () => {
    // Arrange / Act
    act(() => {
      root.render(<NeoButton>Короткий</NeoButton>);
    });

    // Assert
    const button = container.querySelector("button");
    expect(button?.className).toMatch(/whitespace-nowrap/);
    expect(button?.className).not.toMatch(/whitespace-normal/);
  });
});
