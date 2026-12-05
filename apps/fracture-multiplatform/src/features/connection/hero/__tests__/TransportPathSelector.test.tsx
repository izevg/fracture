import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";

import type { TransportPathMetrics } from "@/types";

import { TransportPathSelector } from "..";

const path = (id: string, availability: TransportPathMetrics["availability"]): TransportPathMetrics => ({
  id, label: id, availability, kind: "direct", active: false, state: "untested",
  targets_ok: 0, targets_total: 0, ping_ms: 42, download_bps: 2_500_000,
});

it("selects provider IDs directly and shows the measured speed", () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  const onSelect = vi.fn();
  const onCompare = vi.fn();
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  try {
    act(() => root.render(
      <TransportPathSelector
        paths={[path("direct", "ready"), path("future-binding", "consent_required"), path("missing", "not_configured")]}
        selectedPathId="direct" onSelect={onSelect} onCompare={onCompare} variant="tv"
      />,
    ));
    const radios = host.querySelectorAll<HTMLInputElement>('input[type="radio"]');
    expect(radios[0]?.checked).toBe(true);
    expect(radios[2]?.disabled).toBe(true);
    act(() => radios[1]?.click());
    expect(onSelect).toHaveBeenCalledWith("future-binding");
    expect(host.textContent).toContain("42 мс");
    expect(host.textContent).toContain("20 Мбит/с");
    act(() => host.querySelector("button")?.click());
    expect(onCompare).toHaveBeenCalledOnce();
  } finally {
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});
