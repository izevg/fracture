import { RefreshCw } from "lucide-react";

import { NeoBadge, NeoButton, NeoPanel } from "@/design-system/neo";
import {
  formatBytesRate,
  formatPingWithUnit,
  formatRelativeAge,
  isMeasurementStale,
} from "@/shared/format/metric";
import { cn } from "@/shared/ui/utils";
import type {
  PathAvailability,
  PathProbeState,
  TransportPathMetrics,
  TransportPathsSnapshot,
} from "@/types";

export interface TransportPathComparisonProps {
  snapshot: TransportPathsSnapshot | null;
  comparing: boolean;
  error: string | null;
  onCompare: () => void;
  onSelectPath?: (pathId: string) => void;
  switchingPathId?: string | null;
  className?: string;
  compact?: boolean;
}

function availabilityNotice(availability: PathAvailability): string | null {
  switch (availability) {
    case "ready":
      return null;
    case "consent_required":
      return "Включите «Обход блокировок» для проверки этого пути";
    case "unsupported_on_platform":
      return "Недоступно в текущем режиме подключения";
    case "not_configured":
      return "Не настроено в текущей подписке";
  }
}

function probeStateBadge(state: PathProbeState): {
  label: string;
  variant: "connected" | "protocol" | "default";
} {
  switch (state) {
    case "reachable":
      return { label: "Доступен", variant: "connected" };
    case "degraded":
      return { label: "Ограничен", variant: "protocol" };
    case "probing":
      return { label: "Проверка…", variant: "protocol" };
    case "failed":
      return { label: "Недоступен", variant: "default" };
    case "untested":
      return { label: "Не проверялся", variant: "default" };
  }
}

function barPercent(value: number | null | undefined, max: number): number {
  if (value == null || !Number.isFinite(value) || value <= 0 || max <= 0) {
    return 0;
  }
  return Math.max(6, Math.min(100, Math.round((value / max) * 100)));
}

