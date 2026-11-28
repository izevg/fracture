import { useEffect, useRef } from "react";

import { registerSheetCloser } from "@/features/navigation/backStack";

/**
 * Registers a dialog/sheet with the Android Back stack while `open`.
 * Hardware Back closes only the top-most registered sheet.
 */
export function useBackStackSheet(open: boolean, onClose: () => void): void {
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  useEffect(() => {
    if (!open) {
      return;
    }
    return registerSheetCloser(() => {
      onCloseRef.current();
    });
  }, [open]);
}
