import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { NeoSidebar } from "@/design-system/neo/nav/NeoSidebar";

describe("NeoSidebar", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT =
      true;
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    act(() => {
      root.render(
        <NeoSidebar
          items={[
            { id: "a", label: "Подключение", icon: <svg />, active: true },
            { id: "b", label: "Подписки", icon: <svg />, active: false },
          ]}
          footerItems={[{ id: "c", label: "Мастер", icon: <svg />, active: false }]}
        />,
      );
    });
  });

  afterEach(() => {
    act(() => {
      root.unmount();
    });
    container.remove();
  });

  it("gives every item an accessible name and title", () => {
    const buttons = Array.from(container.querySelectorAll("button"));
    expect(buttons.map((b) => b.getAttribute("aria-label"))).toEqual([
      "Подключение",
      "Подписки",
      "Мастер",
    ]);
    expect(buttons.map((b) => b.getAttribute("title"))).toEqual([
      "Подключение",
      "Подписки",
      "Мастер",
    ]);
  });

  it("is never hidden by a responsive class", () => {
    const nav = container.querySelector("nav")!;
    expect(nav.classList.contains("hidden")).toBe(false);
    expect(nav.classList.contains("flex")).toBe(true);
  });
});
