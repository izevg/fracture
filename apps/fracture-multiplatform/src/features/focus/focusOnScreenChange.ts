import { useCallback, useLayoutEffect, useRef, type RefObject } from "react";

import type { NavMode } from "@/features/navigation";

import { getTabbable, isFirstTabbable } from "@/shared/ui/focus/rovingFocus";

export const CONNECTION_TOGGLE_SELECTOR = "[data-connection-toggle]";
export const SCREEN_HEADING_SELECTOR = "[data-screen-heading]";
export const TV_CONTENT_SELECTOR = "[data-tv-content]";

export interface ScreenFocusMark {
  /** Stable key (`data-focus-key`, else element id) — survives remount and reorder. */
  key?: string;
  /** Element ref, used only while still connected. */
  el?: HTMLElement;
  /** Index among tabbables — last-resort fallback. */
  index: number;
}

export function focusKeyOf(el: HTMLElement): string | undefined {
  const explicit = el.getAttribute("data-focus-key");
  if (explicit) {
    return explicit;
  }
  return el.id || undefined;
}

function findByKey(container: HTMLElement, key: string): HTMLElement | null {
  for (const node of getTabbable(container)) {
    if (focusKeyOf(node) === key) {
      return node;
    }
  }
  return null;
}

export function captureScreenFocus(
  container: HTMLElement,
  target: EventTarget | null,
): ScreenFocusMark | null {
  if (!(target instanceof HTMLElement) || !container.contains(target)) {
    return null;
  }
  const index = getTabbable(container).indexOf(target);
  if (index < 0) {
    return null;
  }
  const key = focusKeyOf(target);
  return key ? { key, el: target, index } : { el: target, index };
}

function isEnabled(el: HTMLElement | null | undefined): el is HTMLElement {
  return !!el && !(el instanceof HTMLButtonElement && el.disabled);
}

export function resolveScreenFocusTarget(input: {
  container: HTMLElement;
  screen: string;
  remembered: ScreenFocusMark | undefined;
  initialScreen?: string;
  preferInteractive?: boolean;
}): HTMLElement | null {
  const mark = input.remembered;
  if (mark) {
    const byKey = mark.key ? findByKey(input.container, mark.key) : null;
    if (isEnabled(byKey)) {
      return byKey;
    }
    if (mark.el && mark.el.isConnected && input.container.contains(mark.el) && isEnabled(mark.el)) {
      return mark.el;
    }
    const byIndex = getTabbable(input.container)[mark.index];
    if (isEnabled(byIndex)) {
      return byIndex;
    }
  }
  if (input.screen === (input.initialScreen ?? "connection")) {
    const toggle = input.container.querySelector<HTMLElement>(
      CONNECTION_TOGGLE_SELECTOR,
    );
    if (isEnabled(toggle)) {
      return toggle;
    }
  }
  const heading = input.container.querySelector<HTMLElement>(SCREEN_HEADING_SELECTOR);
  if (heading && !(input.preferInteractive && heading.classList.contains("sr-only"))) {
    return heading;
  }
  return getTabbable(input.container)[0] ?? heading ?? null;
}

export function rememberScreenFocus(
  memory: Map<string, ScreenFocusMark>,
  container: HTMLElement,
  screen: string,
  target: EventTarget | null,
): void {
  const mark = captureScreenFocus(container, target);
  if (mark) {
    memory.set(screen, mark);
  }
}

export interface UseFocusOnScreenChangeOptions {
  screen: string;
  /** Pass the live `<main>` node (callback-ref state) so listeners re-attach when it changes. */
  container: HTMLElement | null;
  initialScreen?: string;
  enabled?: boolean;
  /**
   * Resolved nav mode. Part of the effect deps so initial placement runs when
   * the async device profile flips the app into `"tv"` after first paint.
   */
  navMode?: NavMode;
  /** Nav chrome; focus already inside it is never stolen by initial placement. */
  navRef?: RefObject<HTMLElement | null>;
  /**
   * Gate for moving focus on screen change. On touch it must return false
   * so we never pop the keyboard by focusing a text input.
   */
  shouldMoveFocus?: () => boolean;
}

