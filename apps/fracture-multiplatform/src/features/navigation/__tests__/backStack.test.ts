import { afterEach, describe, expect, it } from "vitest";

import {
  closeOpenSheets,
  hasOpenSheet,
  registerSheetCloser,
  registerWizardBackHandler,
  resolveBack,
  runWizardBack,
} from "@/features/navigation/backStack";

describe("resolveBack", () => {
  it("closes an open sheet first", () => {
    expect(
      resolveBack({
        screen: "routing",
        wizardOpen: true,
        sheetOpen: true,
      }),
    ).toBe("close-sheet");
  });

  it("asks the wizard machine when the wizard is open", () => {
    expect(
      resolveBack({
        screen: "setup-wizard",
        wizardOpen: true,
        sheetOpen: false,
      }),
    ).toBe("wizard-back");
  });

  it("returns to connection from secondary screens", () => {
    expect(
      resolveBack({
        screen: "advanced",
        wizardOpen: false,
        sheetOpen: false,
      }),
    ).toBe("go-connection");
    expect(
      resolveBack({
        screen: "subscriptions",
        wizardOpen: false,
        sheetOpen: false,
      }),
    ).toBe("go-connection");
    expect(
      resolveBack({
        screen: "routing",
        wizardOpen: false,
        sheetOpen: false,
      }),
    ).toBe("go-connection");
  });

  it("leaves connection unhandled so the activity can exit", () => {
    expect(
      resolveBack({
        screen: "connection",
        wizardOpen: false,
        sheetOpen: false,
      }),
    ).toBe("unhandled");
  });
});

describe("sheet closer registry", () => {
  const unregisters: Array<() => void> = [];
  const register = (close: () => void) => {
    const off = registerSheetCloser(close);
    unregisters.push(off);
    return off;
  };
  afterEach(() => {
    while (unregisters.length > 0) {
      unregisters.pop()?.();
    }
  });

  it("tracks open sheets and closes them", () => {
    let closed = false;
    const unregister = register(() => {
      closed = true;
    });

    expect(hasOpenSheet()).toBe(true);
    closeOpenSheets();
    expect(closed).toBe(true);

    unregister();
    expect(hasOpenSheet()).toBe(false);
  });

  it("closes only the top-most sheet per call", () => {
    const order: string[] = [];
    register(() => {
      order.push("bottom");
    });
    register(() => {
      order.push("top");
    });

    closeOpenSheets();
    expect(order).toEqual(["top"]);
    unregisters[1]?.();
    closeOpenSheets();
    expect(order).toEqual(["top", "bottom"]);
  });

  it("keeps the registration when the sheet stays open after onClose", () => {
    let calls = 0;
    register(() => {
      calls += 1;
    });
    closeOpenSheets();
    closeOpenSheets();
    expect(calls).toBe(2);
    expect(hasOpenSheet()).toBe(true);
  });
});

describe("wizard BACK registry", () => {
  afterEach(() => {
    registerWizardBackHandler(null);
  });

  it("returns unhandled until FE-01 registers a machine", () => {
    expect(runWizardBack()).toBe("unhandled");
  });

  it("delegates to the registered FE-01 handler", () => {
    registerWizardBackHandler(() => "handled");
    expect(runWizardBack()).toBe("handled");
  });

  it("does not clear a newer handler from an older unregister", () => {
    const older = registerWizardBackHandler(() => "handled");
    registerWizardBackHandler(() => "unhandled");
    older();
    expect(runWizardBack()).toBe("unhandled");
  });
});