export function TransportPathComparison({
  snapshot,
  comparing,
  error,
  onCompare,
  onSelectPath,
  switchingPathId = null,
  className,
  compact = false,
}: TransportPathComparisonProps) {
  const paths = snapshot?.paths ?? [];
  const hasAnyReady = paths.some((p) => p.availability === "ready");
  const now = Date.now();
  const maxSpeed = paths.reduce(
    (acc, item) => Math.max(acc, item.download_bps ?? 0),
    0,
  );
  const maxPing = paths.reduce(
    (acc, item) => Math.max(acc, item.ping_ms ?? 0),
    0,
  );

  return (
    <NeoPanel className={cn(compact ? "p-3.5" : "p-4 md:p-6", className)}>
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="min-w-0">
          <h2 className="font-display text-lg text-on-surface">
            Маршруты и сравнение
          </h2>
          <p className="mt-0.5 text-xs text-on-surface-variant">
            Сравнение доступных настроенных маршрутов
          </p>
        </div>
        <NeoButton
          variant="ghost"
          size="sm"
          onClick={onCompare}
          disabled={comparing || !hasAnyReady}
        >
          <RefreshCw
            className={cn("mr-1.5 size-3.5", comparing && "animate-spin")}
            aria-hidden
          />
          {comparing ? "Сравниваем…" : "Сравнить пути"}
        </NeoButton>
      </div>

      {error ? (
        <p className="mt-3 rounded border border-error/30 bg-error-container/15 px-3 py-2 text-xs text-error">
          {error}
        </p>
      ) : null}

      {paths.length === 0 ? (
        <p className="mt-3 text-sm text-on-surface-variant">
          Установите подписку, чтобы увидеть доступные транспортные пути.
        </p>
      ) : (
        <div className="mt-4 flex flex-col gap-2.5">
          {paths.map((path: TransportPathMetrics) => {
            const isRecommended = snapshot?.recommended_path_id === path.id;
            const stale = isMeasurementStale(path.measured_at, now);
            const badge = probeStateBadge(path.state);
            const notice = availabilityNotice(path.availability);
            const speedPct = barPercent(path.download_bps, maxSpeed);
            const pingPct = barPercent(path.ping_ms, maxPing);

            return (
              <div
                key={path.id}
                data-testid={`transport-path-${path.kind}`}
                className={cn(
                  "rounded border border-outline-variant/25 bg-surface-container-low/50 p-3 transition-opacity",
                  path.active && "border-primary-fixed/45 bg-primary-container/5",
                  stale && "opacity-70",
                )}
              >
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <span className="font-code-sm text-xs font-semibold text-on-surface">
                      {path.label}
                    </span>
                    {path.active ? (
                      <NeoBadge variant="connected">Активен</NeoBadge>
                    ) : null}
                    {isRecommended ? (
                      <NeoBadge variant="protocol">Лучший</NeoBadge>
                    ) : null}
                  </div>
                  <div className="flex items-center gap-2">
                    {path.measured_at ? (
                      <span className="font-code-sm text-[10px] text-outline">
                        {formatRelativeAge(path.measured_at, now)}
                        {stale ? " · устарело" : ""}
                      </span>
                    ) : null}
                    <NeoBadge variant={badge.variant}>{badge.label}</NeoBadge>
                    {onSelectPath && path.availability === "ready" && !path.active ? (
                      <NeoButton
                        variant="secondary"
                        size="sm"
                        className="min-h-11"
                        disabled={comparing || switchingPathId !== null}
                        onClick={() => onSelectPath(path.id)}
                      >
                        {switchingPathId === path.id ? "Подключение…" : "Использовать"}
                      </NeoButton>
                    ) : null}
                  </div>
                </div>

                {notice ? (
                  <p className="mt-2 text-xs text-on-surface-variant">{notice}</p>
                ) : (
                  <div className="mt-2.5 grid grid-cols-2 gap-3">
                    <div>
                      <div className="flex items-baseline justify-between gap-2">
                        <span className="font-label-caps text-[9px] uppercase tracking-wider text-on-surface-variant">
                          Скорость
                        </span>
                        <span className="font-code-sm text-xs tabular-nums text-tertiary-fixed">
                          {formatBytesRate(path.download_bps)}
                        </span>
                      </div>
                      <div className="mt-1 h-1.5 w-full overflow-hidden rounded-full bg-surface-container-high">
                        <div
                          className="h-full rounded-full bg-tertiary-fixed"
                          style={{ width: `${speedPct}%` }}
                        />
                      </div>
                    </div>

                    <div>
                      <div className="flex items-baseline justify-between gap-2">
                        <span className="font-label-caps text-[9px] uppercase tracking-wider text-on-surface-variant">
                          Пинг
                        </span>
                        <span className="font-code-sm text-xs tabular-nums text-primary-fixed">
                          {formatPingWithUnit(path.ping_ms)}
                        </span>
                      </div>
                      <div className="mt-1 h-1.5 w-full overflow-hidden rounded-full bg-surface-container-high">
                        <div
                          className="h-full rounded-full bg-primary-fixed/80"
                          style={{ width: `${pingPct}%` }}
                        />
                      </div>
                    </div>
                  </div>
                )}

                {path.prepare_ms != null || path.error_code ? (
                  <div className="mt-2 flex flex-wrap items-center gap-3 font-code-sm text-[10px] text-outline">
                    {path.prepare_ms != null ? (
                      <span className="tabular-nums">
                        Подготовка: {(path.prepare_ms / 1_000).toFixed(1)} с
                      </span>
                    ) : null}
                    {path.targets_total > 0 ? (
                      <span className="tabular-nums">
                        Проверки: {path.targets_ok}/{path.targets_total}
                      </span>
                    ) : null}
                    {path.error_code ? (
                      <span className="text-error">{path.error_code}</span>
                    ) : null}
                  </div>
                ) : null}
              </div>
            );
          })}
        </div>
      )}
    </NeoPanel>
  );
}
