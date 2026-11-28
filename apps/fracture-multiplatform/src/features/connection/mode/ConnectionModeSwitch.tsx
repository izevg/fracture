import { useRef, type KeyboardEvent } from "react";

import { Button } from "@/shared/ui/action/button";
import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/shared/ui/surface/dialog";
import { useBackStackSheet } from "@/features/navigation";
import { cn } from "@/shared/ui/utils";
import type { ConnectionMode } from "@/types";

import {
  CONNECTION_MODE_HINT,
  CONNECTION_MODE_LABEL,
  CONNECTION_MODE_UNSUPPORTED,
} from "./modeCopy";
import { isModeSupported } from "./modeSupport";

const MODES: readonly ConnectionMode[] = ["proxy", "tunnel"];

interface Props {
  mode: ConnectionMode;
  /** Mode the running service reports; differs from `mode` only mid-switch. */
  activeMode?: ConnectionMode | null;
  disabled?: boolean;
  /** `StatusSnapshot.supported_modes`; empty/absent = legacy service, all enabled. */
  supportedModes?: readonly ConnectionMode[] | null;
  pendingMode: ConnectionMode | null;
  onSelect: (mode: ConnectionMode) => void;
  onConfirm: () => void;
  onCancel: () => void;
  className?: string;
}

export function ConnectionModeSwitch({
  mode,
  activeMode = null,
  disabled = false,
  supportedModes = null,
  pendingMode,
  onSelect,
  onConfirm,
  onCancel,
  className,
}: Props) {
  const refs = useRef<Record<ConnectionMode, HTMLButtonElement | null>>({
    proxy: null,
    tunnel: null,
  });
  useBackStackSheet(pendingMode !== null, onCancel);

  const move = (event: KeyboardEvent<HTMLButtonElement>, from: ConnectionMode) => {
    const idx = MODES.indexOf(from);
    let next: ConnectionMode | null = null;
    if (event.key === "ArrowRight" || event.key === "ArrowDown") {
      next = MODES[(idx + 1) % MODES.length];
    } else if (event.key === "ArrowLeft" || event.key === "ArrowUp") {
      next = MODES[(idx + MODES.length - 1) % MODES.length];
    }
    if (!next) return;
    event.preventDefault();
    refs.current[next]?.focus();
    // Unsupported options stay focusable (so the reason is reachable) but never select.
    if (isModeSupported(supportedModes, next)) onSelect(next);
  };

  return (
    <div className={cn("w-full max-w-xl", className)}>
      <p
        id="connection-mode-label"
        className="mb-2 font-label-caps text-label-caps uppercase tracking-widest text-on-surface-variant"
      >
        Режим
      </p>
      <div
        role="radiogroup"
        aria-labelledby="connection-mode-label"
        className="inline-flex rounded-lg border border-outline-variant/40 bg-surface-container p-1"
      >
        {MODES.map((value) => {
          const selected = value === mode;
          const supported = isModeSupported(supportedModes, value);
          const reason = supported ? undefined : CONNECTION_MODE_UNSUPPORTED[value];
          return (
            <button
              key={value}
              ref={(el) => {
                refs.current[value] = el;
              }}
              type="button"
              role="radio"
              aria-checked={selected}
              tabIndex={selected ? 0 : -1}
              disabled={disabled}
              aria-disabled={!supported || undefined}
              aria-describedby={supported ? undefined : `connection-mode-unsupported-${value}`}
              title={reason}
              onClick={() => {
                if (supported) onSelect(value);
              }}
              onKeyDown={(event) => move(event, value)}
              className={cn(
                "neo-focus-ring rounded-md px-5 py-1.5 font-label-caps text-label-caps uppercase tracking-widest transition-colors duration-300",
                "min-h-11 disabled:cursor-not-allowed disabled:opacity-50",
                !supported && "cursor-not-allowed opacity-50",
                selected
                  ? "bg-secondary-container text-on-secondary-container"
                  : "text-on-surface-variant hover:text-on-surface",
              )}
            >
              {CONNECTION_MODE_LABEL[value]}
            </button>
          );
        })}
      </div>
      <p className="mt-2 text-sm text-on-surface-variant">{CONNECTION_MODE_HINT[mode]}</p>
      {MODES.filter((value) => !isModeSupported(supportedModes, value)).map((value) => (
        <p key={value} id={`connection-mode-unsupported-${value}`} className="mt-1 text-sm text-on-surface-variant">
          {CONNECTION_MODE_LABEL[value]}: {CONNECTION_MODE_UNSUPPORTED[value]}
        </p>
      ))}
      {activeMode && activeMode !== mode ? (
        <p className="mt-1 text-sm text-on-surface-variant" role="status">
          Сейчас активен режим «{CONNECTION_MODE_LABEL[activeMode]}».
        </p>
      ) : null}

      <Dialog open={pendingMode !== null} onOpenChange={(open) => !open && onCancel()}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>
              {pendingMode
                ? `Переподключиться в режиме ${CONNECTION_MODE_LABEL[pendingMode]}?`
                : ""}
            </DialogTitle>
          </DialogHeader>
          <p className="text-sm text-muted-foreground">
            Текущее подключение будет перезапущено; соединения ненадолго прервутся.
          </p>
          <DialogFooter>
            <Button variant="secondary" onClick={onCancel}>
              Отмена
            </Button>
            <Button onClick={onConfirm}>Переподключить</Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  );
}
