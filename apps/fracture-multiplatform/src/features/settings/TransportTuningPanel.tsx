import { useCallback, useEffect, useMemo, useState, type ReactNode } from "react";
import { toast } from "sonner";

import { NeoBadge, NeoButton, NeoPanel } from "@/design-system/neo";
import { Label } from "@/shared/ui/form/label";
import { Textarea } from "@/shared/ui/form/input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/shared/ui/form/select";
import { useBackStackSheet } from "@/features/navigation";
import { actionableUnavailableCopy, friendlyServiceError } from "@/shared/copy/emptyStates";
import {
  getTuningPresetStates,
  securityLabel,
  transportLabel,
  type TuningPresetState,
  xhttpProfiles,
} from "@/features/profile";
import * as api from "@/shared/ipc/tauri";
import type {
  SubscriptionCapabilities,
  TransportTuningConfig,
  TransportTuningProfile,
} from "@/types";

function UnavailablePresetAlert({ preset }: { preset: TuningPresetState }) {
  const { reason, nextAction } = actionableUnavailableCopy(
    preset.reason,
    preset.nextAction,
  );

  return (
    <div
      role="alert"
      className="rounded-md border border-amber-500/50 bg-amber-500/10 p-3 text-sm text-amber-950 dark:text-amber-100"
    >
      <p>
        Сохранённый пресет «{preset.label}» сейчас недоступен и может не применяться.
        Выберите другой доступный пресет.
      </p>
      <p className="mt-1 text-on-surface-variant">{reason}</p>
      {nextAction ? (
        <p className="mt-1 text-xs">
          <span className="font-label-caps text-label-caps uppercase tracking-widest">
            Действие:{" "}
          </span>
          {nextAction}
        </p>
      ) : null}
    </div>
  );
}

function UnavailablePresetRow({ preset }: { preset: TuningPresetState }) {
  const { reason, nextAction } = actionableUnavailableCopy(
    preset.reason,
    preset.nextAction,
  );

  return (
    <div
      className="flex flex-col gap-1 rounded-lg border border-outline-variant/20 bg-surface-container-low/50 p-3 opacity-80"
      aria-disabled
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <span className="font-label-caps text-label-caps text-on-surface">
          {preset.label}
        </span>
        <NeoBadge variant="default">Недоступно</NeoBadge>
      </div>

      <p className="text-sm text-on-surface-variant">{reason}</p>

      {nextAction ? (
        <p className="text-xs text-on-surface-variant">
          <span className="font-label-caps text-label-caps uppercase tracking-widest text-outline">
            Действие:{" "}
          </span>
          {nextAction}
        </p>
      ) : null}
    </div>
  );
}

function PowerUserDetails({ children }: { children: ReactNode }) {
  return (
    <details className="rounded-md border border-outline-variant/30 bg-surface-container-low/40 p-3 text-sm text-on-surface-variant">
      <summary className="cursor-pointer font-label-caps text-label-caps uppercase tracking-widest text-on-surface">
        Для опытных
      </summary>
      <div className="mt-2 space-y-2 text-sm">{children}</div>
    </details>
  );
}

