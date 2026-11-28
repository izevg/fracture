import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { NeoWizardProgress } from "@/design-system/neo/wizard/NeoWizardProgress";

describe("NeoWizardProgress connectors", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT =
      true;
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

  it("fills every completed connector for N steps, not only the first", () => {
    act(() => {
      root.render(
        <NeoWizardProgress
          progress={40}
          steps={[
            { label: "A", state: "complete", stepNumber: 1 },
            { label: "B", state: "complete", stepNumber: 2 },
            { label: "C", state: "active", stepNumber: 3 },
            { label: "D", state: "pending", stepNumber: 4 },
          ]}
        />,
      );
    });

    const fills = container.querySelectorAll(".neo-wizard-progress-fill");
    expect(fills.length).toBeGreaterThanOrEqual(2);
    expect((fills[0] as HTMLElement).style.width).toBe("100%");
    expect((fills[1] as HTMLElement).style.width).toBe("100%");
  });
});
