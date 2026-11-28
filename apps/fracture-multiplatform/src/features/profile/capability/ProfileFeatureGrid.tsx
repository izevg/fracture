import {
  groupFeaturesByScope,
  profileFeatureEntries,
} from "@/features/profile/presentation";
import { cn } from "@/shared/ui/utils";
import type { ProfileDescriptor, SubscriptionCapabilities } from "@/types";

import { FeatureGateRow } from "./FeatureGateRow";

export interface ProfileFeatureGridProps {
  capabilities?: SubscriptionCapabilities;
  profile?: ProfileDescriptor;
  className?: string;
  compact?: boolean;
}

export function ProfileFeatureGrid({
  capabilities,
  profile,
  className,
  compact = false,
}: ProfileFeatureGridProps) {
  if (!capabilities) {
    return (
      <p className={cn("text-sm text-on-surface-variant", className)}>
        Нет данных о возможностях профиля
      </p>
    );
  }

  const entries = profileFeatureEntries(capabilities, profile);

  if (entries.length === 0) {
    return (
      <p className={cn("text-sm text-on-surface-variant", className)}>
        Нет данных о возможностях профиля
      </p>
    );
  }

  const groups = groupFeaturesByScope(entries);

  return (
    <div className={cn("flex flex-col gap-4", className)}>
      {groups.map((group) => (
        <section key={group.scope} aria-label={group.label} className="flex flex-col gap-2">
          <div className="space-y-1">
            <h3 className="text-xs font-medium uppercase tracking-wide text-on-surface-variant">
              {group.label}
            </h3>
            <p className="text-sm text-on-surface-variant">{group.blurb}</p>
          </div>
          <div
            className={cn(
              "grid gap-2",
              compact ? "grid-cols-1" : "grid-cols-1 sm:grid-cols-2",
            )}
          >
            {group.features.map((entry) => (
              <FeatureGateRow key={entry.feature} availability={entry} />
            ))}
          </div>
        </section>
      ))}
    </div>
  );
}