export function useFocusOnScreenChange({
  screen,
  container,
  initialScreen = "connection",
  enabled = true,
  navMode,
  navRef,
  shouldMoveFocus,
}: UseFocusOnScreenChangeOptions): void {
  const memoryRef = useRef(new Map<string, ScreenFocusMark>());
  const prevScreenRef = useRef<string | null>(null);
  const gateRef = useRef(shouldMoveFocus);
  gateRef.current = shouldMoveFocus;

  useLayoutEffect(() => {
    if (!container || !enabled) {
      return;
    }

    const onFocusIn = (event: FocusEvent) => {
      rememberScreenFocus(memoryRef.current, container, screen, event.target);
    };
    // Rescue orphaned TV focus if an active control became disabled or unmounted.
    const onDocKeyDown = (event: KeyboardEvent) => {
      if (navMode !== "tv") {
        return;
      }
      if (
        event.key !== "ArrowUp" &&
        event.key !== "ArrowDown" &&
        event.key !== "ArrowLeft" &&
        event.key !== "ArrowRight"
      ) {
        return;
      }
      const current = document.activeElement;
      if (!current || current === document.body || current === document.documentElement) {
        event.preventDefault();
        const fallback =
          resolveScreenFocusTarget({
            container,
            screen,
            remembered: memoryRef.current.get(screen),
            initialScreen,
            preferInteractive: true,
          }) ?? navRef?.current?.querySelector<HTMLElement>('[aria-current="page"]');
        fallback?.focus();
      }
    };
    container.addEventListener("focusin", onFocusIn);
    document.addEventListener("keydown", onDocKeyDown);
    const cleanup = () => {
      container.removeEventListener("focusin", onFocusIn);
      document.removeEventListener("keydown", onDocKeyDown);
    };

    const screenChanged = prevScreenRef.current !== screen;
    prevScreenRef.current = screen;
    const active = document.activeElement;
    if (!screenChanged && active) {
      if (container.contains(active) || navRef?.current?.contains(active)) {
        return cleanup;
      }
    }
    if (gateRef.current && !gateRef.current()) {
      return cleanup;
    }

    const target = resolveScreenFocusTarget({
      container,
      screen,
      remembered: memoryRef.current.get(screen),
      initialScreen,
      preferInteractive: navMode === "tv",
    });
    target?.focus();

    return cleanup;
  }, [container, enabled, initialScreen, navMode, navRef, screen]);
}

export function focusActiveNavItem(nav: HTMLElement | null): void {
  if (!nav) {
    return;
  }
  const active = nav.querySelector<HTMLElement>('[aria-current="page"]');
  (active ?? getRovingOrFirst(nav))?.focus();
}

function getRovingOrFirst(nav: HTMLElement): HTMLElement | undefined {
  return (
    nav.querySelector<HTMLElement>("[data-roving-item][tabindex='0']") ??
    nav.querySelector<HTMLElement>("[data-roving-item]") ??
    getTabbable(nav)[0]
  );
}

const TEXT_ENTRY_SELECTOR =
  "input:not([type='checkbox']):not([type='radio']):not([type='button']):not([type='submit']), textarea, select, [contenteditable=''], [contenteditable='true'], [contenteditable='plaintext-only'], [role='slider']";

/** Widgets that own Left/Right themselves; Left inside them never leaves for the rail. */
const ARROW_OWNER_SELECTOR =
  "[role=tablist],[role=radiogroup],[role=listbox],[role=slider],[role=menu],[role=grid],input[type=range]";

function isContentEditable(el: HTMLElement): boolean {
  const value = el.closest("[contenteditable]")?.getAttribute("contenteditable");
  return value !== null && value !== undefined && value !== "false";
}

function isRendered(el: HTMLElement): boolean {
  return el.getClientRects().length > 0;
}

export function ownsHorizontalArrows(target: HTMLElement): boolean {
  return (
    target.closest(ARROW_OWNER_SELECTOR) !== null ||
    target.matches(TEXT_ENTRY_SELECTOR) ||
    isContentEditable(target)
  );
}

/**
 * True when `target` should hand Left to the rail: the screen heading, the
 * first tabbable, or any control whose left edge is the leftmost in the column.
 * Text entry keeps Left for the caret.
 */
