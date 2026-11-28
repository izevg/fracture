import { NeoBadge } from "@/design-system/neo";
import { actionableUnavailableCopy } from "@/shared/copy/emptyStates";
import {
  featureLabel,
  featureStateLabel,
} from "@/features/profile/presentation";
import { cn } from "@/shared/ui/utils";
import type { FeatureAvailability, FeatureState } from "@/types";

export interface FeatureGateRowProps {
  availability: FeatureAvailability;
  className?: string;
}

function stateBadgeVariant(state: FeatureState): "success" | "default" | "telemetry" {
  if (state === "available") {
    return "success";
  }
  if (state === "requires_runtime" || state === "requires_permission") {
    return "telemetry";
  }
  return "default";
}

export function FeatureGateRow({ availability, className }: FeatureGateRowProps) {
  const unavailable = availability.state !== "available";
  const localized = unavailable
    ? actionableUnavailableCopy(availability.reason, availability.next_action)
    : null;

  return (
    <div
      className={cn(
        "flex flex-col gap-1 rounded-lg border border-outline-variant/20 bg-surface-container-low/50 p-3",
        unavailable && "opacity-80",
        className,
      )}
      aria-disabled={unavailable || undefined}
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <span className="font-label-caps text-label-caps text-on-surface">
          {featureLabel(availability.feature)}
        </span>
        <NeoBadge variant={stateBadgeVariant(availability.state)}>
          {featureStateLabel(availability.state)}
        </NeoBadge>
      </div>

      {localized?.reason ? (
        <p className="text-sm text-on-surface-variant">{localized.reason}</p>
      ) : null}

      {unavailable && localized?.nextAction ? (
        <p className="text-xs text-on-surface-variant">
          <span className="font-label-caps text-label-caps uppercase tracking-widest text-outline">
            Действие:{" "}
          </span>
          {localized.nextAction}
        </p>
      ) : null}
    </div>
  );
}
