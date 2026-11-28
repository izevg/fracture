import { Globe, Smartphone, Waypoints } from "lucide-react";
import * as React from "react";

import { cn } from "@/shared/ui/utils";

export type NeoTopologyOrientation = "horizontal" | "vertical";

export interface NeoTopologyNodeLabels {
  client?: string;
  xray?: string;
  server?: string;
}

export interface NeoTopologySegmentLabels {
  clientToXray?: string;
  xrayToServer?: string;
}

export interface NeoTopologyProps extends React.HTMLAttributes<HTMLDivElement> {
  orientation?: NeoTopologyOrientation;
  labels?: NeoTopologyNodeLabels;
  segmentLabels?: NeoTopologySegmentLabels;
  flowActive?: boolean;
  /** Labels the client→Xray hop: `tunnel` = TUN, `proxy` = SOCKS/HTTP. */
  mode?: "proxy" | "tunnel";
}

export const TOPOLOGY_MODE_SEGMENT_LABEL = {
  proxy: "SOCKS/HTTP",
  tunnel: "TUN",
} as const;

const defaultLabels: Required<NeoTopologyNodeLabels> = {
  client: "Локально",
  xray: "Ядро Xray",
  server: "Интернет",
};

type TopologyConnectorProps = {
  orientation: NeoTopologyOrientation;
  tone: "muted" | "primary" | "cyan";
  label?: string;
  flowActive: boolean;
};

function TopologyConnector({ orientation, tone, label, flowActive }: TopologyConnectorProps) {
  const isHorizontal = orientation === "horizontal";

  const toneClassName =
    tone === "primary"
      ? "text-primary-fixed shadow-[0_0_10px_var(--neo-glow-primary-soft)]"
      : tone === "cyan"
        ? "text-tertiary-fixed shadow-[0_0_10px_var(--neo-glow-tertiary-soft)]"
        : "text-outline-variant/70";

  return (
    <div
      className={cn(
        "relative flex items-center justify-center",
        isHorizontal
          ? "my-4 min-w-[50px] flex-1 md:my-0"
          : "mx-auto min-h-[50px] w-full max-w-[2px] flex-1",
      )}
    >
      <svg
        aria-hidden
        className={cn(
          "absolute text-current",
          toneClassName,
          isHorizontal
            ? "left-0 top-1/2 h-[10px] w-full -translate-y-1/2"
            : "left-1/2 top-0 h-full w-[10px] -translate-x-1/2",
        )}
        preserveAspectRatio="none"
        viewBox={isHorizontal ? "0 0 100 10" : "0 0 10 100"}
      >
        <line
          className={cn(
            "stroke-[2]",
            flowActive ? "neo-topology-line" : "opacity-70",
          )}
          x1={isHorizontal ? "0" : "5"}
          y1={isHorizontal ? "5" : "0"}
          x2={isHorizontal ? "100" : "5"}
          y2={isHorizontal ? "5" : "100"}
          stroke="currentColor"
        />
      </svg>
      {isHorizontal && flowActive ? (
        <div aria-hidden className="neo-topology-flow-track">
          <span
            className={cn(
              "neo-topology-flow-segment",
              tone === "primary"
                ? "neo-topology-flow-segment-primary"
                : tone === "cyan"
                  ? "neo-topology-flow-segment-cyan"
                  : "neo-topology-flow-segment-muted",
            )}
          />
        </div>
      ) : null}

      {label ? (
        <span
          className={cn(
            "z-10 hidden rounded border px-2 py-1 font-code-sm text-[10px] md:block",
            tone === "primary"
              ? "border-primary-fixed/50 bg-surface text-primary-fixed neo-text-glow-primary"
              : tone === "cyan"
                ? "border-tertiary-fixed/40 bg-surface text-tertiary-fixed"
                : "border-outline-variant bg-surface text-on-surface-variant",
          )}
        >
          {label}
        </span>
      ) : null}
    </div>
  );
}

type TopologyNodeProps = {
  kind: "client" | "xray" | "server";
  label: string;
  flowActive: boolean;
};

function TopologyNode({ kind, label, flowActive }: TopologyNodeProps) {
  if (kind === "xray") {
    return (
      <div className="z-10 flex flex-col items-center gap-2 md:gap-3">
        <div className="relative flex size-16 items-center justify-center rounded-xl border border-primary-fixed bg-surface-container-highest neo-connected-glow-reduced md:size-20">
          {flowActive ? (
            <>
              <div className="absolute inset-0 rounded-xl border border-primary-fixed neo-animate-pulse-glow opacity-50" />
              <div className="absolute inset-0 rounded-xl border border-primary-fixed neo-animate-ping-ring opacity-20" />
            </>
          ) : (
            <div className="absolute inset-0 rounded-xl border border-primary-fixed/50 opacity-40" />
          )}
          <Waypoints
            aria-hidden
            className="relative z-10 size-8 text-primary-fixed neo-text-glow-primary md:size-9"
          />
        </div>
        <span className="font-code-sm text-code-sm text-primary-fixed neo-text-glow-primary">
          {label}
        </span>
      </div>
    );
  }

  const isServer = kind === "server";

  return (
    <div className="z-10 flex flex-col items-center gap-2 md:gap-3">
      <div
        className={cn(
          "flex size-16 items-center justify-center rounded-full bg-surface-container shadow-[0_0_15px_rgba(0,0,0,0.5)]",
          isServer
            ? "border border-tertiary-fixed/30 shadow-[0_0_15px_var(--neo-glow-tertiary-soft)]"
            : "border-2 border-outline-variant",
        )}
      >
        {isServer ? (
          <Globe aria-hidden className="size-8 text-tertiary-fixed md:size-8" />
        ) : (
          <Smartphone aria-hidden className="size-8 text-on-surface md:size-8" />
        )}
      </div>
      <span
        className={cn(
          "font-code-sm text-code-sm",
          isServer ? "text-tertiary-fixed" : "text-on-surface-variant",
        )}
      >
        {label}
      </span>
    </div>
  );
}

export const NeoTopology = React.forwardRef<HTMLDivElement, NeoTopologyProps>(
  (
    { orientation = "horizontal", labels, segmentLabels, flowActive = false, mode, className, ...props },
    ref,
  ) => {
    const resolvedLabels = { ...defaultLabels, ...labels };
    const isHorizontal = orientation === "horizontal";

    return (
      <div
        ref={ref}
        role="img"
        aria-label={`Маршрут: ${resolvedLabels.client} → ${resolvedLabels.xray} → ${resolvedLabels.server}`}
        className={cn(
          "relative flex items-center justify-between gap-4 px-4 py-8 md:px-12",
          isHorizontal ? "flex-col md:flex-row" : "flex-col",
          className,
        )}
        {...props}
      >
        <TopologyNode kind="client" label={resolvedLabels.client} flowActive={flowActive} />
        <TopologyConnector
          orientation={orientation}
          tone="muted"
          label={segmentLabels?.clientToXray ?? (mode ? TOPOLOGY_MODE_SEGMENT_LABEL[mode] : undefined)}
          flowActive={flowActive}
        />
        <TopologyNode kind="xray" label={resolvedLabels.xray} flowActive={flowActive} />
        <TopologyConnector
          orientation={orientation}
          tone={isHorizontal ? "primary" : "cyan"}
          label={segmentLabels?.xrayToServer}
          flowActive={flowActive}
        />
        <TopologyNode kind="server" label={resolvedLabels.server} flowActive={flowActive} />
      </div>
    );
  },
);

NeoTopology.displayName = "NeoTopology";
