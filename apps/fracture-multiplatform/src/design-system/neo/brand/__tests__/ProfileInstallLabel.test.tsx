import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { ProfileInstallLabel } from "@/design-system/neo/brand/ProfileInstallLabel";

describe("ProfileInstallLabel truncate", () => {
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

  it("truncates long profile names and exposes full title", () => {
    // Arrange
    const longName =
      "Очень-очень-длинное-имя-профиля-которое-ломает-портретную-вёрстку";

    // Act
    act(() => {
      root.render(<ProfileInstallLabel profileName={longName} />);
    });

    // Assert — defect: plain string without truncate/title would fail layout + tooltip
    const wrapper = container.querySelector("span[title]");
    expect(wrapper).not.toBeNull();
    expect(wrapper?.getAttribute("title")).toBe(
      `Сохранить профиль «${longName}»`,
    );
    const truncated = wrapper?.querySelector(".truncate");
    expect(truncated).not.toBeNull();
    expect(truncated?.textContent).toBe(longName);
  });

  it("renders generic save label without profile name", () => {
    // Arrange / Act
    act(() => {
      root.render(<ProfileInstallLabel />);
    });

    // Assert
    expect(container.textContent).toBe("Сохранить подписку и профиль");
  });
});
