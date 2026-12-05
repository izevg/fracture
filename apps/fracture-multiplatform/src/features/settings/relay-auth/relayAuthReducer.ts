import type { VkAuthStatus, VkTurnTestResult } from "@/types";

export type RelayAuthPhase =
  | "loading"
  | "ready"
  | "signing_in"
  | "signing_out"
  | "testing";

export interface RelayAuthState {
  phase: RelayAuthPhase;
  status: VkAuthStatus;
  lastTest: VkTurnTestResult | null;
  error: string | null;
  browserFlowOpen: boolean;
}

export type RelayAuthEvent =
  | { type: "loaded"; status: VkAuthStatus }
  | { type: "load_failed"; message: string }
  | { type: "login_start" }
  | { type: "login_done"; status: VkAuthStatus }
  | { type: "login_failed"; message: string }
  | { type: "browser_flow_open" }
  | { type: "browser_flow_close" }
  | { type: "logout_start" }
  | { type: "logout_done"; status: VkAuthStatus }
  | { type: "logout_failed"; message: string }
  | { type: "test_start" }
  | { type: "test_done"; result: VkTurnTestResult }
  | { type: "test_failed"; message: string };

export const INITIAL_RELAY_AUTH_STATE: RelayAuthState = {
  phase: "loading",
  status: { connected: false },
  lastTest: null,
  error: null,
  browserFlowOpen: false,
};

export function reduceRelayAuth(state: RelayAuthState, event: RelayAuthEvent): RelayAuthState {
  switch (event.type) {
    case "loaded":
      return {
        ...state,
        phase: "ready",
        status: event.status,
        error: null,
      };
    case "load_failed":
      return {
        ...state,
        phase: "ready",
        error: event.message,
      };
    case "login_start":
      return {
        ...state,
        phase: "signing_in",
        lastTest: null,
        error: null,
      };
    case "login_done":
      return {
        phase: "ready",
        status: event.status,
        lastTest: null,
        error: null,
        browserFlowOpen: false,
      };
    case "login_failed":
      return {
        ...state,
        phase: "ready",
        error: event.message,
      };
    case "browser_flow_open":
      return {
        ...state,
        browserFlowOpen: true,
        error: null,
      };
    case "browser_flow_close":
      return {
        ...state,
        browserFlowOpen: false,
        error: null,
      };
    case "logout_start":
      return {
        ...state,
        phase: "signing_out",
        error: null,
      };
    case "logout_done":
      return {
        phase: "ready",
        status: event.status,
        lastTest: null,
        error: null,
        browserFlowOpen: false,
      };
    case "logout_failed":
      return {
        ...state,
        phase: "ready",
        error: event.message,
      };
    case "test_start":
      return {
        ...state,
        phase: "testing",
        lastTest: null,
        error: null,
      };
    case "test_done":
      return {
        ...state,
        phase: "ready",
        lastTest: event.result,
        error: null,
      };
    case "test_failed":
      return {
        ...state,
        phase: "ready",
        lastTest: null,
        error: event.message,
      };
  }
}

export function isRelayAuthBusy(state: RelayAuthState): boolean {
  return state.phase !== "ready";
}
