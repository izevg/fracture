import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";

import { previewXrayConfig } from "@/shared/ipc/tauri";

import { XrayPresetGrid } from "..";

vi.mock("@/shared/ipc/tauri", () => ({ previewXrayConfig: vi.fn() }));

it("previews the draft and applies the selected tuning only on demand", async () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  const onApply = vi.fn();
  const button = (label: string) => Array.from(host.querySelectorAll("button")).find((b) => b.textContent?.trim() === label);
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.mocked(previewXrayConfig).mockResolvedValue({ config: { inbounds: [] }, capabilities: {} });
  document.body.append(host);
  try {
    await act(async () => root.render(<XrayPresetGrid variant="desktop" tuning={{ profile: "off" }} onApply={onApply} />));
    act(() => host.querySelector<HTMLInputElement>('input[value="conservative"]')?.click());
    expect(onApply).not.toHaveBeenCalled();
    await act(async () => button("Применить пресет")?.click());
    expect(onApply).toHaveBeenCalledWith({ profile: "conservative" });
    const preview = button("Показать JSON Xray");
    expect(preview).toBeDefined();
    await act(async () => preview?.click());
    expect(previewXrayConfig).toHaveBeenCalledWith({ profile: "conservative" });
    expect(document.body.querySelector('[role="dialog"] pre')?.textContent).toContain('"inbounds": []');
  } finally {
    act(() => root.unmount());
    host.remove();
    vi.unstubAllGlobals();
  }
});

it("shows an active custom preset on TV without exposing a text editor", async () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  document.body.append(host);
  try {
    act(() => root.render(
      <XrayPresetGrid
        variant="tv"
        tuning={{ profile: "custom_json_overlay", custom_overlay: '{"sockopt": {}}' }}
        onApply={vi.fn()}
      />,
    ));
    const open = Array.from(host.querySelectorAll("button")).find((button) => button.textContent === "Выбрать пресет");
    expect(open).toBeDefined();
    await act(async () => open?.click());

    const dialog = document.body.querySelector('[role="dialog"]');
    const custom = dialog?.querySelector<HTMLInputElement>('input[value="custom_json_overlay"]');
    expect(dialog).not.toBeNull();
    expect(document.body.querySelectorAll("textarea")).toHaveLength(0);
    expect(custom?.checked).toBe(true);
    expect(custom?.disabled).toBe(true);
    expect(dialog?.textContent).toContain("Доступно на ПК или телефоне");
  } finally {
    act(() => root.unmount());
    host.remove();
    vi.unstubAllGlobals();
  }
});
