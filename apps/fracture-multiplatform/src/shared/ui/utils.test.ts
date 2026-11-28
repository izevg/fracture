import { describe, expect, it } from "vitest";
import { cn } from "./utils";

describe("cn", () => {
  it("lets the later conflicting padding win", () => {
    expect(cn("p-2", "p-4")).toBe("p-4");
    expect(cn("px-2 py-1", "px-6")).toBe("py-1 px-6");
  });

  it("lets the later conflicting text colour win but keeps text size", () => {
    expect(cn("text-sm text-red-500", "text-blue-500")).toBe("text-sm text-blue-500");
  });

  it("drops falsy values and keeps non-conflicting classes", () => {
    expect(cn("flex", false, undefined, { hidden: false, "gap-2": true })).toBe("flex gap-2");
  });
});