export function TransportTuningPanel({
  tuning,
  onChange,
  busy,
  hasSubscription,
  capabilities,
}: {
  tuning: TransportTuningConfig;
  onChange: (next: TransportTuningConfig) => void;
  busy: boolean;
  hasSubscription: boolean;
  capabilities?: SubscriptionCapabilities | null;
}) {
  const [previewJson, setPreviewJson] = useState<string | null>(null);
  const [selectOpen, setSelectOpen] = useState(false);
  useBackStackSheet(selectOpen, () => setSelectOpen(false));

  const presetStates = useMemo(
    () => getTuningPresetStates(capabilities),
    [capabilities],
  );
  const xhttpEntries = useMemo(() => xhttpProfiles(capabilities), [capabilities]);
  const availablePresets = presetStates.filter((preset) => preset.available);
  const unavailablePresets = presetStates.filter((preset) => !preset.available);
  const selectedState = presetStates.find((preset) => preset.value === tuning.profile);
  const currentUnavailable = Boolean(selectedState && !selectedState.available);
  const selectValue = selectedState?.available ? tuning.profile : undefined;

  const handlePreview = useCallback(async () => {
    if (!hasSubscription) {
      toast.error("Сначала установите подписку перед предпросмотром конфигурации");
      return;
    }
    try {
      const preview = await api.previewXrayConfig(tuning);
      setPreviewJson(JSON.stringify(preview.config, null, 2));
    } catch (err) {
      setPreviewJson(null);
      toast.error(friendlyServiceError(err));
    }
  }, [hasSubscription, tuning]);

  useEffect(() => {
    setPreviewJson(null);
  }, [tuning.profile, tuning.custom_overlay]);

  return (
    <div className="space-y-4">
      <NeoPanel elevated className="p-5 md:p-6">
        <div className="space-y-2">
          <h3 className="font-display text-headline-lg-mobile text-on-surface md:text-headline-lg">
            Профиль транспортной настройки
          </h3>
          <p className="text-sm text-on-surface-variant">
            Меняет только клиентские настройки на этом устройстве. Адрес сервера и путь
            подключения берутся из ссылки подписки.
          </p>
        </div>
        <div className="mt-4 space-y-4">
          <div className="rounded-md border border-amber-500/40 bg-amber-500/10 p-3 text-sm text-amber-950 dark:text-amber-100">
            Экспериментальные пресеты могут зависеть от региона и провайдера. При неуспешной
            проверке активная конфигурация не заменяется.
          </div>

          {currentUnavailable && selectedState ? (
            <UnavailablePresetAlert preset={selectedState} />
          ) : null}

          <div className="space-y-2">
            <Label>Пресет</Label>
            <Select
              open={selectOpen}
              onOpenChange={setSelectOpen}
              value={selectValue}
              onValueChange={(v) =>
                onChange({
                  ...tuning,
                  profile: v as TransportTuningProfile,
                })
              }
            >
              <SelectTrigger>
                <SelectValue
                  placeholder={
                    currentUnavailable && selectedState
                      ? `${selectedState.label} (недоступен)`
                      : "Выберите пресет"
                  }
                />
              </SelectTrigger>
              <SelectContent>
                {availablePresets.map((preset) => (
                  <SelectItem key={preset.value} value={preset.value}>
                    {preset.label}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
            {selectedState && (
              <p className="text-sm text-muted-foreground">{selectedState.description}</p>
            )}
          </div>

          {unavailablePresets.length > 0 ? (
            <div className="space-y-2">
              <p className="font-label-caps text-label-caps text-on-surface-variant">
                Недоступные пресеты
              </p>
              {unavailablePresets.map((preset) => (
                <UnavailablePresetRow key={preset.value} preset={preset} />
              ))}
            </div>
          ) : null}

          {tuning.profile === "fragment_experimental" && (
            <PowerUserDetails>
              <p>
                Этот пресет дробит только локальный и обходной трафик. Ссылки подписки и
                проксирование через выбранный профиль не фрагментируются.
              </p>
            </PowerUserDetails>
          )}

          {tuning.profile === "custom_json_overlay" && (
            <div className="space-y-2">
              <div className="flex flex-wrap items-center gap-2">
                <Label>Дополнительные настройки</Label>
                <NeoBadge variant="telemetry" className="normal-case tracking-normal">
                  для опытных
                </NeoBadge>
              </div>
              <Textarea
                rows={6}
                disabled={busy || currentUnavailable}
                value={tuning.custom_overlay ?? ""}
                onChange={(e) =>
                  onChange({ ...tuning, custom_overlay: e.target.value })
                }
                placeholder='{"sockopt":{"tcpFastOpen":true}}'
              />
              <PowerUserDetails>
                <p>
                  Разрешён ограниченный JSON: сетевые параметры сокета и опциональный режим
                  XHTTP. Поля сервера (адрес, порт, ключи, SNI, path) из подписки не
                  перезаписываются.
                </p>
              </PowerUserDetails>
            </div>
          )}

          <div className="flex flex-wrap gap-2">
            <NeoButton variant="secondary" disabled={busy} onClick={() => void handlePreview()}>
              Предпросмотр конфигурации
            </NeoButton>
          </div>

          {previewJson && (
            <pre className="rounded-md border bg-muted/30 p-3 text-xs overflow-auto max-h-64">
              {previewJson}
            </pre>
          )}
        </div>
      </NeoPanel>

      {hasSubscription ? (
        <NeoPanel className="p-5 md:p-6">
          <div className="space-y-2">
            <h3 className="font-display text-headline-lg-mobile text-on-surface md:text-headline-lg">
              XHTTP-профили подписки
            </h3>
            <p className="text-sm text-on-surface-variant">
              Путь и режим берутся из импортированных профилей — пресеты только переключают
              клиентские настройки на устройстве.
            </p>
          </div>

          {xhttpEntries.length === 0 ? (
            <p className="mt-4 text-sm text-muted-foreground">
              В текущей подписке нет поддерживаемых XHTTP-профилей.
            </p>
          ) : (
            <div className="mt-4 space-y-4 text-sm">
              {xhttpEntries.map((profile) => (
                <div
                  key={profile.tag}
                  className="space-y-2 border-t first:border-t-0 first:pt-0 pt-4"
                >
                  <div className="flex flex-wrap items-center gap-2">
                    <NeoBadge variant="default" className="normal-case tracking-normal">
                      {profile.xhttp_mode ?? "xhttp"}
                    </NeoBadge>
                    <span>{profile.display_name}</span>
                  </div>
                  <dl className="grid gap-1 sm:grid-cols-2">
                    <div>
                      <dt className="text-muted-foreground">Транспорт</dt>
                      <dd>
                        {transportLabel(profile.transport)}
                        {profile.xhttp_mode ? ` · ${profile.xhttp_mode}` : ""}
                      </dd>
                    </div>
                    <div>
                      <dt className="text-muted-foreground">Path</dt>
                      <dd>
                        {profile.path ? (
                          <code className="text-xs">{profile.path}</code>
                        ) : (
                          "—"
                        )}
                      </dd>
                    </div>
                    <div>
                      <dt className="text-muted-foreground">Безопасность</dt>
                      <dd>{securityLabel(profile.security)}</dd>
                    </div>
                    {profile.sni ? (
                      <div>
                        <dt className="text-muted-foreground">SNI</dt>
                        <dd>{profile.sni}</dd>
                      </div>
                    ) : null}
                  </dl>
                </div>
              ))}
            </div>
          )}
        </NeoPanel>
      ) : null}
    </div>
  );
}
