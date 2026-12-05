import { describe, expect, it } from "vitest";

import {
  findSpatialCandidate,
  isLeftmostInContent,
  captureScreenFocus,
  rememberScreenFocus,
  resolveScreenFocusTarget,
} from "@/features/focus/focusOnScreenChange";

describe("resolveScreenFocusTarget", () => {
  it("restores a remembered tabbable index after remount", () => {
    const firstTree = document.createElement("div");
    const heading = document.createElement("h1");
    heading.setAttribute("data-screen-heading", "");
    heading.tabIndex = -1;
    const first = document.createElement("button");
    const second = document.createElement("button");
    firstTree.append(heading, first, second);

    const mark = captureScreenFocus(firstTree, second);
    expect(mark).toMatchObject({ index: 1 });

    const remount = document.createElement("div");
    const heading2 = document.createElement("h1");
    heading2.setAttribute("data-screen-heading", "");
    heading2.tabIndex = -1;
    const first2 = document.createElement("button");
    const second2 = document.createElement("button");
    remount.append(heading2, first2, second2);

    expect(
      resolveScreenFocusTarget({
        container: remount,
        screen: "subscriptions",
        remembered: mark ?? undefined,
      }),
    ).toBe(second2);
  });

  it("focuses the connection toggle on first visit", () => {
    const container = document.createElement("div");
    const heading = document.createElement("h2");
    heading.setAttribute("data-screen-heading", "");
    const toggle = document.createElement("button");
    toggle.setAttribute("data-connection-toggle", "");
    container.append(heading, toggle);

    expect(
      resolveScreenFocusTarget({
        container,
        screen: "connection",
        remembered: undefined,
      }),
    ).toBe(toggle);
  });

  it("falls back to the screen heading then the first control", () => {
    const container = document.createElement("div");
    const heading = document.createElement("h1");
    heading.setAttribute("data-screen-heading", "");
    heading.tabIndex = -1;
    const control = document.createElement("button");
    container.append(heading, control);

    expect(
      resolveScreenFocusTarget({
        container,
        screen: "routing",
        remembered: undefined,
      }),
    ).toBe(heading);

    heading.remove();
    expect(
      resolveScreenFocusTarget({
        container,
        screen: "routing",
        remembered: undefined,
      }),
    ).toBe(control);
  });
});

describe("rememberScreenFocus", () => {
  it("stores a tabbable index and ignores non-elements", () => {
    const memory = new Map();
    const container = document.createElement("div");
    const button = document.createElement("button");
    container.append(button);
    rememberScreenFocus(memory, container, "routing", button);
    rememberScreenFocus(memory, container, "routing", null);
    expect(memory.get("routing")).toMatchObject({ index: 0 });
  });
});

describe("focus memory", () => {
  it("restores by data-focus-key after reorder", () => {
    const first = document.createElement("div");
    const a = document.createElement("button");
    a.setAttribute("data-focus-key", "a");
    const b = document.createElement("button");
    b.setAttribute("data-focus-key", "b");
    first.append(a, b);
    const mark = captureScreenFocus(first, b);

    const second = document.createElement("div");
    const b2 = document.createElement("button");
    b2.setAttribute("data-focus-key", "b");
    const a2 = document.createElement("button");
    a2.setAttribute("data-focus-key", "a");
    second.append(b2, a2);
    expect(
      resolveScreenFocusTarget({ container: second, screen: "x", remembered: mark ?? undefined }),
    ).toBe(b2);
  });

  it("survives a busy toggle that disables the remembered button", () => {
    const root = document.createElement("div");
    const a = document.createElement("button");
    const b = document.createElement("button");
    root.append(a, b);
    document.body.append(root);
    const mark = captureScreenFocus(root, b);
    b.disabled = true;
    const target = resolveScreenFocusTarget({
      container: root,
      screen: "x",
      remembered: mark ?? undefined,
    });
    expect(target).not.toBe(b);
    expect(target).toBe(a);
    root.remove();
  });
});

