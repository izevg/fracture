import type { DesktopUpdate, TvPairingMode } from "@/types";

export type MobileScreenId = "connection" | "subscriptions" | "routing" | "advanced" | "setup-wizard";
export type MobileVariant = "mobile" | "tablet" | "tv";
export type UpdateOffer = Extract<DesktopUpdate, { status: "available" }>;

export type MobileOverlay =
  | { kind: "permissions" }
  | { kind: "update"; offer: UpdateOffer }
  | { kind: "whats-new"; offer?: UpdateOffer }
  | { kind: "pairing"; mode: TvPairingMode }
  | { kind: "logs" };

export type NavigationState = {
  screen: MobileScreenId;
  explicit: boolean;
  overlay: MobileOverlay | null;
};

type NavigationEvent =
  | { type: "navigate"; screen: MobileScreenId }
  | { type: "open"; overlay: MobileOverlay }
  | { type: "back" };

export const initialNavigation: NavigationState = {
  screen: "connection",
  explicit: false,
  overlay: null,
};

export function reduceNavigation(state: NavigationState, event: NavigationEvent): NavigationState {
  switch (event.type) {
    case "navigate":
      return { screen: event.screen, explicit: true, overlay: null };
    case "open":
      return { ...state, overlay: event.overlay };
    case "back":
      return { ...state, overlay: null };
  }
}
