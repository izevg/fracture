import { describe, expect, it } from "vitest";

import { formatBuild, selectBuildMismatch } from "../selectBuildMismatch";

const a = { version: "1.0.6", git_sha: "b6eaed8e1234" };

describe("selectBuildMismatch", () => {
  it("matches identical builds", () => {
    expect(selectBuildMismatch(a, { ...a })).toEqual({ kind: "match" });
  });

  it("flags sha mismatch with equal version", () => {
    const s = { version: "1.0.6", git_sha: "0000000" };
    expect(selectBuildMismatch(a, s)).toEqual({ kind: "mismatch", app: a, service: s });
  });

  it("flags version mismatch with equal sha", () => {
    const s = { version: "1.0.5", git_sha: a.git_sha };
    expect(selectBuildMismatch(a, s).kind).toBe("mismatch");
  });

  it("is unknown when service build is null or undefined", () => {
    expect(selectBuildMismatch(a, null)).toEqual({ kind: "unknown" });
    expect(selectBuildMismatch(a, undefined)).toEqual({ kind: "unknown" });
  });

  it("is unknown when app build is null", () => {
    expect(selectBuildMismatch(null, a)).toEqual({ kind: "unknown" });
    expect(selectBuildMismatch(null, null)).toEqual({ kind: "unknown" });
  });

  it("formats with a 7-char sha", () => {
    expect(formatBuild(a)).toBe("1.0.6 (b6eaed8)");
  });
});
