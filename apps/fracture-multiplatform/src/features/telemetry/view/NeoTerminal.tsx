import { Copy, Lock, LockOpen, Terminal } from "lucide-react";
import * as React from "react";

import { formatLogEventLine, formatLogLevelPrefix } from "@/shared/format/log";
import { cn } from "@/shared/ui/utils";
import type { LogEvent, LogLevel, LogSource } from "@/types";

import { NeoButton } from "@/design-system/neo/controls/NeoButton";

const ALL_LEVELS: LogLevel[] = ["debug", "info", "warn", "error"];
const ALL_SOURCES: LogSource[] = ["service", "xray", "vpn", "system"];

const LEVEL_LABELS: Record<LogLevel, string> = {
  debug: "DEBUG",
  info: "INFO",
  warn: "WARN",
  error: "ERROR",
};

const SOURCE_LABELS: Record<LogSource, string> = {
  service: "Служба",
  xray: "Xray",
  vpn: "VPN",
  system: "Система",
};

function getLegacyLineClassName(line: string): string {
  if (line.includes("[ERROR]") || line.includes("[ERR]")) {
    return "text-error";
  }
  if (line.includes("[WARN]")) {
    return "text-tertiary-fixed";
  }
  if (line.includes("[OK]")) {
    return "text-primary-fixed";
  }
  return "text-primary-fixed/80";
}

function getEventLevelClassName(level: LogLevel): string {
  switch (level) {
    case "error":
      return "text-error";
    case "warn":
      return "text-tertiary-fixed";
    case "debug":
      return "text-on-surface-variant";
    default:
      return "text-primary-fixed/80";
  }
}

export type NeoTerminalToolbarMode = "full" | "compact" | "none";

export interface NeoTerminalProps extends React.HTMLAttributes<HTMLDivElement> {
  /** Legacy static lines (setup wizard, mocks). */
  lines?: string[];
  /** Structured log events from live stream. */
  events?: LogEvent[];
  sourceFilters?: LogSource[];
  levelFilters?: LogLevel[];
  onSourceFiltersChange?: (filters: LogSource[] | undefined) => void;
  onLevelFiltersChange?: (filters: LogLevel[] | undefined) => void;
  autoScroll?: boolean;
  autoScrollLocked?: boolean;
  onAutoScrollLockedChange?: (locked: boolean) => void;
  onCopySanitized?: () => void | Promise<void>;
  toolbar?: NeoTerminalToolbarMode;
  showCursor?: boolean;
  /** When true with `showCursor`, uses pulse animation instead of blink (e.g. live stream). */
  cursorPulse?: boolean;
  /** When true, appended lines play enter animation. */
  animateLines?: boolean;
  header?: React.ReactNode;
  showLevelPrefix?: boolean;
  maxRenderedLines?: number;
  emptyMessage?: string;
}

function filterEvents(
  events: LogEvent[],
  levelFilters: LogLevel[] | undefined,
  sourceFilters: LogSource[] | undefined,
): LogEvent[] {
  return events.filter((event) => {
    if (levelFilters && levelFilters.length > 0 && !levelFilters.includes(event.level)) {
      return false;
    }
    if (
      sourceFilters &&
      sourceFilters.length > 0 &&
      !sourceFilters.includes(event.source)
    ) {
      return false;
    }
    return true;
  });
}

function formatVisibleLines(
  events: LogEvent[],
  showLevelPrefix: boolean,
): string[] {
  return events.map((event) => formatLogEventLine(event, showLevelPrefix));
}

