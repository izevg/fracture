import { Power } from "lucide-react";
import * as React from "react";

import {
  isConnectingVisual,
  type ConnectionPhase,
} from "@/shared/connection/phase";
import { cn } from "@/shared/ui/utils";

export type NeoConnectionToggleSize = "sm" | "md" | "lg";

export interface NeoConnectionToggleProps {
  connected: boolean;
  /** When true, shows connecting visuals while `connected` is false. */
  connecting?: boolean;
  /** Prefer this over connected/connecting — green only when connected. */
  phase?: ConnectionPhase;
  onToggle: () => void;
  label: string;
  size?: NeoConnectionToggleSize;
  disabled?: boolean;
  className?: string;
}

const sizeConfig: Record<
  NeoConnectionToggleSize,
  {
    container: string;
    outerRing: string;
    innerRing: string;
    button: string;
    icon: string;
    labelMax: string;
  }
> = {
  sm: {
    container: "size-28",
    outerRing: "size-28",
    innerRing: "size-24",
    button: "size-20",
    icon: "size-8",
    labelMax: "max-w-28",
  },
  md: {
    container: "size-64 md:size-80",
    outerRing: "size-64 md:size-80",
    innerRing: "size-56 md:size-72",
    button: "size-40 md:size-48",
    icon: "size-12 md:size-16",
    labelMax: "max-w-64 md:max-w-80",
  },
  lg: {
    container: "size-72 md:size-96",
    outerRing: "size-72 md:size-96",
    innerRing: "size-64 md:size-80",
    button: "size-48 md:size-64",
    icon: "size-16 md:size-20",
    labelMax: "max-w-72 md:max-w-96",
  },
};

export const NeoConnectionToggle = React.forwardRef<
  HTMLButtonElement,
  NeoConnectionToggleProps
>(
  (
    {
      connected,
      connecting = false,
      phase,
      onToggle,
      label,
      size = "md",
      disabled = false,
      className,
    },
    ref,
  ) => {
    const resolvedPhase: ConnectionPhase =
      phase ??
      (connected ? "connected" : connecting ? "connecting" : "idle");
    const isActive = resolvedPhase === "connected";
    const isReconnecting = resolvedPhase === "reconnecting";
    const isConnecting =
      !isActive && (isConnectingVisual(resolvedPhase) || (connecting && !connected));
    const dims = sizeConfig[size];
    const ringCenter =
      "pointer-events-none absolute left-1/2 top-1/2 -translate-x-1/2 -translate-y-1/2 rounded-full";

    return (
      <div
        className={cn(
          "flex shrink-0 flex-col items-center gap-3",
          className,
        )}
      >
        <div
          className={cn(
            "group relative flex items-center justify-center",
            dims.container,
          )}
        >
          <div
            aria-hidden
            className={cn(
              ringCenter,
              "border border-outline-variant/30 opacity-50",
              dims.outerRing,
              isActive &&
                "border-primary-fixed/20 transition-transform duration-500 ease-out group-hover:scale-110",
            )}
          />
          <div
            aria-hidden
            className={cn(
              ringCenter,
              "border border-dashed border-outline-variant/50 opacity-30",
              dims.innerRing,
              isActive && "border-primary-fixed/40 opacity-50",
              isConnecting &&
                !isReconnecting &&
                "neo-animate-ping-ring border-secondary-fixed/50 opacity-60",
              isReconnecting &&
                "neo-animate-ping-ring border-secondary-fixed opacity-70",
            )}
          />
          {size === "lg" && isActive && (
            <>
              <div
                aria-hidden
                className={cn(
                  ringCenter,
                  "scale-[1.15] border border-primary-fixed/20 transition-transform duration-500 ease-out group-hover:scale-[1.2]",
                  dims.button,
                )}
              />
              <div
                aria-hidden
                className={cn(
                  ringCenter,
                  "scale-[1.3] border border-primary-fixed/40 opacity-50 transition-transform duration-700 ease-out group-hover:scale-[1.35]",
                  dims.button,
                )}
              />
            </>
          )}

          <button
            ref={ref}
            type="button"
            data-connection-toggle=""
            data-focus-key="connection-toggle"
            onClick={onToggle}
            disabled={disabled}
            aria-pressed={isActive}
            aria-busy={isConnecting}
            aria-label={label}
            className={cn(
              "neo-glass-panel neo-active-press neo-focus-ring relative z-10 flex cursor-pointer items-center justify-center rounded-full border transition-[transform,opacity,border-color,background-color,color] duration-200 ease-out",
              "hover:scale-[1.03]",
              dims.button,
              isActive &&
                "border-primary-fixed bg-primary-container/10 text-primary-fixed neo-connected-glow neo-animate-pulse-glow neo-hover-glow",
              isConnecting &&
                "border-secondary-fixed/60 bg-surface-container text-secondary-fixed neo-connected-glow-reduced",
              isReconnecting &&
                "border-secondary-fixed bg-secondary-container/10 text-secondary-fixed",
              !isActive &&
                !isConnecting &&
                "border-outline-variant/30 text-on-surface-variant hover:border-outline-variant/50 hover:text-on-surface",
              size === "lg" &&
                isActive &&
                "neo-hover-glow-emphasis bg-surface-container",
              disabled && "pointer-events-none opacity-50",
            )}
          >
            <Power
              aria-hidden
              className={cn(
                "transition-colors duration-300",
                dims.icon,
                isActive && "neo-text-glow-primary fill-primary-fixed/20",
                isConnecting && "neo-verified-pulse opacity-80 text-secondary-fixed",
              )}
              strokeWidth={1.5}
            />
            {isConnecting && (
              <span
                aria-hidden
                className="neo-connecting-dots absolute bottom-4 left-1/2 -translate-x-1/2"
              >
                <span className="size-1.5 rounded-full bg-secondary-fixed" />
                <span className="size-1.5 rounded-full bg-secondary-fixed" />
                <span className="size-1.5 rounded-full bg-secondary-fixed" />
              </span>
            )}
          </button>
        </div>

        <span
          title={label}
          className={cn(
            "truncate px-2 text-center font-label-caps text-label-caps uppercase tracking-widest transition-colors duration-300",
            dims.labelMax,
            isActive && "text-primary-fixed neo-text-glow-primary",
            isConnecting && "text-secondary-fixed",
            !isActive && !isConnecting && "text-on-surface-variant",
            size === "lg" && "tracking-[0.2em]",
          )}
        >
          {label}
        </span>
      </div>
    );
  },
);

NeoConnectionToggle.displayName = "NeoConnectionToggle";