export function isLeftmostInContent(
  content: HTMLElement,
  target: EventTarget | null,
): boolean {
  if (!(target instanceof HTMLElement) || !content.contains(target)) {
    return false;
  }
  if (ownsHorizontalArrows(target)) {
    return false;
  }
  if (target.matches(SCREEN_HEADING_SELECTOR) || isFirstTabbable(content, target)) {
    return true;
  }
  const left = target.getBoundingClientRect().left;
  let minLeft = Number.POSITIVE_INFINITY;
  for (const node of getTabbable(content)) {
    if (!isRendered(node)) {
      continue;
    }
    minLeft = Math.min(minLeft, node.getBoundingClientRect().left);
  }
  return left <= minLeft + 1;
}

export interface UseReturnFocusToNavOptions {
  content: HTMLElement | null;
  navRef: RefObject<HTMLElement | null>;
  enabled?: boolean;
}

type SpatialDir = "ArrowUp" | "ArrowDown" | "ArrowLeft" | "ArrowRight";

/** Geometric 2D nearest-neighbor D-pad navigation inside `container`. */
export function findSpatialCandidate(
  container: HTMLElement,
  current: HTMLElement,
  dir: SpatialDir,
): HTMLElement | null {
  const from = current.getBoundingClientRect();
  if (from.width === 0 && from.height === 0) {
    return null;
  }
  const cx = from.left + from.width / 2;
  const cy = from.top + from.height / 2;

  let best: HTMLElement | null = null;
  let bestScore = Number.POSITIVE_INFINITY;

  for (const node of getTabbable(container)) {
    if (node === current || !isRendered(node)) {
      continue;
    }
    const r = node.getBoundingClientRect();
    if (r.width === 0 && r.height === 0) {
      continue;
    }
    const nx = r.left + r.width / 2;
    const ny = r.top + r.height / 2;
    const dx = nx - cx;
    const dy = ny - cy;

    let primary = 0;
    let secondary = 0;
    if (dir === "ArrowRight") {
      if (dx <= 4) continue;
      primary = dx;
      secondary = Math.abs(dy);
    } else if (dir === "ArrowLeft") {
      if (dx >= -4) continue;
      primary = -dx;
      secondary = Math.abs(dy);
    } else if (dir === "ArrowDown") {
      if (dy <= 4) continue;
      primary = dy;
      secondary = Math.abs(dx);
    } else {
      if (dy >= -4) continue;
      primary = -dy;
      secondary = Math.abs(dx);
    }

    // Weight off-axis misalignment so same-row / same-column moves win cleanly.
    const score = primary + secondary * 2.5;
    if (score < bestScore) {
      bestScore = score;
      best = node;
    }
  }
  return best;
}

/**
 * Spatial D-pad navigation & Left-to-rail as a React `onKeyDown` for `<main>`,
 * so a child React handler's `preventDefault` is observed before we move focus.
 */
export function useReturnFocusToNav({
  content,
  navRef,
  enabled = true,
}: UseReturnFocusToNavOptions): (event: React.KeyboardEvent<HTMLElement>) => void {
  return useCallback(
    (event) => {
      if (!enabled || !content || event.defaultPrevented) {
        return;
      }
      const key = event.key;
      if (
        key !== "ArrowLeft" &&
        key !== "ArrowRight" &&
        key !== "ArrowUp" &&
        key !== "ArrowDown"
      ) {
        return;
      }
      const target = event.target instanceof HTMLElement ? event.target : null;
      if (!target || !content.contains(target)) {
        return;
      }
      if ((key === "ArrowLeft" || key === "ArrowRight") && ownsHorizontalArrows(target)) {
        return;
      }
      if ((key === "ArrowUp" || key === "ArrowDown") && target.matches(TEXT_ENTRY_SELECTOR)) {
        return;
      }

      const next = findSpatialCandidate(content, target, key);
      if (next) {
        event.preventDefault();
        next.focus();
        next.scrollIntoView?.({ block: "nearest", inline: "nearest" });
        return;
      }

      if (key === "ArrowLeft") {
        const rect = target.getBoundingClientRect();
        const hasLayout = rect.width > 0 || rect.height > 0;
        if (hasLayout || isLeftmostInContent(content, target)) {
          event.preventDefault();
          focusActiveNavItem(navRef.current);
        }
      }
    },
    [content, enabled, navRef],
  );
}
