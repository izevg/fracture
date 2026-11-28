import { createElement, useState } from "react";
import { createRoot } from "react-dom/client";
import { act } from "react";
import { describe, expect, it } from "vitest";

import { closeOpenSheets, hasOpenSheet } from "@/features/navigation/backStack";

import { useBackStackSheet } from "./useBackStackSheet";

function Probe({ onState }: { onState: (open: boolean) => void }) {
  const [open, setOpen] = useState(true);
  onState(open);
  useBackStackSheet(open, () => setOpen(false));
  return null;
}

describe("useBackStackSheet", () => {
  it("Back closes only that sheet and unregisters", () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const host = document.createElement("div");
    const root = createRoot(host);
    let latest = true;
    act(() => {
      root.render(createElement(Probe, { onState: (o: boolean) => { latest = o; } }));
    });
    expect(hasOpenSheet()).toBe(true);
    act(() => {
      closeOpenSheets();
    });
    expect(latest).toBe(false);
    expect(hasOpenSheet()).toBe(false);
    act(() => root.unmount());
  });

  it("two stacked sheets: one Back closes only the top one", () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const host = document.createElement("div");
    const root = createRoot(host);
    const state = { profile: true, del: true };
    function Two() {
      const [profile, setProfile] = useState(true);
      const [del, setDel] = useState(true);
      state.profile = profile;
      state.del = del;
      useBackStackSheet(profile, () => setProfile(false));
      useBackStackSheet(del, () => setDel(false));
      return null;
    }
    act(() => root.render(createElement(Two)));
    act(() => closeOpenSheets());
    expect(state).toEqual({ profile: true, del: false });
    expect(hasOpenSheet()).toBe(true);
    act(() => closeOpenSheets());
    expect(state).toEqual({ profile: false, del: false });
    expect(hasOpenSheet()).toBe(false);
    act(() => root.unmount());
  });

  it("a sheet that ignores close stays registered for the next Back", () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const host = document.createElement("div");
    const root = createRoot(host);
    function Stubborn() {
      useBackStackSheet(true, () => undefined);
      return null;
    }
    act(() => root.render(createElement(Stubborn)));
    act(() => closeOpenSheets());
    expect(hasOpenSheet()).toBe(true);
    act(() => root.unmount());
    expect(hasOpenSheet()).toBe(false);
  });
});
