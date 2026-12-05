import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, vi } from "vitest";

export function useUiTest() {
  let container: HTMLDivElement;
  let root: ReturnType<typeof createRoot>;

  beforeEach(() => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    localStorage.clear();
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  return {
    async mount(app: ReactNode) {
      await act(async () => root.render(app));
    },
  };
}

function visible(element: Element) {
  return !element.closest("[hidden], [aria-hidden='true']");
}

export function button(name: string, scope: ParentNode = document) {
  const found = [...scope.querySelectorAll("button")].filter((element) =>
    visible(element) && (element.getAttribute("aria-label") ?? element.textContent?.trim()) === name,
  );
  expect(found, `visible button: ${name}`).toHaveLength(1);
  const [control] = found;
  expect(control.disabled, `disabled button: ${name}`).toBe(false);
  return control;
}

export async function click(name: string, scope?: ParentNode) {
  const control = button(name, scope);
  await act(async () => {
    control.focus();
    control.click();
  });
}

function findText(selector: string, pattern: RegExp, scope: ParentNode = document) {
  return [...scope.querySelectorAll(selector)].find((element) =>
    visible(element) && pattern.test(element.textContent?.trim() ?? ""),
  );
}

export function present(selector: string, pattern: RegExp, scope?: ParentNode) {
  const element = findText(selector, pattern, scope);
  expect(element, `${selector} with ${pattern}`).toBeDefined();
  return element;
}

export async function waitForUi(check: () => void) {
  const deadline = Date.now() + 3000;
  for (;;) {
    try {
      check();
      return;
    } catch (error) {
      if (Date.now() >= deadline) throw error;
    }
    await act(async () => {
      await new Promise((resolve) => window.setTimeout(resolve, 25));
    });
  }
}

export async function enterValue(element: Element | null | undefined, value: string) {
  if (!(element instanceof HTMLInputElement || element instanceof HTMLTextAreaElement)) {
    throw new Error("Expected a visible text input");
  }
  expect(visible(element)).toBe(true);
  const setValue = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(element), "value")?.set;
  if (!setValue) throw new Error("Missing native input value setter");
  await act(async () => {
    element.focus();
    setValue.call(element, value);
    element.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

export async function escape() {
  await act(async () => {
    (document.activeElement ?? document.body).dispatchEvent(
      new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }),
    );
  });
}
