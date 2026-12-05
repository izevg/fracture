import { ArrowDown } from "lucide-react";
import * as React from "react";

import { formatLogEventLine, formatLogLevelPrefix } from "@/shared/format/log";
import { cn } from "@/shared/ui/utils";
import type { LogEvent, LogLevel, LogSource } from "@/types";

import { redactLogText } from "../logs/redactLogText";
import { TerminalToolbar, type TerminalLevel } from "./TerminalToolbar";

const ALL_SOURCES: LogSource[] = ["service", "xray", "vpn", "system"];

const SOURCE_LABELS: Record<LogSource, string> = {
  service: "Служба",
  xray: "Xray",
  vpn: "VPN",
  system: "Система",
};

function legacyLevel(line: string): LogLevel {
  if (/\[(ERROR|ERR)\]/.test(line)) return "error";
  if (line.includes("[WARN]")) return "warn";
  if (line.includes("[DEBUG]")) return "debug";
  return "info";
}

const levelClass: Record<LogLevel, string> = {
  error: "text-error",
  warn: "text-tertiary-fixed",
  debug: "text-on-surface-variant",
  info: "text-primary-fixed/80",
};

const reconnectTime = new Intl.DateTimeFormat("ru-RU", {
  hour: "2-digit", minute: "2-digit", second: "2-digit", hourCycle: "h23",
});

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
  onClear?: () => void;
  toolbar?: NeoTerminalToolbarMode;
  showCursor?: boolean;
  /** When true with `showCursor`, uses pulse animation instead of blink. */
  cursorPulse?: boolean;
  animateLines?: boolean;
  header?: React.ReactNode;
  showLevelPrefix?: boolean;
  maxRenderedLines?: number;
  emptyMessage?: string;
  /** Connection session identity, supplied by the runtime when available. */
  sessionId?: string | null;
  sessionStartedAtMs?: number | null;
}

interface LogPosition {
  lastEvent?: LogEvent;
  lineCount: number;
}

interface ReconnectMarker {
  timestamp: number;
  lineIndex: number;
}

