import { useId } from "react";
import { ArrowRightLeft, CircleCheck, Network, Radio, Video } from "lucide-react";

import { NeoButton, NeoPanel } from "@/design-system/neo";
import { formatPingWithUnit } from "@/shared/format/metric";
import { cn } from "@/shared/ui/utils";
import type { FeatureVariant, TransportPathMetrics } from "@/types";

const pathIcon = { direct: Network, vk_turn: Radio, telemost_sfu: Video };
const unavailableCopy = {
  unsupported_on_platform: "Недоступно на устройстве",
  not_configured: "Требуется настройка",
};

const speedFormat = new Intl.NumberFormat("ru-RU", { maximumFractionDigits: 1 });

export interface TransportPathSelectorProps {
  variant: FeatureVariant;
  paths: readonly TransportPathMetrics[];
  selectedPathId: string | null;
  onSelect: (pathId: string) => void;
  onCompare: () => void;
  comparing?: boolean;
  disabled?: boolean;
  compareDisabled?: boolean;
}

export function TransportPathSelector({
  variant, paths, selectedPathId, onSelect, onCompare, comparing = false,
  disabled = false, compareDisabled = false,
}: TransportPathSelectorProps) {
  const name = useId();
  const headingId = useId();
  const desktop = variant === "desktop";
  const tv = variant === "tv";

  return (
    <NeoPanel role="region" aria-labelledby={headingId} className="grid gap-3 p-4">
      <header className="flex flex-wrap items-center justify-between gap-2">
        <h2 id={headingId} className="font-display text-lg text-on-surface">Путь подключения</h2>
        <NeoButton
          type="button"
          variant="ghost"
          className={cn("min-h-11 text-tertiary-fixed", tv && "min-h-12")}
          disabled={comparing || compareDisabled || paths.length === 0}
          onClick={onCompare}
        >
          <ArrowRightLeft aria-hidden className="size-4" /> {comparing ? "Сравниваем…" : "Сравнить пути"}
        </NeoButton>
      </header>
      <div role="radiogroup" aria-labelledby={headingId} className={cn("grid gap-2", desktop && "grid-cols-3")}>
        {paths.map((path) => {
          const Icon = pathIcon[path.kind] ?? Network;
          const unavailable = path.availability === "unsupported_on_platform" || path.availability === "not_configured"
            ? unavailableCopy[path.availability] : null;
          const selected = selectedPathId === path.id;
          const speed = path.download_bps != null && Number.isFinite(path.download_bps)
            ? `${speedFormat.format(path.download_bps * 8 / 1_000_000)} Мбит/с` : "—";
          const caption = unavailable && <span className="block text-xs text-on-surface-variant">{unavailable}</span>;
          const selectionMark = selected && <CircleCheck aria-hidden className="size-4 shrink-0 text-primary-fixed" />;
          return (
            <label
              key={path.id}
              className={cn(
                "relative flex min-h-[56px] rounded-lg border border-outline-variant/30 bg-surface-container-low p-3",
                tv && "focus-within:outline-[var(--neo-focus-ring-width)] focus-within:outline-offset-[var(--neo-focus-ring-offset)] focus-within:outline-[var(--neo-focus-ring-color)]",
                desktop ? "flex-col items-start justify-between gap-2" : "items-center gap-3",
                (variant === "tablet" || tv) && "min-h-[60px]",
                selected && "border-primary-fixed/60 bg-primary-fixed/10 text-primary-fixed",
                disabled || unavailable ? "opacity-65" : "cursor-pointer",
              )}
            >
              <input
                type="radio"
                name={name}
                value={path.id}
                checked={selected}
                disabled={disabled || unavailable !== null}
                aria-label={path.label}
                onChange={() => onSelect(path.id)}
                className="peer absolute inset-0 size-full cursor-inherit opacity-0"
                onKeyDown={tv ? (event) => {
                  if (event.key === "Enter") {
                    event.preventDefault();
                    event.currentTarget.click();
                  }
                } : undefined}
              />
              <span className="neo-focus-ring-track pointer-events-none absolute inset-0 rounded-lg" aria-hidden />
              <span className={desktop ? "flex w-full items-center gap-2" : "contents"}>
                <Icon aria-hidden className="size-5 shrink-0" />
                <span className={cn("min-w-0 flex-1 font-medium", desktop && "leading-tight")}>
                  {path.label}
                  {!desktop && caption}
                </span>
                {desktop && selectionMark}
              </span>
              {desktop && caption}
              <span className={cn("flex flex-wrap gap-x-2 font-mono text-xs tabular-nums text-tertiary-fixed", desktop && "w-full items-center")}>
                <span>{formatPingWithUnit(path.ping_ms)}</span><span>{speed}</span>
              </span>
              {!desktop && selectionMark}
            </label>
          );
        })}
      </div>
    </NeoPanel>
  );
}
