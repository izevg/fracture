import { useId } from "react";

import { NeoButton, NeoPanel, NeoSwitch } from "@/design-system/neo";

interface RelayFallbackControlsProps {
  enabled: boolean;
  ready: boolean;
  saving: boolean;
  disabled: boolean;
  showOffer: boolean;
  setEnabled: (enabled: boolean) => Promise<void>;
  retry: () => Promise<void>;
  dismiss: () => void;
}

export function RelayFallbackControls({
  enabled,
  ready,
  saving,
  disabled,
  showOffer,
  setEnabled,
  retry,
  dismiss,
}: RelayFallbackControlsProps) {
  const switchId = useId();
  return (
    <div className="flex w-full max-w-md flex-col gap-2">
      <div className="flex min-h-11 items-center justify-between gap-3 px-2">
        <label htmlFor={switchId} className="flex min-h-11 items-center text-body-md text-on-surface">
          Обход блокировок
        </label>
        <NeoSwitch
          id={switchId}
          checked={enabled}
          disabled={!ready || saving || disabled}
          onCheckedChange={(checked) => void setEnabled(checked)}
          className="min-h-11 min-w-11 justify-center"
        />
      </div>
      {showOffer ? (
        <NeoPanel className="border-outline-variant/60 p-4">
          <p role="status" className="font-body-md text-body-md text-on-surface">
            Не можем установить соединение. Попробовать обойти блокировки?
          </p>
          <div className="mt-3 flex flex-wrap gap-2">
            <NeoButton size="sm" className="min-h-11" disabled={saving} onClick={() => void retry()}>
              Попробовать
            </NeoButton>
            <NeoButton size="sm" variant="ghost" className="min-h-11" onClick={dismiss}>
              Не сейчас
            </NeoButton>
          </div>
        </NeoPanel>
      ) : null}
    </div>
  );
}
