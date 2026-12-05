import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { TransportPathComparison } from "../TransportPathComparison";
import type { TransportPathsSnapshot } from "@/types";

describe("TransportPathComparison", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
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

  it("renders Direct, Сигнальный канал ICE, and Сигнальный канал WebRTC metrics, badges, and consent gating", () => {
    const onCompare = vi.fn();
    const now = Date.now();
    const snapshot: TransportPathsSnapshot = {
      relay_fallback_allowed: true,
      active_path_id: "vk-1",
      active_kind: "vk_turn",
      comparing: false,
      last_compared_at: now - 5_000,
      recommended_path_id: "vk-1",
      paths: [
        {
          id: "direct",
          kind: "direct",
          label: "Direct",
          availability: "ready",
          active: false,
          state: "failed",
          targets_ok: 0,
          targets_total: 4,
          measured_at: now - 5_000,
          error_code: "probe.dial_timeout",
        },
        {
          id: "vk-1",
          kind: "vk_turn",
          label: "Сигнальный канал ICE",
          availability: "ready",
          active: true,
          state: "reachable",
          prepare_ms: 1_200,
          ping_ms: 72,
          download_bps: 1_500_000,
          bulk_bytes: 262_144,
          bulk_elapsed_ms: 175,
          targets_ok: 4,
          targets_total: 4,
          measured_at: now - 5_000,
        },
        {
          id: "tm-1",
          kind: "telemost_sfu",
          label: "Сигнальный канал WebRTC",
          availability: "consent_required",
          active: false,
          state: "untested",
          targets_ok: 0,
          targets_total: 0,
        },
      ],
    };

    act(() => {
      root.render(
        <TransportPathComparison
          snapshot={snapshot}
          comparing={false}
          error={null}
          onCompare={onCompare}
        />,
      );
    });

    const text = container.textContent ?? "";
    expect(text).toContain("Direct");
    expect(text).toContain("Сигнальный канал ICE");
    expect(text).toContain("Сигнальный канал WebRTC");
    expect(text).toContain("Активен");
    expect(text).toContain("Лучший");
    // 1_500_000 bytes/sec * 8 = 12.0 Mbps
    expect(text).toContain("12.0 Mbps");
    expect(text).toContain("72 мс");
    expect(text).toContain("Включите «Обход блокировок»");
    expect(text).toContain("probe.dial_timeout");

    const button = container.querySelector("button");
    expect(button).not.toBeNull();
    act(() => {
      button?.click();
    });
    expect(onCompare).toHaveBeenCalledTimes(1);
  });

  it("renders a select button for ready non-active paths and invokes onSelectPath", () => {
    const onSelectPath = vi.fn();
    const snapshot: TransportPathsSnapshot = {
      relay_fallback_allowed: true,
      active_path_id: "direct",
      active_kind: "direct",
      comparing: false,
      last_compared_at: Date.now(),
      recommended_path_id: "direct",
      paths: [
        {
          id: "direct",
          kind: "direct",
          label: "Direct",
          availability: "ready",
          active: true,
          state: "reachable",
          prepare_ms: null,
          ping_ms: 40,
          download_bps: 1_000_000,
          bulk_bytes: 262_144,
          bulk_elapsed_ms: 200,
          targets_ok: 4,
          targets_total: 4,
          measured_at: Date.now(),
          expires_at: null,
          error_code: null,
        },
        {
          id: "vk-turn-fvds1",
          kind: "vk_turn",
          label: "Сигнальный канал ICE",
          availability: "ready",
          active: false,
          state: "reachable",
          prepare_ms: 1_400,
          ping_ms: 95,
          download_bps: 800_000,
          bulk_bytes: 262_144,
          bulk_elapsed_ms: 300,
          targets_ok: 4,
          targets_total: 4,
          measured_at: Date.now(),
          expires_at: null,
          error_code: null,
        },
      ],
    };

    act(() => {
      root.render(
        <TransportPathComparison
          snapshot={snapshot}
          comparing={false}
          error={null}
          onCompare={vi.fn()}
          onSelectPath={onSelectPath}
        />,
      );
    });

    const selectButtons = Array.from(container.querySelectorAll("button")).filter(
      (btn) => btn.textContent === "Использовать",
    );
    expect(selectButtons).toHaveLength(1);
    act(() => {
      selectButtons[0]?.click();
    });
    expect(onSelectPath).toHaveBeenCalledExactlyOnceWith("vk-turn-fvds1");
  });
});
