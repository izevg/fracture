import { useLayoutEffect, type RefObject } from "react";

export type RovingOrientation = "horizontal" | "vertical";

const TABABLE_SELECTOR = [
  "a[href]",
  "button:not([disabled])",
  "input:not([disabled]):not([type='hidden'])",
  "select:not([disabled])",
  "textarea:not([disabled])",
  '[tabindex]:not([tabindex="-1"])',
].join(",");

export function getRovingItems(container: HTMLElement): HTMLElement[] {
  return Array.from(
    container.querySelectorAll<HTMLElement>("[data-roving-item]"),
  );
}

export function getTabbable(container: HTMLElement): HTMLElement[] {
  const seen = new Set<HTMLElement>();
  const items: HTMLElement[] = [];
  for (const node of container.querySelectorAll<HTMLElement>(TABABLE_SELECTOR)) {
    if (seen.has(node)) {
      continue;
    }
    if (
      node.closest('[aria-hidden="true"]') ||
      node.hasAttribute("hidden") ||
      node.closest("[hidden]")
    ) {
      continue;
    }
    const style = typeof window !== "undefined" ? window.getComputedStyle(node) : null;
    if (style && (style.display === "none" || style.visibility === "hidden")) {
      continue;
    }
    seen.add(node);
    items.push(node);
  }
  return items;
}

export function isFirstTabbable(
  container: HTMLElement,
  target: EventTarget | null,
): boolean {
  if (!(target instanceof HTMLElement)) {
    return false;
  }
  return getTabbable(container)[0] === target;
}

export function syncRovingTabIndex(
  items: readonly HTMLElement[],
  activeIndex: number,
): void {
  items.forEach((item, index) => {
    item.tabIndex = index === activeIndex ? 0 : -1;
  });
}

export function nextRovingIndex(
  current: number,
  delta: number,
  count: number,
): number {
  if (count <= 0) {
    return 0;
  }
  return (current + delta + count) % count;
}

/**
 * Source of truth, in order: real DOM focus → the item holding the roving
 * `tabindex="0"` attribute → `aria-current="page"` → first item.
 * (`aria-current` is the *page*, not where the D-pad cursor is.)
 */
export function resolveRovingIndex(items: readonly HTMLElement[]): number {
  const focused = items.findIndex((item) => item === document.activeElement);
  if (focused >= 0) {
    return focused;
  }
  const tabStop = items.findIndex((item) => item.getAttribute("tabindex") === "0");
  if (tabStop >= 0) {
    return tabStop;
  }
  const current = items.findIndex((item) => item.getAttribute("aria-current") === "page");
  if (current >= 0) {
    return current;
  }
  return 0;
}

export type RovingKeyAction =
  | { type: "move"; delta: number }
  | { type: "cross-end" }
  | { type: "cross-start" };

export function resolveRovingKey(
  key: string,
  orientation: RovingOrientation,
): RovingKeyAction | null {
  if (orientation === "vertical") {
    if (key === "ArrowDown") {
      return { type: "move", delta: 1 };
    }
    if (key === "ArrowUp") {
      return { type: "move", delta: -1 };
    }
    if (key === "ArrowRight") {
      return { type: "cross-end" };
    }
    if (key === "ArrowLeft") {
      return { type: "cross-start" };
    }
    return null;
  }
  if (key === "ArrowRight") {
    return { type: "move", delta: 1 };
  }
  if (key === "ArrowLeft") {
    return { type: "move", delta: -1 };
  }
  return null;
}

export function applyRovingKey(input: {
  key: string;
  orientation: RovingOrientation;
  items: readonly HTMLElement[];
  activeIndex: number;
}): { nextIndex: number; action: RovingKeyAction } | null {
  const action = resolveRovingKey(input.key, input.orientation);
  if (!action) {
    return null;
  }
  if (action.type === "move") {
    return {
      action,
      nextIndex: nextRovingIndex(input.activeIndex, action.delta, input.items.length),
    };
  }
  return { action, nextIndex: input.activeIndex };
}

/** Focus wins; otherwise the `aria-current` page; otherwise the first item. */
function syncTargetIndex(container: HTMLElement, items: readonly HTMLElement[]): number {
  if (container.contains(document.activeElement)) {
    return resolveRovingIndex(items);
  }
  const page = items.findIndex((item) => item.getAttribute("aria-current") === "page");
  return page >= 0 ? page : 0;
}

export interface UseRovingFocusOptions {
  containerRef: RefObject<HTMLElement | null>;
  orientation: RovingOrientation;
  enabled?: boolean;
  /** Recalc tabindex when the active page id changes. */
  activeId?: string;
  onCrossEnd?: () => void;
  onCrossStart?: () => void;
}

export function useRovingFocus({
  containerRef,
  orientation,
  enabled = true,
  activeId,
  onCrossEnd,
  onCrossStart,
}: UseRovingFocusOptions): void {
  useLayoutEffect(() => {
    const container = containerRef.current;
    if (!container || !enabled) {
      return;
    }

    const sync = () => {
      const items = getRovingItems(container);
      syncRovingTabIndex(items, syncTargetIndex(container, items));
    };
    sync();

    const onKeyDown = (event: KeyboardEvent) => {
      const items = getRovingItems(container);
      if (items.length === 0) {
        return;
      }
      const activeIndex = resolveRovingIndex(items);
      const resolved = applyRovingKey({
        key: event.key,
        orientation,
        items,
        activeIndex,
      });
      if (!resolved) {
        return;
      }
      if (resolved.action.type === "cross-end") {
        if (!onCrossEnd) {
          return;
        }
        event.preventDefault();
        onCrossEnd();
        return;
      }
      if (resolved.action.type === "cross-start") {
        if (!onCrossStart) {
          return;
        }
        event.preventDefault();
        onCrossStart();
        return;
      }
      event.preventDefault();
      syncRovingTabIndex(items, resolved.nextIndex);
      items[resolved.nextIndex]?.focus();
    };

    container.addEventListener("keydown", onKeyDown);
    return () => {
      container.removeEventListener("keydown", onKeyDown);
    };
  }, [activeId, containerRef, enabled, onCrossEnd, onCrossStart, orientation]);
}
