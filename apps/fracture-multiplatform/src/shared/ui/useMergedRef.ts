import { useCallback, type MutableRefObject, type Ref } from "react";

/** Writes `node` into every provided ref (callback or object). */
export function assignRef<T>(ref: Ref<T> | undefined, node: T | null): void {
  if (typeof ref === "function") {
    ref(node);
  } else if (ref) {
    (ref as MutableRefObject<T | null>).current = node;
  }
}

/** Merge a local ref with a forwarded ref into one stable callback ref. */
export function useMergedRef<T>(
  local: Ref<T> | undefined,
  forwarded: Ref<T> | undefined,
): (node: T | null) => void {
  return useCallback(
    (node: T | null) => {
      assignRef(local, node);
      assignRef(forwarded, node);
    },
    [local, forwarded],
  );
}
