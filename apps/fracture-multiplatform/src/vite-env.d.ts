/// <reference types="vite/client" />

declare const __MOCK_IPC__: boolean;

interface Window {
  /** Android hardware Back bridge (BE-07 MainActivity). */
  __fractureBack?: () => "handled" | "unhandled";
  /** Browser mock controls (`pnpm dev:web`). */
  __fractureMock?: {
    reconnectBlip: () => void;
    serviceRestart: () => void;
    restartMetricsSession: () => void;
    setDelays: (enabled: boolean) => void;
  };
}
