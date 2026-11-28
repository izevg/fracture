export const MOBILE_LOGS_ID = "mobile-logs";

let pendingScrollId: string | null = null;

export function requestNavScroll(id: string): void {
  pendingScrollId = id;
}

export function consumeNavScroll(
  id: string,
  element: HTMLElement | null,
): boolean {
  if (pendingScrollId !== id || !element) {
    return false;
  }
  pendingScrollId = null;
  element.scrollIntoView({ block: "start" });
  return true;
}
