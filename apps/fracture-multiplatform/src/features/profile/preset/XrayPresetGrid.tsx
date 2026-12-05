import { useId, useState } from "react";
import { Code2, Gauge, Network, Settings2, Shield, type LucideIcon } from "lucide-react";

import { NeoBadge, NeoButton, NeoPanel } from "@/design-system/neo";
import { friendlyServiceError } from "@/shared/copy/emptyStates";
import { previewXrayConfig } from "@/shared/ipc/tauri";
import { Dialog, DialogContent, DialogTitle, DialogTrigger } from "@/shared/ui/surface/dialog";
import { cn } from "@/shared/ui/utils";
import type { FeatureVariant, SubscriptionCapabilities, TransportTuningConfig, TransportTuningProfile } from "@/types";

import { getTuningPresetStates } from "../presentation";

const presets: ReadonlyArray<{ profile: TransportTuningProfile; title: string; description: string; icon: LucideIcon }> = [
  { profile: "off", title: "Стандартный", description: "Использует сетевые параметры из подписки.", icon: Gauge },
  { profile: "fragment_experimental", title: "Усиленный DPI", description: "TLS-фрагментация локального и обходного трафика.", icon: Shield },
  { profile: "conservative", title: "Стабильная сеть", description: "Консервативные сетевые параметры для нестабильного соединения.", icon: Network },
  { profile: "custom_json_overlay", title: "Свой профиль", description: "Ручные параметры сокета и режима XHTTP.", icon: Settings2 },
];

export interface XrayPresetGridProps {
  variant: FeatureVariant;
  tuning: TransportTuningConfig;
  onApply: (tuning: TransportTuningConfig) => void | Promise<void>;
  capabilities?: SubscriptionCapabilities | null;
  hasSubscription?: boolean;
  busy?: boolean;
}

export function XrayPresetGrid(props: XrayPresetGridProps) {
  const [open, setOpen] = useState(false);
  const key = JSON.stringify(props.tuning);
  if (props.variant !== "tv") return <PresetEditor key={key} {...props} />;
  const currentTitle = presets.find(({ profile }) => profile === props.tuning.profile)?.title ?? "Дополнительный профиль";

  return (
    <Dialog open={open} onOpenChange={setOpen}>
      <NeoPanel className="grid gap-3 p-5">
        <h2 className="font-display text-lg text-on-surface">Пресет Xray</h2>
        <p className="text-sm text-on-surface-variant">{currentTitle}</p>
        <DialogTrigger asChild>
          <NeoButton type="button" variant="secondary" className="min-h-12" disabled={props.busy}>Выбрать пресет</NeoButton>
        </DialogTrigger>
      </NeoPanel>
      <DialogContent className="max-h-[88dvh] max-w-[760px] overflow-y-auto rounded-xl border-outline-variant bg-surface p-6" aria-describedby={undefined}>
        <DialogTitle className="font-display text-headline-lg-mobile">Выберите пресет Xray</DialogTitle>
        <PresetEditor key={key} {...props} afterApply={() => setOpen(false)} />
      </DialogContent>
    </Dialog>
  );
}

