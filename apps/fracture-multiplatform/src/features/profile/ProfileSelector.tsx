import { Check } from "lucide-react";

import { NeoPanel } from "@/design-system/neo";
import {
  securityLabel,
  supportedProfiles,
  transportLabel,
  unsupportedProfiles,
} from "@/features/profile/presentation";
import { cn } from "@/shared/ui/utils";
import type { SubscriptionCapabilities } from "@/types";

import { CapabilityBadge } from "@/features/profile/capability/CapabilityBadge";
import { UnsupportedReason } from "@/features/profile/capability/UnsupportedReason";

export interface ProfileSelectorProps {
  capabilities: SubscriptionCapabilities | null;
  selectedTag: string | null;
  notice?: string | null;
  busy?: boolean;
  onSelect: (tag: string) => void;
  compact?: boolean;
}

function ProfileRowBadges({
  profile,
  compact,
}: {
  profile: { transport: Parameters<typeof transportLabel>[0]; security: Parameters<typeof securityLabel>[0]; flow?: string | null };
  compact?: boolean;
}) {
  return (
    <div className={cn("flex flex-wrap gap-1.5", compact && "gap-1")}>
      <CapabilityBadge variant="protocol" value="VLESS" />
      <CapabilityBadge variant="transport" value={transportLabel(profile.transport)} />
      <CapabilityBadge variant="security" value={securityLabel(profile.security)} />
      {profile.flow ? (
        <CapabilityBadge variant="flow" value={profile.flow} />
      ) : null}
    </div>
  );
}

export function ProfileSelector({
  capabilities,
  selectedTag,
  notice,
  busy = false,
  onSelect,
  compact = false,
}: ProfileSelectorProps) {
  const supported = supportedProfiles(capabilities);
  const unsupported = unsupportedProfiles(capabilities);
  const skippedErrors = capabilities?.skipped_errors ?? [];

  if (!capabilities || supported.length === 0) {
    return (
      <div className="space-y-3">
        {notice ? (
          <div
            role="status"
            className="rounded-md border border-outline-variant/30 bg-surface-container-low p-3 text-sm text-on-surface-variant"
          >
            {notice}
          </div>
        ) : null}
        <NeoPanel className={cn("p-4", compact && "p-3")}>
          <p className="text-sm text-on-surface-variant">
            Нет поддерживаемых профилей. Импортируйте подписку с VLESS Reality, XHTTP или WS.
          </p>
          {unsupported.length > 0 || skippedErrors.length > 0 ? (
            <div className="mt-3 space-y-2">
              <UnsupportedReason
                warnings={unsupported.flatMap((profile) => profile.warnings ?? [])}
                skipped_errors={skippedErrors}
                compact={compact}
              />
            </div>
          ) : null}
        </NeoPanel>
      </div>
    );
  }

  return (
    <div className="space-y-3">
      {notice ? (
        <div
          role="status"
          className="rounded-md border border-outline-variant/30 bg-surface-container-low p-3 text-sm text-on-surface-variant"
        >
          {notice}
        </div>
      ) : null}

      <div className={cn("space-y-2", compact && "space-y-1.5")}>
        {supported.map((profile) => {
          const selected = selectedTag === profile.tag;

          return (
            <NeoPanel
              key={profile.tag}
              interactive
              clickable={!busy}
              active={selected}
              className={cn(
                "neo-focus-ring p-3 transition-colors",
                compact && "p-2.5",
                busy && "pointer-events-none opacity-60",
              )}
              role="button"
              tabIndex={busy ? -1 : 0}
              aria-pressed={selected}
              aria-disabled={busy || undefined}
              onClick={() => {
                if (!busy) {
                  onSelect(profile.tag);
                }
              }}
              onKeyDown={(event) => {
                if (busy) {
                  return;
                }
                if (event.key === "Enter" || event.key === " ") {
                  event.preventDefault();
                  onSelect(profile.tag);
                }
              }}
            >
              <div className="flex items-start justify-between gap-3">
                <div className="min-w-0 flex-1 space-y-2">
                  <div className="flex flex-wrap items-center gap-2">
                    <p
                      className={cn(
                        "font-display text-on-surface",
                        compact ? "text-sm" : "text-headline-lg-mobile md:text-base",
                        selected && "text-primary-fixed",
                      )}
                    >
                      {profile.display_name || profile.tag}
                    </p>
                    {selected ? (
                      <Check className="size-4 shrink-0 text-primary-fixed" aria-hidden />
                    ) : null}
                  </div>
                  <ProfileRowBadges profile={profile} compact={compact} />
                </div>
              </div>
            </NeoPanel>
          );
        })}
      </div>

      {unsupported.length > 0 ? (
        <div className="space-y-2">
          <p className="font-label-caps text-label-caps text-on-surface-variant">
            Неподдерживаемые профили
          </p>
          {unsupported.map((profile) => (
            <NeoPanel
              key={profile.tag}
              className={cn(
                "border-outline-variant/15 bg-surface-container-low/40 p-3 opacity-70",
                compact && "p-2.5",
              )}
              aria-disabled
            >
              <div className="space-y-2">
                <p className={cn("text-on-surface-variant", compact ? "text-sm" : "text-base")}>
                  {profile.display_name || profile.tag}
                </p>
                <ProfileRowBadges profile={profile} compact={compact} />
                <UnsupportedReason warnings={profile.warnings} compact={compact} />
              </div>
            </NeoPanel>
          ))}
          {skippedErrors.length > 0 ? (
            <UnsupportedReason skipped_errors={skippedErrors} compact={compact} />
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
