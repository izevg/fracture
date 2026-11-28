import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";

import { RelayFallbackControls } from "@/features/connection";

it("renders an accessible independent switch and dispatches only its own action", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const setEnabled = vi.fn(async (_enabled: boolean) => {});
  const retry = vi.fn(async () => {});
  const dismiss = vi.fn();
  try {
    await act(async () => {
      root.render(
        <RelayFallbackControls
          enabled={false}
          ready={true}
          saving={false}
          disabled={false}
          showOffer={true}
          setEnabled={setEnabled}
          retry={retry}
          dismiss={dismiss}
        />,
      );
    });
    const input = container.querySelector<HTMLInputElement>('[role="switch"]');
    const status = container.querySelector('[role="status"]');
    const buttons = [...container.querySelectorAll("button")];
    expect(input?.checked).toBe(false);
    expect([...input?.labels ?? []].map((label) => label.textContent?.trim())).toContain(
      "Обход блокировок",
    );
    expect(status?.textContent).toBe("Не можем установить соединение. Попробовать обойти блокировки?");

    await act(async () => input?.click());
    const retryCallsAfterToggle = retry.mock.calls.length;
    await act(async () => buttons.find((button) => button.textContent === "Попробовать")?.click());

    expect(setEnabled).toHaveBeenCalledExactlyOnceWith(true);
    expect(retryCallsAfterToggle).toBe(0);
    expect(retry).toHaveBeenCalledOnce();
    expect(dismiss).not.toHaveBeenCalled();
  } finally {
    act(() => root.unmount());
    container.remove();
  }
});