export const NeoTerminal = React.forwardRef<HTMLDivElement, NeoTerminalProps>(
  (
    {
      className,
      lines,
      events,
      sourceFilters: sourceFiltersProp,
      levelFilters: levelFiltersProp,
      onSourceFiltersChange,
      onLevelFiltersChange,
      autoScroll = false,
      autoScrollLocked = false,
      onAutoScrollLockedChange,
      onCopySanitized,
      toolbar = "none",
      showCursor = false,
      cursorPulse = false,
      animateLines = false,
      header,
      showLevelPrefix = true,
      maxRenderedLines = 300,
      emptyMessage = "Ожидание событий…",
      children,
      ...props
    },
    ref,
  ) => {
    const scrollRef = React.useRef<HTMLDivElement>(null);
    const [internalLevelFilters, setInternalLevelFilters] = React.useState<
      LogLevel[] | undefined
    >(undefined);
    const [internalSourceFilters, setInternalSourceFilters] = React.useState<
      LogSource[] | undefined
    >(undefined);

    const levelFilters = levelFiltersProp ?? internalLevelFilters;
    const sourceFilters = sourceFiltersProp ?? internalSourceFilters;

    const setLevelFilters = React.useCallback(
      (next: LogLevel[] | undefined) => {
        if (onLevelFiltersChange) {
          onLevelFiltersChange(next);
        } else {
          setInternalLevelFilters(next);
        }
      },
      [onLevelFiltersChange],
    );

    const setSourceFilters = React.useCallback(
      (next: LogSource[] | undefined) => {
        if (onSourceFiltersChange) {
          onSourceFiltersChange(next);
        } else {
          setInternalSourceFilters(next);
        }
      },
      [onSourceFiltersChange],
    );

    const filteredEvents = React.useMemo(() => {
      if (!events || events.length === 0) {
        return [];
      }
      const filtered = filterEvents(events, levelFilters, sourceFilters);
      if (filtered.length <= maxRenderedLines) {
        return filtered;
      }
      return filtered.slice(filtered.length - maxRenderedLines);
    }, [events, levelFilters, sourceFilters, maxRenderedLines]);

    const shouldAutoScroll = autoScroll && !autoScrollLocked;

    const setScrollRef = React.useCallback(
      (node: HTMLDivElement | null) => {
        scrollRef.current = node;
        if (typeof ref === "function") {
          ref(node);
        } else if (ref) {
          ref.current = node;
        }
      },
      [ref],
    );

    React.useLayoutEffect(() => {
      if (!shouldAutoScroll || !scrollRef.current) {
        return;
      }
      scrollRef.current.scrollTop = scrollRef.current.scrollHeight;
    }, [
      shouldAutoScroll,
      lines,
      filteredEvents,
      children,
      showCursor,
      cursorPulse,
    ]);

    const handleCopy = React.useCallback(() => {
      if (onCopySanitized) {
        void onCopySanitized();
        return;
      }
      const text = formatVisibleLines(filteredEvents, showLevelPrefix).join("\n");
      void navigator.clipboard.writeText(text);
    }, [onCopySanitized, filteredEvents, showLevelPrefix]);

    const toggleLevel = (level: LogLevel) => {
      const active =
        levelFilters && levelFilters.length > 0 ? levelFilters : ALL_LEVELS;
      const isActive = active.includes(level);
      const next = isActive
        ? active.filter((item) => item !== level)
        : [...active, level];
      setLevelFilters(next.length === ALL_LEVELS.length ? undefined : next);
    };

    const toggleSource = (source: LogSource) => {
      const active =
        sourceFilters && sourceFilters.length > 0
          ? sourceFilters
          : ALL_SOURCES;
      const isActive = active.includes(source);
      const next = isActive
        ? active.filter((item) => item !== source)
        : [...active, source];
      setSourceFilters(next.length === ALL_SOURCES.length ? undefined : next);
    };

    const isLevelActive = (level: LogLevel) => {
      if (!levelFilters || levelFilters.length === 0) {
        return true;
      }
      return levelFilters.includes(level);
    };

    const isSourceActive = (source: LogSource) => {
      if (!sourceFilters || sourceFilters.length === 0) {
        return true;
      }
      return sourceFilters.includes(source);
    };

    const showToolbar = toolbar !== "none" && Boolean(header);
    const showFilterControls = toolbar === "full" && events !== undefined;
    const useEventMode = events !== undefined;

    const content =
      children ??
      (useEventMode ? (
        <>
          {filteredEvents.length === 0 ? (
            <div className="mb-1 text-on-surface-variant/70">{emptyMessage}</div>
          ) : (
            filteredEvents.map((event) => (
              <div
                key={event.id}
                className={cn(
                  "mb-1",
                  animateLines && "neo-log-line-enter",
                  getEventLevelClassName(event.level),
                )}
              >
                {showLevelPrefix ? (
                  <>
                    <span className="opacity-80">
                      {formatLogLevelPrefix(event.level)}
                    </span>{" "}
                    {event.message}
                  </>
                ) : (
                  event.message
                )}
              </div>
            ))
          )}
          {showCursor ? (
            <span
              aria-hidden
              className={cn(
                "inline-block text-primary-fixed",
                cursorPulse ? "neo-terminal-cursor-pulse" : "neo-terminal-cursor",
              )}
            >
              _
            </span>
          ) : null}
        </>
      ) : (
        <>
          {lines?.map((line, index) => (
            <div
              key={`${index}-${line}`}
              className={cn(
                "mb-1",
                animateLines && "neo-log-line-enter",
                getLegacyLineClassName(line),
              )}
            >
              {line}
            </div>
          ))}
          {showCursor ? (
            <span
              aria-hidden
              className={cn(
                "inline-block text-primary-fixed",
                cursorPulse ? "neo-terminal-cursor-pulse" : "neo-terminal-cursor",
              )}
            >
              _
            </span>
          ) : null}
        </>
      ));

    return (
      <div
        className={cn(
          "neo-glass-panel flex flex-col overflow-hidden rounded-xl",
          "border-l-4 border-l-primary-fixed border-t-0",
          className,
        )}
        {...props}
      >
        {header ? (
          <div className="flex shrink-0 flex-col gap-2 border-b border-outline-variant/20 bg-surface-container-lowest px-4 py-2">
            <div className="flex items-center justify-between gap-2">
              <div className="min-w-0 flex-1">
                {typeof header === "string" ? (
                  <span className="font-label-caps text-label-caps uppercase text-primary-fixed">
                    {header}
                  </span>
                ) : (
                  header
                )}
              </div>
              {showToolbar ? (
                <div className="flex shrink-0 items-center gap-1">
                  {onAutoScrollLockedChange ? (
                    <NeoButton
                      type="button"
                      variant="ghost"
                      size="icon"
                      className="size-7"
                      aria-label={
                        autoScrollLocked
                          ? "Автопрокрутка выключена"
                          : "Автопрокрутка включена"
                      }
                      title="Автопрокрутка"
                      onClick={() =>
                        onAutoScrollLockedChange(!autoScrollLocked)
                      }
                    >
                      {autoScrollLocked ? (
                        <Lock className="size-3.5" />
                      ) : (
                        <LockOpen className="size-3.5" />
                      )}
                    </NeoButton>
                  ) : null}
                  <NeoButton
                    type="button"
                    variant="ghost"
                    size="icon"
                    className="size-7"
                    aria-label="Копировать"
                    title="Копировать"
                    onClick={() => void handleCopy()}
                  >
                    <Copy className="size-3.5" />
                  </NeoButton>
                  <Terminal
                    className="size-4 text-on-surface-variant"
                    aria-hidden
                  />
                </div>
              ) : null}
            </div>

            {showFilterControls ? (
              <div className="flex flex-col gap-1.5">
                <div className="flex flex-wrap gap-1">
                  {ALL_LEVELS.map((level) => (
                    <button
                      key={level}
                      type="button"
                      onClick={() => toggleLevel(level)}
                      className={cn(
                        "neo-focus-ring rounded border px-1.5 py-0.5 font-label-caps text-label-caps uppercase tracking-wider transition-colors",
                        isLevelActive(level)
                          ? "border-primary-fixed/40 bg-primary-fixed/10 text-primary-fixed"
                          : "border-outline-variant/30 text-on-surface-variant/60 hover:text-on-surface-variant",
                      )}
                    >
                      {LEVEL_LABELS[level]}
                    </button>
                  ))}
                </div>
                <div className="flex flex-wrap gap-1">
                  {ALL_SOURCES.map((source) => (
                    <button
                      key={source}
                      type="button"
                      onClick={() => toggleSource(source)}
                      className={cn(
                        "neo-focus-ring rounded border px-1.5 py-0.5 font-label-caps text-label-caps uppercase tracking-wider transition-colors",
                        isSourceActive(source)
                          ? "border-secondary-fixed/40 bg-secondary-container/20 text-secondary-fixed"
                          : "border-outline-variant/30 text-on-surface-variant/60 hover:text-on-surface-variant",
                      )}
                    >
                      {SOURCE_LABELS[source]}
                    </button>
                  ))}
                </div>
              </div>
            ) : null}
          </div>
        ) : null}
        <div
          ref={setScrollRef}
          tabIndex={0}
          role="log"
          aria-label="Журнал событий"
          aria-live="polite"
          onKeyDown={(event) => {
            if (event.key !== "ArrowDown" && event.key !== "ArrowUp") {
              return;
            }
            const el = event.currentTarget;
            const down = event.key === "ArrowDown";
            const canScroll = down
              ? el.scrollTop + el.clientHeight < el.scrollHeight - 1
              : el.scrollTop > 0;
            if (!canScroll) {
              // At the limit: let the key propagate so focus can leave the log.
              return;
            }
            event.preventDefault();
            el.scrollBy({ top: down ? 48 : -48 });
          }}
          className={cn(
            "neo-focus-ring min-h-0 flex-1 overflow-y-auto p-4",
            "bg-surface-container-lowest/80 font-neo-mono font-code-sm text-code-sm leading-tight",
          )}
        >
          {content}
        </div>
      </div>
    );
  },
);

NeoTerminal.displayName = "NeoTerminal";
