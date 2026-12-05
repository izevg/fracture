import { useState } from "react";
import { Check, QrCode, RefreshCw, Server } from "lucide-react";

import { NeoBadge, NeoButton, NeoPanel, SegmentedTabs } from "@/design-system/neo";
import { useBackStackSheet } from "@/features/navigation";
import { securityLabel, supportedProfiles, transportLabel, UnsupportedReason, XrayPresetGrid } from "@/features/profile";
import { SubscriptionImportForm } from "@/platforms/mobile/screens/setup/SubscriptionImportForm";
import type { MobileVariant } from "@/platforms/mobile/state/navigation";
import type { UseMobileAppReturn } from "@/platforms/mobile/useMobileApp";
import { cn } from "@/shared/ui/utils";

const tabs = [
  { value: "servers", label: "Серверы" },
  { value: "presets", label: "Пресеты Xray" },
  { value: "subscription", label: "Подписка" },
] as const;

export function MobileSubscriptionsScreen({ app, variant = "mobile" }: { app: UseMobileAppReturn; variant?: MobileVariant }) {
  const [tab, setTab] = useState<(typeof tabs)[number]["value"]>("servers");
  const [editing, setEditing] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);
  useBackStackSheet(confirmDelete, () => setConfirmDelete(false));
  const tv = variant === "tv";
  const mobile = variant === "mobile";
  const profiles = supportedProfiles(app.capabilities);
  const draft = app.routing.draft;

  const servers = (
    <section aria-label="Серверы подписки" className="grid content-start gap-3">
      {!mobile && <h2 className="font-display text-lg">Серверы подписки ({profiles.length})</h2>}
      {profiles.map((profile) => {
        const selected = app.selectedProfileTag === profile.tag;
        return (
          <NeoPanel key={profile.tag} active={selected} className="flex min-w-0 items-center gap-3 p-3">
            <Server className="size-5 shrink-0 text-tertiary-fixed" aria-hidden />
            <div className="min-w-0 flex-1">
              <h3 className="truncate font-display text-base font-semibold">{profile.display_name || profile.tag}</h3>
              <p className="break-words font-mono text-xs text-on-surface-variant">
                {profile.protocol.toUpperCase()} · {transportLabel(profile.transport)} · {securityLabel(profile.security)}
              </p>
            </div>
            {selected ? <NeoBadge variant="connected"><Check aria-hidden className="mr-1 size-3" />Активен</NeoBadge> : (
              <NeoButton
                variant="secondary"
                size="sm"
                aria-label={`Выбрать ${profile.display_name || profile.tag}`}
                disabled={app.busy}
                data-focus-key={`profile-${profile.tag}`}
                onClick={() => void app.selectProfile(profile.tag)}
              >Выбрать</NeoButton>
            )}
          </NeoPanel>
        );
      })}
      {profiles.length === 0 && (
        <NeoPanel className="grid gap-2 p-5">
          <p>{app.hasStoredSubscription ? "Нет поддерживаемых серверов" : "Добавьте подписку, чтобы выбрать сервер."}</p>
          {mobile && <NeoButton variant="secondary" onClick={() => setTab("subscription")}>Подключить подписку</NeoButton>}
        </NeoPanel>
      )}
      {app.profileSelectionNotice && <UnsupportedReason warnings={[app.profileSelectionNotice]} compact />}
      {Boolean(app.capabilities?.skipped_errors?.length) && <UnsupportedReason skipped_errors={app.capabilities?.skipped_errors} compact />}
    </section>
  );

  const presets = draft && (
    <XrayPresetGrid
      variant={variant}
      tuning={draft.tuning}
      capabilities={app.effectiveCapabilities}
      hasSubscription={app.hasStoredSubscription}
      busy={app.routing.saving || app.routing.dirty || app.busy}
      onApply={app.applyXrayPreset}
    />
  );

  const subscription = (
    <section aria-label="Управление подпиской" className="grid content-start gap-3">
      <NeoPanel className="grid gap-3 p-4">
        <h2 className="font-display text-lg">Подписка</h2>
        <p className="text-sm text-on-surface-variant">
          {app.persistedSubscription ? `${app.subscriptionSource === "url" ? "Источник: URL" : "Локальная конфигурация"} · Серверов: ${app.persistedSubscription.preview.profile_count}` : "Подписка не добавлена"}
        </p>
        {app.hasStoredSubscription && (
          <div className="flex flex-wrap gap-2">
            {app.subscriptionSource === "url" && (
              <NeoButton variant="secondary" disabled={app.busy} onClick={() => void app.handleUpdateSubscription()}>
                <RefreshCw className="size-4" aria-hidden /> Обновить подписку
              </NeoButton>
            )}
            {!tv && <NeoButton variant="ghost" onClick={() => setEditing(!editing)}>{editing ? "Закрыть форму" : "Заменить подписку"}</NeoButton>}
            <NeoButton variant="ghost" className="text-error" disabled={app.busy} onClick={() => setConfirmDelete(true)}>Удалить подписку</NeoButton>
          </div>
        )}
        {confirmDelete && (
          <div role="group" aria-label="Удаление подписки" className="grid gap-2 rounded-lg border border-error/30 p-3">
            <p className="text-sm">Удалить сохранённую подписку и список серверов?</p>
            <div className="flex flex-wrap gap-2">
              <NeoButton disabled={app.busy} onClick={() => {
                setConfirmDelete(false);
                void app.handleDeleteSubscription();
              }}>Удалить</NeoButton>
              <NeoButton variant="secondary" onClick={() => setConfirmDelete(false)}>Отмена</NeoButton>
            </div>
          </div>
        )}
        {tv && (
          <NeoButton onClick={() => void app.openTvPairing("subscription")} disabled={app.busy}>
            <QrCode className="size-5" aria-hidden /> Импорт по QR с телефона
          </NeoButton>
        )}
      </NeoPanel>
      {!tv && (!app.hasStoredSubscription || editing) && <SubscriptionImportForm app={app} onInstalled={() => setEditing(false)} />}
    </section>
  );

  return (
    <div className="grid w-full content-start gap-4">
      <h1 data-screen-heading="" tabIndex={-1} className="neo-focus-ring font-display text-headline-lg-mobile md:text-headline-lg">
        {variant === "tablet" ? "Серверы и пресеты" : "Серверы"}
      </h1>
      {mobile && <SegmentedTabs aria-label="Разделы серверов" options={tabs} value={tab} onValueChange={setTab} />}
      <div className={cn("grid min-w-0 items-start gap-4", !mobile && "grid-cols-[minmax(0,7fr)_minmax(0,5fr)]")}>
        {(!mobile || tab === "servers") && servers}
        <div className="grid min-w-0 gap-4 empty:hidden">
          {(!mobile || tab === "presets") && presets}
          {(!mobile || tab === "subscription") && subscription}
        </div>
      </div>
    </div>
  );
}
