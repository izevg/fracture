import { Server } from "lucide-react";

import { NeoBadge } from "@/design-system/neo";
import { securityLabel, transportLabel } from "@/features/profile";
import { DIRECT_PATH_LABEL, ICE_SIGNALING_LABEL, WEBRTC_SIGNALING_LABEL } from "@/shared/constants";
import { formatPingWithUnit } from "@/shared/format/metric";
import { cn } from "@/shared/ui/utils";
import type { ProfileDescriptor, TransportPathMetrics } from "@/types";

const pathLabels = {
  direct: DIRECT_PATH_LABEL,
  vk_turn: ICE_SIGNALING_LABEL,
  telemost_sfu: WEBRTC_SIGNALING_LABEL,
};

export function ServerCards({ profiles, selectedTag, paths = [], disabled, onSelect }: {
  profiles: ProfileDescriptor[];
  selectedTag: string | null;
  paths?: readonly TransportPathMetrics[];
  disabled?: boolean;
  onSelect: (tag: string) => void;
}) {
  return (
    <ul className="grid gap-3">
      {profiles.map((profile) => {
        const selected = profile.tag === selectedTag;
        const measured = paths.find((path) => path.active) ?? paths.find((path) => path.kind === "direct");
        const kinds = selected ? [...new Set(paths.filter((path) => path.availability !== "not_configured").map((path) => path.kind))] : [];
        return (
          <li key={profile.tag} className="min-w-0">
            <button type="button" aria-pressed={selected} disabled={disabled || selected}
              onClick={() => onSelect(profile.tag)}
              className={cn(
                "neo-focus-ring flex min-h-11 w-full items-center gap-3 rounded-lg border border-l-4 bg-surface-container p-4 text-left",
                selected ? "border-primary-fixed/45 border-l-primary-fixed" : "border-outline-variant/40 border-l-transparent hover:bg-surface-container-high",
                disabled && "opacity-60",
              )}
            >
              <Server aria-hidden className={cn("size-5 shrink-0", selected ? "text-primary-fixed" : "text-tertiary-fixed")} />
              <span className="grid min-w-0 flex-1 gap-1.5">
                <span className="flex flex-wrap items-center gap-x-2 gap-y-1">
                  <span className={cn("font-display font-semibold break-words", selected && "text-primary-fixed")}>{profile.display_name}</span>
                  {selected && <NeoBadge variant="connected">Активен</NeoBadge>}
                </span>
                <span className="font-mono text-xs text-on-surface-variant">
                  {profile.protocol.toUpperCase()} · {transportLabel(profile.transport)} · {securityLabel(profile.security)}
                </span>
                <span className="flex flex-wrap gap-1.5">
                  {(kinds.length ? kinds : ["direct" as const]).map((kind) => <NeoBadge key={kind}>{pathLabels[kind]}</NeoBadge>)}
                </span>
              </span>
              <span className="shrink-0 text-right font-mono text-xs text-tertiary-fixed">
                {formatPingWithUnit(selected ? measured?.ping_ms : null)}
                <span className="block text-on-surface-variant">Пинг</span>
              </span>
            </button>
          </li>
        );
      })}
    </ul>
  );
}
