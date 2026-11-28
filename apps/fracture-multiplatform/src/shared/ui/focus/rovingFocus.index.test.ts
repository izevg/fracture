import { afterEach, describe, expect, it } from "vitest";

import { resolveRovingIndex, syncRovingTabIndex } from "@/shared/ui/focus/rovingFocus";

function rail(n: number): HTMLElement[] {
  const items = Array.from({ length: n }, () => {
    const b = document.createElement("button");
    b.setAttribute("data-roving-item", "");
    return b;
  });
  document.body.append(...items);
  return items;
}

describe("resolveRovingIndex", () => {
  afterEach(() => {
    document.body.innerHTML = "";
  });

  it("prefers activeElement over aria-current", () => {
    const items = rail(4);
    items[0]?.setAttribute("aria-current", "page");
    items[2]?.focus();
    expect(resolveRovingIndex(items)).toBe(2);
  });

  it("then the tabindex=0 attribute, then aria-current", () => {
    const items = rail(4);
    items[0]?.setAttribute("aria-current", "page");
    expect(resolveRovingIndex(items)).toBe(0);
    syncRovingTabIndex(items, 3);
    expect(resolveRovingIndex(items)).toBe(3);
  });

  it("Down x4 walks every item in order", () => {
    const items = rail(5);
    items[0]?.setAttribute("aria-current", "page");
    items[0]?.focus();
    const visited: number[] = [];
    for (let i = 0; i < 4; i += 1) {
      const next = (resolveRovingIndex(items) + 1) % items.length;
      items[next]?.focus();
      visited.push(resolveRovingIndex(items));
    }
    expect(visited).toEqual([1, 2, 3, 4]);
  });
});
