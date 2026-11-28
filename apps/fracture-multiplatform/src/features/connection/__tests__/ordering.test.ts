import { describe, expect, it } from "vitest";

import type { StatusView } from "@/types";

import { applyOrdered, applyOrderedStatus, isStaleSeq } from "@/features/connection/ordering";

describe("isStaleSeq", () => {
  it("treats missing seq as always-newer", () => {
    expect(isStaleSeq(undefined, 10)).toBe(false);
    expect(isStaleSeq(4, undefined)).toBe(false);
    expect(isStaleSeq(undefined, undefined)).toBe(false);
  });

  it("drops incoming seq less than or equal to last applied", () => {
    expect(isStaleSeq(3, 3)).toBe(true);
    expect(isStaleSeq(2, 3)).toBe(true);
    expect(isStaleSeq(4, 3)).toBe(false);
  });
});

describe("applyOrdered", () => {
  it("keeps current when incoming seq is stale", () => {
    const current = { seq: 5, label: "current" };
    const incoming = { seq: 5, label: "incoming" };
    expect(applyOrdered(current, incoming, (value) => value.seq)).toBe(current);
  });

  it("applies incoming when seq is newer or missing", () => {
    const current = { seq: 5, label: "current" };
    expect(applyOrdered(current, { seq: 6, label: "next" }, (value) => value.seq)).toEqual({
      seq: 6,
      label: "next",
    });
    expect(
      applyOrdered<{ seq?: number; label: string }>(
        current,
        { label: "no-seq" },
        (value) => value.seq,
      ),
    ).toEqual({ label: "no-seq" });
  });

  it("treats seq 0 as missing", () => {
    expect(isStaleSeq(0, 10)).toBe(false);
    expect(isStaleSeq(1, 0)).toBe(false);
    const current = { seq: 0, label: "boot" };
    expect(applyOrdered(current, { seq: 1, label: "n" }, (v) => v.seq).label).toBe("n");
  });

  it("accepts seq regression when generated_at is newer (service restart)", () => {
    const current = { seq: 50, at: 1000, label: "old" };
    const next = { seq: 2, at: 2000, label: "new" };
    expect(applyOrdered(current, next, (v) => v.seq, (v) => v.at)).toBe(next);
  });

  it("drops older generated_at with lower seq", () => {
    const current = { seq: 50, at: 2000, label: "cur" };
    const older = { seq: 2, at: 1000, label: "old" };
    expect(applyOrdered(current, older, (v) => v.seq, (v) => v.at)).toBe(current);
  });

  it("rejects older generated_at even with a higher seq (old process after restart)", () => {
    const current = { seq: 2, at: 2000, label: "cur" };
    const older = { seq: 50, at: 1500, label: "old-process" };
    expect(applyOrdered(current, older, (v) => v.seq, (v) => v.at)).toBe(current);
  });
});

describe("applyOrderedStatus", () => {
  type Snap = { boot_id?: string; seq?: number; generated_at_ms?: number };
  const view = (snapshot: Snap): StatusView =>
    ({ snapshot }) as unknown as StatusView;

  const cases: Array<{
    name: string;
    cur: Snap;
    inc: Snap;
    winner: "incoming" | "current";
  }> = [
    {
      name: "same boot, seq up + time back -> incoming",
      cur: { boot_id: "a", seq: 5, generated_at_ms: 2000 },
      inc: { boot_id: "a", seq: 6, generated_at_ms: 1000 },
      winner: "incoming",
    },
    {
      name: "same boot, seq down + time forward -> current",
      cur: { boot_id: "a", seq: 5, generated_at_ms: 1000 },
      inc: { boot_id: "a", seq: 4, generated_at_ms: 2000 },
      winner: "current",
    },
    {
      name: "different boot, time forward + seq down -> incoming",
      cur: { boot_id: "a", seq: 50, generated_at_ms: 1000 },
      inc: { boot_id: "b", seq: 1, generated_at_ms: 2000 },
      winner: "incoming",
    },
    {
      name: "different boot, time back -> current",
      cur: { boot_id: "a", seq: 5, generated_at_ms: 2000 },
      inc: { boot_id: "b", seq: 9, generated_at_ms: 1000 },
      winner: "current",
    },
    {
      name: "different boot, no times -> incoming",
      cur: { boot_id: "a", seq: 50 },
      inc: { boot_id: "b", seq: 1 },
      winner: "incoming",
    },
    {
      name: "legacy (no boot_id): seq down + time forward -> incoming",
      cur: { seq: 50, generated_at_ms: 1000 },
      inc: { seq: 2, generated_at_ms: 2000 },
      winner: "incoming",
    },
    {
      name: "legacy: older time -> current",
      cur: { seq: 5, generated_at_ms: 2000 },
      inc: { seq: 9, generated_at_ms: 1000 },
      winner: "current",
    },
    {
      name: "one side missing boot_id falls back to legacy",
      cur: { boot_id: "a", seq: 5, generated_at_ms: 2000 },
      inc: { seq: 9, generated_at_ms: 1000 },
      winner: "current",
    },
  ];

  it.each(cases)("$name", ({ cur, inc, winner }) => {
    const current = view(cur);
    const incoming = view(inc);
    expect(applyOrderedStatus(current, incoming)).toBe(
      winner === "incoming" ? incoming : current,
    );
  });

  it("accepts first status", () => {
    const incoming = view({ seq: 1 });
    expect(applyOrderedStatus(null, incoming)).toBe(incoming);
  });
});