function PresetEditor({
  variant, tuning, onApply, capabilities, hasSubscription = true, busy = false, afterApply,
}: XrayPresetGridProps & { afterApply?: () => void }) {
  const name = useId();
  const [profile, setProfile] = useState(tuning.profile);
  const [customOverlay, setCustomOverlay] = useState(tuning.custom_overlay ?? "");
  const [preview, setPreview] = useState<string | null>(null);
  const [pending, setPending] = useState<"apply" | "preview" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const tv = variant === "tv";
  const gates = capabilities ? getTuningPresetStates(capabilities) : null;
  const tvBlocked = (value: TransportTuningProfile) => tv && value === "custom_json_overlay";
  const available = (value: TransportTuningProfile) =>
    !tvBlocked(value) && (!gates || gates.some((gate) => gate.value === value && gate.available));
  const locked = pending !== null || busy;
  const canUseDraft = hasSubscription && available(profile) && (profile !== "custom_json_overlay" || customOverlay.trim().length > 0);
  const draft: TransportTuningConfig = profile === "custom_json_overlay" ? { profile, custom_overlay: customOverlay } : { profile };

  async function run(action: "apply" | "preview") {
    setPending(action);
    setError(null);
    try {
      if (action === "preview") {
        const response = await previewXrayConfig(draft);
        setPreview(JSON.stringify(response.config, null, 2));
      } else {
        await onApply(draft);
        afterApply?.();
      }
    } catch (cause) {
      console.warn(`[fracture] Xray preset ${action} failed`, cause);
      setError(friendlyServiceError(cause));
    } finally {
      setPending(null);
    }
  }

  const previewContent = (
    <pre className="neo-focus-ring max-h-[58dvh] overflow-auto rounded-lg bg-surface-container-lowest p-3 text-xs text-tertiary-fixed" tabIndex={0}>
      {preview}
    </pre>
  );

  if (tv && preview !== null) {
    return (
      <div className="grid gap-3">
        <h3 className="font-display text-lg">Конфигурация Xray</h3>
        {previewContent}
        <NeoButton type="button" autoFocus variant="secondary" className="min-h-12" onClick={() => setPreview(null)}>К пресетам</NeoButton>
      </div>
    );
  }

  return (
    <NeoPanel className={cn("grid gap-3 p-4", tv && "border-0 bg-transparent p-0 shadow-none")}>
      {!tv && <h2 className="font-display text-lg text-on-surface">Клиентский пресет Xray</h2>}
      <div role="radiogroup" aria-label="Пресеты Xray" className="grid grid-cols-2 gap-2">
        {presets.map(({ profile: value, title, description, icon: Icon }) => {
          const selected = profile === value;
          const blocked = !hasSubscription || !available(value);
          const reason = tvBlocked(value)
            ? "Доступно на ПК или телефоне"
            : gates?.find((gate) => gate.value === value)?.reason;
          return (
            <label
              key={value}
              className={cn(
                "relative grid min-h-24 content-start gap-2 rounded-lg border border-outline-variant/30 bg-surface-container-low p-3",
                tv && "focus-within:outline-[var(--neo-focus-ring-width)] focus-within:outline-offset-[var(--neo-focus-ring-offset)] focus-within:outline-[var(--neo-focus-ring-color)]",
                tv && "min-h-32 p-4",
                selected && "border-primary-fixed/60 bg-primary-fixed/10",
                blocked ? "opacity-65" : "cursor-pointer",
              )}
            >
              <input
                type="radio"
                name={name}
                value={value}
                aria-label={title}
                checked={selected}
                disabled={locked || blocked}
                className="peer absolute inset-0 size-full cursor-inherit opacity-0"
                onChange={() => { setProfile(value); setError(null); }}
                onKeyDown={tv ? (event) => {
                  if (event.key === "Enter") {
                    event.preventDefault();
                    event.currentTarget.click();
                  }
                } : undefined}
              />
              <span className="neo-focus-ring-track pointer-events-none absolute inset-0 rounded-lg" aria-hidden />
              <Icon aria-hidden className={cn("size-5 text-tertiary-fixed", selected && "text-primary-fixed")} />
              <span className="font-display font-semibold text-on-surface">{title}</span>
              {value === "off" && <NeoBadge variant="connected" className="w-fit whitespace-normal break-words">Рекомендуется</NeoBadge>}
              <span className="text-sm text-on-surface-variant">{description}</span>
              {blocked && reason && <span className="text-xs text-on-surface-variant">{reason}</span>}
            </label>
          );
        })}
      </div>

      {!tv && profile === "custom_json_overlay" && (
        <label className="grid gap-2 text-sm text-on-surface">
          Настройки JSON
          <textarea
            rows={4}
            spellCheck={false}
            disabled={locked || !available(profile)}
            value={customOverlay}
            onChange={(event) => setCustomOverlay(event.currentTarget.value)}
            className="neo-focus-ring min-h-24 rounded-lg border border-outline-variant/40 bg-surface-container-lowest p-3 font-mono"
          />
        </label>
      )}
      {error && <p role="alert" className="text-sm text-error">{error}</p>}

      <div className="flex flex-wrap gap-2">
        <NeoButton type="button" className={tv ? "min-h-12" : "min-h-11"} disabled={locked || !canUseDraft} onClick={() => void run("apply")}>
          {pending === "apply" ? "Применяем…" : "Применить пресет"}
        </NeoButton>
        <NeoButton type="button" variant="ghost" className={cn("min-h-11 text-tertiary-fixed", tv && "min-h-12")} disabled={locked || !canUseDraft} onClick={() => void run("preview")}>
          <Code2 aria-hidden className="size-4" /> {pending === "preview" ? "Подготовка JSON…" : "Показать JSON Xray"}
        </NeoButton>
      </div>

      {!tv && (
        <Dialog open={preview !== null} onOpenChange={(open) => { if (!open) setPreview(null); }}>
          <DialogContent className="w-[calc(100%-2rem)] max-w-3xl rounded-xl border-outline-variant bg-surface" aria-describedby={undefined}>
            <DialogTitle className="font-display text-lg">Конфигурация Xray (пресет)</DialogTitle>
            {previewContent}
          </DialogContent>
        </Dialog>
      )}
    </NeoPanel>
  );
}
