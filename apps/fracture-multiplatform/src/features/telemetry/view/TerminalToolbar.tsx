import { Copy, Lock, LockOpen, Search, Terminal, Trash2 } from "lucide-react";
import type { ReactNode } from "react";

import { NeoButton } from "@/design-system/neo";

export type TerminalLevel = "all" | "warn" | "error";

interface TerminalToolbarProps {
  header?: ReactNode;
  full: boolean;
  level: TerminalLevel | null;
  search: string;
  locked: boolean;
  onLock?: (locked: boolean) => void;
  onSelectLevel: (level: TerminalLevel) => void;
  onSearch: (query: string) => void;
  onCopy: () => void;
  onClear: () => void;
  children?: ReactNode;
}

const levels = [
  { value: "all", label: "Все" },
  { value: "warn", label: "WARN" },
  { value: "error", label: "ERROR" },
] as const;

export function TerminalToolbar({
  header, full, level, search, locked, onLock, onSelectLevel, onSearch, onCopy, onClear, children,
}: TerminalToolbarProps) {
  return (
    <div className="grid shrink-0 gap-2 border-b border-outline-variant/25 bg-surface-container-lowest px-4 py-2">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex min-w-0 items-center gap-2">
          <Terminal className="size-4 shrink-0 text-tertiary-fixed" aria-hidden />
          {!header || typeof header === "string" ? (
            <span className="font-mono text-xs font-bold uppercase tracking-wider text-tertiary-fixed">{header || "XRAY_LOG_STREAM"}</span>
          ) : header}
        </div>
        <div className="flex flex-wrap items-center gap-1">
          {onLock && (
            <NeoButton
              type="button" variant="ghost" size="icon" className="size-11"
              aria-label={locked ? "Автопрокрутка выключена" : "Автопрокрутка включена"}
              title="Автопрокрутка"
              onClick={() => onLock(!locked)}
            >
              {locked ? <Lock className="size-4" /> : <LockOpen className="size-4" />}
            </NeoButton>
          )}
          <NeoButton
            type="button" variant="ghost" className="min-h-11" size={full ? "sm" : "icon"}
            aria-label="Копировать без секретов" title="Копировать без секретов" onClick={onCopy}
          >
            <Copy aria-hidden className="size-4" /> {full && "Копировать без секретов"}
          </NeoButton>
          <NeoButton
            type="button" variant="ghost" className="min-h-11" size={full ? "sm" : "icon"}
            aria-label="Очистить" title="Очистить" onClick={onClear}
          >
            <Trash2 aria-hidden className="size-4" /> {full && "Очистить"}
          </NeoButton>
        </div>
      </div>
      {full && (
        <>
          <div className="flex flex-wrap items-center gap-2">
            {levels.map(({ value, label }) => (
              <NeoButton
                key={value}
                type="button"
                size="sm"
                variant="ghost"
                className={level === value ? "min-h-11 border-tertiary-fixed/40 bg-tertiary-fixed/10 text-tertiary-fixed" : "min-h-11 border-outline-variant/30"}
                aria-pressed={level === value}
                onClick={() => onSelectLevel(value)}
              >
                {label}
              </NeoButton>
            ))}
            <label className="relative min-w-36 flex-1">
              <span className="sr-only">Поиск по журналу</span>
              <Search className="pointer-events-none absolute start-3 top-3.5 size-4 text-on-surface-variant" aria-hidden />
              <input
                type="search"
                placeholder="Поиск по журналу"
                value={search}
                onChange={(event) => onSearch(event.currentTarget.value)}
                className="neo-focus-ring min-h-11 w-full rounded-lg border border-outline-variant/40 bg-surface-container-low py-2 pe-2 ps-9 text-sm text-on-surface"
              />
            </label>
          </div>
          {children}
        </>
      )}
    </div>
  );
}
