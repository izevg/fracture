import { useCallback, useRef, useState } from "react";

import * as api from "@/shared/ipc/tauri";

/**
 * Android VPN consent state.
 *
 * - `recheckPassive` uses the non-UI `checkAndroidVpnPermission` path and is the
 *   only call allowed from focus/resume handlers.
 * - `requestFromUserTap` launches the system dialog and must be called only
 *   from an explicit user action.
 * - `pendingUserActionRef` is true only while a launched dialog has not yet
 *   returned a result.
 */
export function useVpnPermission(onPermissionResult?: (granted: boolean) => void) {
  const [granted, setGranted] = useState(false);
  const pendingUserActionRef = useRef(false);
  const onResultRef = useRef(onPermissionResult);
  onResultRef.current = onPermissionResult;

  const recheckPassive = useCallback(async (): Promise<boolean | null> => {
    try {
      const result = await api.checkAndroidVpnPermission();
      // Dialog result is back (granted or denied): no longer pending.
      pendingUserActionRef.current = false;
      setGranted(result.granted);
      // A grant observed passively (dialog finished while we were backgrounded)
      // must reach the onboarding machine, not only local state.
      if (result.granted) {
        onResultRef.current?.(true);
      }
      return result.granted;
    } catch (error: unknown) {
      console.warn("[fracture] VPN permission re-check failed", error);
      return null;
    }
  }, []);

  /** Returns the dialog result; throws on IPC failure. */
  const requestFromUserTap = useCallback(async () => {
    pendingUserActionRef.current = true;
    try {
      const result = await api.prepareAndroidVpn();
      // prepareVpn resolves only after the activity result: dialog is done.
      pendingUserActionRef.current = false;
      if (result.granted) {
        setGranted(true);
      }
      return result;
    } catch (error) {
      pendingUserActionRef.current = false;
      throw error;
    }
  }, []);

  return { granted, recheckPassive, requestFromUserTap, pendingUserActionRef };
}
