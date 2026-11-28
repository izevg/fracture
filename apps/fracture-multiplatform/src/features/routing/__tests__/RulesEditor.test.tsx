import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";

vi.mock("sonner", () => ({ toast: { error: vi.fn() } }));

import { RulesEditor } from "@/features/routing/RulesEditor";

const entries = [
  { id: "1", enabled: true, comment: null, value: "10.0.0.1", kind: "ip" as const },
];

function mount(simple: boolean) {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => {
    root.render(
      <RulesEditor
        title="t"
        description="d"
        entries={entries}
        onChange={() => {}}
        simple={simple}
      />,
    );
  });
  return { container, unmount: () => act(() => root.unmount()) };
}

describe("RulesEditor kind control", () => {
  it("simple mode hides kind selects and shows a read-only badge", () => {
    const { container, unmount } = mount(true);
    expect(container.querySelectorAll('[role="combobox"]').length).toBe(0);
    expect(container.textContent).toContain("ip");
    unmount();
  });

  it("desktop mode still renders kind selects", () => {
    const { container, unmount } = mount(false);
    expect(container.querySelectorAll('[role="combobox"]').length).toBe(2);
    unmount();
  });
});