describe("isLeftmostInContent", () => {
  it("treats the heading as leftmost but not text inputs", () => {
    const root = document.createElement("div");
    const h = document.createElement("h1");
    h.setAttribute("data-screen-heading", "");
    h.tabIndex = -1;
    const btn = document.createElement("button");
    const input = document.createElement("input");
    root.append(h, btn, input);
    expect(isLeftmostInContent(root, h)).toBe(true);
    expect(isLeftmostInContent(root, btn)).toBe(true);
    expect(isLeftmostInContent(root, input)).toBe(false);
  });
});

describe("screen focus memory across busy", () => {
  it("returns to the same keyed button after it was disabled then re-enabled", () => {
    const firstTree = document.createElement("div");
    const a = document.createElement("button");
    a.setAttribute("data-focus-key", "sub-update");
    const b = document.createElement("button");
    b.setAttribute("data-focus-key", "sub-delete");
    firstTree.append(a, b);
    document.body.append(firstTree);
    const mark = captureScreenFocus(firstTree, b);

    // busy: remount with both disabled; then re-enabled in different DOM order.
    const remount = document.createElement("div");
    const a2 = document.createElement("button");
    a2.setAttribute("data-focus-key", "sub-update");
    const b2 = document.createElement("button");
    b2.setAttribute("data-focus-key", "sub-delete");
    remount.append(b2, a2);
    document.body.append(remount);
    a2.disabled = true;
    b2.disabled = true;
    // While disabled they are not tabbable -> falls back; once enabled: same key.
    b2.disabled = false;
    a2.disabled = false;
    expect(
      resolveScreenFocusTarget({
        container: remount,
        screen: "subscriptions",
        remembered: mark ?? undefined,
      }),
    ).toBe(b2);
    firstTree.remove();
    remount.remove();
  });
});

describe("isLeftmostInContent", () => {
  it("ignores hidden (zero-rect) nodes and treats plaintext-only as text entry", () => {
    const content = document.createElement("div");
    const input = document.createElement("div");
    input.setAttribute("contenteditable", "plaintext-only");
    input.tabIndex = 0;
    const btn = document.createElement("button");
    content.append(btn, input);
    document.body.append(content);
    expect(isLeftmostInContent(content, input)).toBe(false);
    content.remove();
  });
});

describe("TV focus target & 2D spatial navigation", () => {
  it("skips disabled connection toggle and sr-only headings when preferInteractive is true", () => {
    const container = document.createElement("div");
    const heading = document.createElement("h1");
    heading.setAttribute("data-screen-heading", "");
    heading.className = "sr-only";
    heading.tabIndex = -1;
    const toggle = document.createElement("button");
    toggle.setAttribute("data-connection-toggle", "");
    toggle.disabled = true;
    const action = document.createElement("button");
    action.textContent = "Настроить";
    container.append(heading, toggle, action);
    document.body.append(container);

    expect(
      resolveScreenFocusTarget({
        container,
        screen: "connection",
        remembered: undefined,
        preferInteractive: true,
      }),
    ).toBe(action);

    container.remove();
  });

  it("finds nearest spatial neighbor in 2D grid for D-pad arrows", () => {
    const container = document.createElement("div");
    const makeBtn = (left: number, top: number) => {
      const btn = document.createElement("button");
      const rect = {
        left,
        top,
        right: left + 100,
        bottom: top + 40,
        width: 100,
        height: 40,
        x: left,
        y: top,
        toJSON: () => ({}),
      } as DOMRect;
      btn.getBoundingClientRect = () => rect;
      btn.getClientRects = () => [rect] as unknown as DOMRectList;
      container.append(btn);
      return btn;
    };

    const topLeft = makeBtn(0, 0);
    const topRight = makeBtn(120, 0);
    const bottomLeft = makeBtn(0, 60);
    const bottomRight = makeBtn(120, 60);
    document.body.append(container);

    expect(findSpatialCandidate(container, topLeft, "ArrowRight")).toBe(topRight);
    expect(findSpatialCandidate(container, topLeft, "ArrowDown")).toBe(bottomLeft);
    expect(findSpatialCandidate(container, bottomRight, "ArrowLeft")).toBe(bottomLeft);
    expect(findSpatialCandidate(container, bottomRight, "ArrowUp")).toBe(topRight);
    expect(findSpatialCandidate(container, topLeft, "ArrowUp")).toBeNull();

    container.remove();
  });
});
