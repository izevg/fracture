import { useEffect, useState } from "react";
import type { UnlistenFn } from "@tauri-apps/api/event";

import { getDesktopUpdateNotice, listenDesktopUpdateNotice } from "@/shared/ipc/tauri";
import type { DesktopUpdate } from "@/types";

type Offer = Extract<DesktopUpdate, { status: "available" }>;

export function useDesktopUpdateNotice(): Offer | null {
  const [notice, setNotice] = useState<Offer | null>(null);

  useEffect(() => {
    let disposed = false;
    let eventReceived = false;
    let unlisten: UnlistenFn | undefined;
    function receive(update: DesktopUpdate | null) {
      if (!disposed) {
        setNotice(update?.status === "available" ? update : null);
      }
    }

    async function listen() {
      try {
        const stop = await listenDesktopUpdateNotice((update) => {
          eventReceived = true;
          receive(update);
        });
        if (disposed) {
          stop();
          return;
        }
        unlisten = stop;
      } catch (error) {
        console.warn("[fracture] cannot listen for desktop update notices", error);
      }
      try {
        const update = await getDesktopUpdateNotice();
        if (!eventReceived) {
          receive(update);
        }
      } catch (error) {
        console.warn("[fracture] cannot load desktop update notice", error);
      }
    }

    void listen();
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  return notice;
}
