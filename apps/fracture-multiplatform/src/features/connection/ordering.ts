import type { StatusView } from "@/types";

export function isStaleSeq(
  incoming?: number | null,
  last?: number | null,
): boolean {
  // seq 0 / missing means "unknown": always accepted, never a high-water mark.
  if (incoming == null || Number.isNaN(incoming) || incoming === 0) {
    return false;
  }
  if (last == null || Number.isNaN(last) || last === 0) {
    return false;
  }
  return incoming <= last;
}

/**
 * Pick incoming over current unless it is stale. When both carry a timestamp,
 * time decides: an event older in time is rejected whatever its seq (old process
 * with a high seq after restart), a newer one wins even on seq regression
 * (service restarted, per-process counter reset). Without timestamps, seq decides.
 */
export function applyOrdered<T>(
  current: T | null,
  incoming: T,
  seqOf: (value: T) => number | null | undefined,
  timeOf?: (value: T) => number | null | undefined,
): T {
  if (current == null) {
    return incoming;
  }
  const inTime = timeOf?.(incoming);
  const curTime = timeOf?.(current);
  if (inTime != null && curTime != null && inTime !== curTime) {
    return inTime > curTime ? incoming : current;
  }
  return isStaleSeq(seqOf(incoming), seqOf(current)) ? current : incoming;
}

/**
 * Desktop status ordering. Same non-empty boot_id: one service process, its
 * monotonic seq alone decides (wall clock may step). Different non-empty
 * boot_id: new process, time decides, incoming wins when time is unknown/equal.
 * Missing boot_id (legacy service): seq + generated_at_ms via applyOrdered.
 */
export function applyOrderedStatus(
  current: StatusView | null,
  incoming: StatusView,
): StatusView {
  if (current == null) {
    return incoming;
  }
  const curBoot = current.snapshot.boot_id;
  const inBoot = incoming.snapshot.boot_id;
  if (curBoot && inBoot) {
    if (curBoot === inBoot) {
      return isStaleSeq(incoming.snapshot.seq, current.snapshot.seq)
        ? current
        : incoming;
    }
    const inTime = incoming.snapshot.generated_at_ms;
    const curTime = current.snapshot.generated_at_ms;
    if (inTime != null && curTime != null && inTime !== curTime) {
      return inTime > curTime ? incoming : current;
    }
    return incoming;
  }
  return applyOrdered(
    current,
    incoming,
    (view) => view.snapshot.seq,
    (view) => view.snapshot.generated_at_ms,
  );
}