function isAfter(event: LogEvent, position: LogPosition): boolean {
  const previous = position.lastEvent;
  if (!previous) return true;
  return event.timestamp_ms > previous.timestamp_ms
    || (event.timestamp_ms === previous.timestamp_ms && event.id > previous.id);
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
      onClear,
      toolbar = "none",
      showCursor = false,
      cursorPulse = false,
      animateLines = false,
      header,
      showLevelPrefix = true,
      maxRenderedLines = 300,
      emptyMessage = "Ожидание событий…",
      sessionId,
      sessionStartedAtMs,
      children,
      ...props
    },
    ref,
  ) => {
    const scrollRef = React.useRef<HTMLDivElement>(null);
    const [internalLevel, setInternalLevel] = React.useState<LogLevel[]>();
    const [internalSource, setInternalSource] = React.useState<LogSource[]>();
    const [search, setSearch] = React.useState("");
    const [clearedAt, setClearedAt] = React.useState<LogPosition | null>(null);
    const [markers, setMarkers] = React.useState<ReconnectMarker[]>([]);
    const [internalPaused, setInternalPaused] = React.useState(false);
    const programmaticScrollRef = React.useRef(false);
    const lastSession = React.useRef<string | number | null>(null);
    const previousPosition = React.useRef<LogPosition | null>(null);
    const [pausePosition, setPausePosition] = React.useState<LogPosition | null>(null);

    const sourceFilters = sourceFiltersProp ?? internalSource;
    const levelFilters = levelFiltersProp ?? internalLevel;
    const level = !levelFilters?.length ? "all" : levelFilters.length === 1
      && (levelFilters[0] === "warn" || levelFilters[0] === "error") ? levelFilters[0] : null;
    const position = React.useMemo<LogPosition>(() => ({
      lastEvent: events?.[events.length - 1],
      lineCount: lines?.length ?? 0,
    }), [events, lines]);

    const filtered = React.useMemo(() => {
      const query = search.trim().toLowerCase();
      const matches = (value: string) => !query || value.toLowerCase().includes(query);
      const matchesLevel = (value: LogLevel) => !levelFilters?.length || levelFilters.includes(value);
      if (events) {
        return events.flatMap((event) => {
          if ((clearedAt && !isAfter(event, clearedAt))
            || !matchesLevel(event.level)
            || (sourceFilters?.length && !sourceFilters.includes(event.source))
            || !matches(formatLogEventLine(event))) return [];
          return [{ key: event.id, text: event.message, level: event.level, event, lineIndex: 0 }];
        });
      }
      return (lines ?? []).flatMap((text, index) => {
        const logLevel = legacyLevel(text);
        if (index < (clearedAt?.lineCount ?? 0) || !matchesLevel(logLevel) || !matches(text)) return [];
        return [{ key: index, text, level: logLevel, event: undefined, lineIndex: index }];
      });
    }, [events, lines, search, levelFilters, sourceFilters, clearedAt]);

    const visible = events ? filtered.slice(Math.max(0, filtered.length - maxRenderedLines)) : filtered;
    const isPaused = onAutoScrollLockedChange ? autoScrollLocked : internalPaused;
    const shouldAutoScroll = autoScroll && !isPaused;
    const unread = isPaused && pausePosition
      ? filtered.filter((entry) => entry.event ? isAfter(entry.event, pausePosition)
        : entry.lineIndex >= pausePosition.lineCount).length
      : 0;

    const setAutoScrollPaused = React.useCallback((paused: boolean) => {
      if (paused) setPausePosition(position);
      if (onAutoScrollLockedChange) onAutoScrollLockedChange(paused);
      else setInternalPaused(paused);
    }, [onAutoScrollLockedChange, position]);

    React.useLayoutEffect(() => {
      const prior = previousPosition.current;
      if (isPaused && !pausePosition) setPausePosition(prior ?? position);
      if (!isPaused && pausePosition) setPausePosition(null);

      const session = sessionId ?? sessionStartedAtMs;
      if (session != null && lastSession.current !== null && session !== lastSession.current) {
        const timestamp = sessionStartedAtMs != null && Number.isFinite(sessionStartedAtMs) ? sessionStartedAtMs : Date.now();
        setMarkers((old) => [...old.slice(-19), { timestamp, lineIndex: prior?.lineCount ?? 0 }]);
      }
      if (session != null) lastSession.current = session;
      previousPosition.current = position;
    }, [isPaused, pausePosition, position, sessionId, sessionStartedAtMs]);

    const setScrollRef = React.useCallback((node: HTMLDivElement | null) => {
      scrollRef.current = node;
      if (typeof ref === "function") ref(node);
      else if (ref) ref.current = node;
    }, [ref]);

    const scrollToBottom = React.useCallback(() => {
      const element = scrollRef.current;
      if (!element) return;
      programmaticScrollRef.current = true;
      element.scrollTop = element.scrollHeight;
      queueMicrotask(() => { programmaticScrollRef.current = false; });
    }, []);

    const handleScroll = (event: React.UIEvent<HTMLDivElement>) => {
      if (!autoScroll || programmaticScrollRef.current) return;
      const element = event.currentTarget;
      const atBottom = element.scrollHeight - element.scrollTop - element.clientHeight <= 24;
      if (atBottom === isPaused) setAutoScrollPaused(!atBottom);
    };

    React.useLayoutEffect(() => {
      if (shouldAutoScroll) scrollToBottom();
    }, [shouldAutoScroll, scrollToBottom, filtered, markers, children, showCursor, cursorPulse]);

    const copyLines = async () => {
      try {
        if (onCopySanitized && !clearedAt && !search && !levelFilters?.length && !sourceFilters?.length) {
          await onCopySanitized();
          return;
        }
        const text = visible.map(({ event, text }) => event ? formatLogEventLine(event, showLevelPrefix) : text).join("\n");
        await navigator.clipboard.writeText(redactLogText(text));
      } catch (error) {
        console.warn("[fracture] copying sanitized logs failed", error);
      }
    };

    function clearLines() {
      setClearedAt(position);
      setMarkers([]);
      setPausePosition(position);
      onClear?.();
    }

    function selectLevel(selected: TerminalLevel) {
      const next = selected === "all" ? undefined : [selected];
      if (onLevelFiltersChange) onLevelFiltersChange(next);
      else setInternalLevel(next);
    }

    function toggleSource(source: LogSource) {
      const active = sourceFilters?.length ? sourceFilters : ALL_SOURCES;
      const next = active.includes(source) ? active.filter((item) => item !== source) : [...active, source];
      const filters = next.length === ALL_SOURCES.length ? undefined : next;
      if (onSourceFiltersChange) onSourceFiltersChange(filters);
      else setInternalSource(filters);
    }

    const dividers = new Map<number, ReconnectMarker[]>();
    for (const marker of markers) {
      const index = visible.findIndex((entry) => entry.event
        ? entry.event.timestamp_ms >= marker.timestamp
        : entry.lineIndex >= marker.lineIndex);
      const position = index === -1 ? visible.length : index;
      dividers.set(position, [...(dividers.get(position) ?? []), marker]);
    }
    const renderDividers = (index: number) => dividers.get(index)?.map(({ timestamp }, ordinal) => (
      <div key={`${timestamp}-${ordinal}`} className="my-1 border-y border-tertiary-fixed/25 py-1.5 text-center tabular-nums text-tertiary-fixed">
        ─── Переподключение · {reconnectTime.format(timestamp)} ───
      </div>
    ));

    return (
      <div className={cn("neo-glass-panel flex flex-col overflow-hidden rounded-xl border-l-4 border-l-primary-fixed border-t-0", className)} {...props}>
        {toolbar !== "none" ? (
          <TerminalToolbar
            header={header}
            full={toolbar === "full"}
            level={level}
            search={search}
            locked={isPaused}
            onLock={onAutoScrollLockedChange ? setAutoScrollPaused : undefined}
            onSelectLevel={selectLevel}
            onSearch={setSearch}
            onCopy={() => void copyLines()}
            onClear={clearLines}
          >
            {events && (
              <div className="flex flex-wrap gap-1">
                {ALL_SOURCES.map((source) => {
                  const active = !sourceFilters?.length || sourceFilters.includes(source);
                  return (
                    <button
                      key={source}
                      type="button"
                      aria-pressed={active}
                      onClick={() => toggleSource(source)}
                      className={cn(
                        "neo-focus-ring min-h-11 rounded border px-2 font-label-caps text-label-caps uppercase",
                        active ? "border-secondary-fixed/40 bg-secondary-container/20 text-secondary-fixed"
                          : "border-outline-variant/30 text-on-surface-variant",
                      )}
                    >
                      {SOURCE_LABELS[source]}
                    </button>
                  );
                })}
              </div>
            )}
          </TerminalToolbar>
        ) : header ? (
          <div className="shrink-0 border-b border-outline-variant/20 bg-surface-container-lowest px-4 py-2 font-mono text-xs text-tertiary-fixed">{header}</div>
        ) : null}
        <div className="relative flex min-h-0 flex-1 flex-col">
          <div
            ref={setScrollRef}
            tabIndex={0}
            role="log"
            aria-label="Журнал событий"
            aria-live="polite"
            onScroll={handleScroll}
            onKeyDown={(event) => {
              if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
              const element = event.currentTarget;
              const down = event.key === "ArrowDown";
              const canScroll = down
                ? element.scrollTop + element.clientHeight < element.scrollHeight - 1
                : element.scrollTop > 0;
              if (!canScroll) return;
              event.preventDefault();
              element.scrollBy({ top: down ? 48 : -48 });
            }}
            className="neo-focus-ring min-h-0 flex-1 overflow-y-auto bg-surface-container-lowest/80 p-4 font-neo-mono font-code-sm text-code-sm leading-tight"
          >
            {children ?? (
              <>
                {visible.length === 0 && (events || search || clearedAt) && (
                  <div className="mb-1 text-on-surface-variant/70">{search ? "Совпадений нет." : emptyMessage}</div>
                )}
                {visible.map(({ key, text, level, event }, index) => (
                  <React.Fragment key={key}>
                    {renderDividers(index)}
                    <div className={cn(
                      "mb-1",
                      animateLines && "neo-log-line-enter",
                      !event && text.includes("[OK]") ? "text-primary-fixed" : levelClass[level],
                    )}>
                      {event && showLevelPrefix && <span className="opacity-80">{formatLogLevelPrefix(level)} </span>}
                      {text}
                    </div>
                  </React.Fragment>
                ))}
                {renderDividers(visible.length)}
                {showCursor && (
                  <span aria-hidden className={cn("inline-block text-primary-fixed", cursorPulse ? "neo-terminal-cursor-pulse" : "neo-terminal-cursor")}>_</span>
                )}
              </>
            )}
          </div>
          {autoScroll && isPaused && (
            <button
              type="button"
              onClick={() => { scrollToBottom(); setAutoScrollPaused(false); }}
              className="neo-focus-ring absolute bottom-3 right-3 inline-flex min-h-11 max-w-[calc(100%-1.5rem)] items-center gap-2 rounded-full border border-tertiary-fixed/50 bg-surface-container-high px-3 py-1.5 font-mono text-xs tabular-nums text-tertiary-fixed shadow-md hover:bg-surface-container-highest"
            >
              <ArrowDown className="size-4 shrink-0" aria-hidden />
              <span>Автопрокрутка на паузе · К новым ↓ ({unread})</span>
            </button>
          )}
        </div>
      </div>
    );
  },
);

NeoTerminal.displayName = "NeoTerminal";
