import { StrictMode } from "react";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { OnboardingPersistence, OnboardingReadiness } from "@/types";

import {
  resolveVisibleWizardScreen,
  useOnboardingMachine,
  type UseOnboardingMachineReturn,
} from "@/features/onboarding/state/useOnboardingMachine";

const readiness: OnboardingReadiness = {
  phase: "permissions",
  blockers: [],
  recommended: null,
  has_subscription: false,
  has_supported_profile: false,
  permissions_ready: false,
  runtime_ready: false,
};

function Probe({
  save,
}: {
  save: (next: OnboardingPersistence) => Promise<void>;
}) {
  useOnboardingMachine({
    loadSources: async () => ({}),
    save,
    platform: "desktop",
    sourcesReady: true,
    deriveReadiness: () => readiness,
    connected: false,
  });
  return null;
}

let latest: UseOnboardingMachineReturn | null = null;

function MachineProbe(props: {
  loadSources: () => Promise<OnboardingPersistence>;
  save?: (next: OnboardingPersistence) => Promise<void>;
  sourcesReady?: boolean;
  reloadSources?: () => Promise<void>;
}) {
  latest = useOnboardingMachine({
    loadSources: props.loadSources,
    save: props.save ?? (async () => {}),
    platform: "desktop",
    sourcesReady: props.sourcesReady ?? true,
    deriveReadiness: () => readiness,
    connected: false,
    reloadSources: props.reloadSources,
  });
  return null;
}

describe("useOnboardingMachine StrictMode", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT =
      true;
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    latest = null;
  });

  afterEach(() => {
    act(() => {
      root.unmount();
    });
    container.remove();
    vi.useRealTimers();
  });

  it("does not write onboarding on bootstrap double-mount", async () => {
    const save = vi.fn(async () => {});
    await act(async () => {
      root.render(
        <StrictMode>
          <Probe save={save} />
        </StrictMode>,
      );
    });

    await act(async () => {
      await Promise.resolve();
    });

    expect(save).not.toHaveBeenCalled();
  });

  it("delayed load with completed_at never opens the wizard or persists a wipe", async () => {
    const save = vi.fn(async () => {});
    let release: ((value: OnboardingPersistence) => void) | undefined;
    const loadSources = () =>
      new Promise<OnboardingPersistence>((resolve) => {
        release = resolve;
      });

    await act(async () => {
      root.render(
        <MachineProbe loadSources={loadSources} save={save} sourcesReady={true} />,
      );
    });

    expect(latest?.state.hydrated).toBe(false);
    expect(latest?.shouldShowOnboardingWizard).toBe(false);
    expect(save).not.toHaveBeenCalled();

    await act(async () => {
      release?.({ completed_at: "2026-08-01T10:00:00.000Z" });
    });
    await act(async () => {
      await Promise.resolve();
    });

    expect(latest?.state.hydrated).toBe(true);
    expect(latest?.state.persisted.completed_at).toBe("2026-08-01T10:00:00.000Z");
    expect(latest?.shouldShowOnboardingWizard).toBe(false);
    expect(save).not.toHaveBeenCalled();
  });

  it("load failure shows retry and does not persist", async () => {
    const save = vi.fn(async () => {});
    const loadSources = async (): Promise<OnboardingPersistence> => {
      throw new Error("onboarding unavailable");
    };

    await act(async () => {
      root.render(<MachineProbe loadSources={loadSources} save={save} />);
    });
    await act(async () => {
      await Promise.resolve();
    });

    expect(latest?.state.bootstrap).toBe("failed");
    expect(latest?.state.hydrated).toBe(false);
    expect(latest?.shouldShowOnboardingWizard).toBe(true);
    expect(latest?.bootstrapError).toMatch(/8/);
    expect(save).not.toHaveBeenCalled();
  });

  it("retry dispatches SOURCES_LOADED once with real data", async () => {
    let pass = 0;
    const loadSources = vi.fn(async () => {
      pass += 1;
      if (pass === 1) {
        return { completed_at: "2026-08-01T10:00:00.000Z" };
      }
      await new Promise((resolve) => {
        setTimeout(resolve, 20);
      });
      return { completed_at: "2026-08-01T10:00:00.000Z" };
    });
    const reloadSources = vi.fn(async () => {});

    await act(async () => {
      root.render(
        <MachineProbe loadSources={loadSources} reloadSources={reloadSources} />,
      );
    });
    await vi.waitFor(() => {
      expect(latest?.state.hydrated).toBe(true);
    });
    expect(latest?.shouldShowOnboardingWizard).toBe(false);

    let retryDone = false;
    await act(async () => {
      const pending = latest!.retry().then(() => {
        retryDone = true;
      });
      await Promise.resolve();
      expect(latest?.shouldShowOnboardingWizard).toBe(false);
      expect(latest?.state.persisted.completed_at).toBe("2026-08-01T10:00:00.000Z");
      await pending;
    });

    expect(retryDone).toBe(true);
    expect(loadSources).toHaveBeenCalledTimes(2);
    expect(reloadSources).toHaveBeenCalledTimes(1);
    expect(latest?.shouldShowOnboardingWizard).toBe(false);
    expect(latest?.state.bootstrap).toBe("ready");
  });

  it("ignores a superseded load that resolves after the retry", async () => {
    let resolveFirst: (v: OnboardingPersistence) => void = () => {};
    let pass = 0;
    const loadSources = vi.fn(() => {
      pass += 1;
      if (pass === 1) {
        return new Promise<OnboardingPersistence>((resolve) => {
          resolveFirst = resolve;
        });
      }
      return Promise.resolve({ completed_at: "retry-wins" });
    });

    await act(async () => {
      root.render(<MachineProbe loadSources={loadSources} />);
    });
    await act(async () => {
      await latest!.retry();
    });
    expect(latest?.state.persisted.completed_at).toBe("retry-wins");

    await act(async () => {
      resolveFirst({ completed_at: "stale-first" });
      await Promise.resolve();
    });
    expect(latest?.state.persisted.completed_at).toBe("retry-wins");
  });
});

describe("resolveVisibleWizardScreen", () => {
  it("does not override explicit navigation while the wizard is open", () => {
    expect(
      resolveVisibleWizardScreen("subscriptions", true, "setup-wizard", true),
    ).toBe("subscriptions");
    expect(
      resolveVisibleWizardScreen("connection", true, "setup-wizard", false),
    ).toBe("setup-wizard");
  });
});
