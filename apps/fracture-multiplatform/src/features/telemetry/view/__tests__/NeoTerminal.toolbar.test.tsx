import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";

import type { LogEvent } from "@/types";

import { NeoTerminal } from "../NeoTerminal";

it("filters and searches events, redacts clipboard output, and retains only new events after clearing", async () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  const writeText = vi.fn().mockResolvedValue(undefined);
  const clipboard = Object.getOwnPropertyDescriptor(navigator, "clipboard");
  Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const warning = "ICE retry https://example.com/secret access_token=local-test-token private id=12345678-1234-1234-1234-123456789012";
  const warningEvent: LogEvent = { id: 2, timestamp_ms: 1_001, level: "warn", source: "xray", message: warning };
  const initial: LogEvent[] = [
    { id: 1, timestamp_ms: 1_000, level: "info", source: "xray", message: "Engine up" },
    warningEvent,
    { id: 3, timestamp_ms: 1_002, level: "warn", source: "system", message: "Other warning" },
  ];
  const button = (label: string) => Array.from(host.querySelectorAll("button")).find(
    (element) => element.getAttribute("aria-label") === label || element.textContent === label,
  );

  try {
    act(() => root.render(<NeoTerminal toolbar="full" events={initial} sessionId="first" />));
    const log = host.querySelector('[role="log"]');
    expect(host.textContent).toContain("XRAY_LOG_STREAM");
    act(() => button("WARN")?.click());
    expect(log?.textContent).not.toContain("Engine up");
    const search = host.querySelector<HTMLInputElement>('input[type="search"]');
    const setInput = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
    act(() => {
      setInput?.call(search, "ICE");
      search?.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(log?.textContent).toContain("ICE retry");
    expect(log?.textContent).not.toContain("Other warning");
    await act(async () => button("Копировать без секретов")?.click());
    expect(writeText).toHaveBeenCalledExactlyOnceWith("[WARN] ICE retry [URL скрыт] access_token=[скрыто] private id=[UUID скрыт]");

    act(() => button("Очистить")?.click());
    expect(log?.textContent).not.toContain("ICE retry");
    act(() => root.render(<NeoTerminal
      toolbar="full"
      events={[...initial, { ...warningEvent, id: 4, timestamp_ms: 2_000, message: "ICE connected" }]}
      sessionId="second"
      sessionStartedAtMs={2_000}
    />));
    expect(log?.textContent).toMatch(/─── Переподключение · \d\d:\d\d:\d\d ───/);
    expect(log?.textContent).toContain("ICE connected");
    expect(log?.textContent).not.toContain("ICE retry");
  } finally {
    act(() => root.unmount());
    if (clipboard) Object.defineProperty(navigator, "clipboard", clipboard);
    else Reflect.deleteProperty(navigator, "clipboard");
    vi.unstubAllGlobals();
  }
});
