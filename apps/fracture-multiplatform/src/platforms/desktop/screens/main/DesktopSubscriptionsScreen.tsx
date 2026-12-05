import { Link2, Plus, RefreshCw, Replace, Trash2 } from "lucide-react";
import { useState } from "react";
import { Description as DialogDescription } from "@radix-ui/react-dialog";

import { NeoButton, NeoPanel, NeoProgressBar, NeoScreenFrame } from "@/design-system/neo";
import { supportedProfiles, unsupportedProfiles, UnsupportedReason, XrayPresetGrid } from "@/features/profile";
import { ContextEmptyPanel } from "@/features/settings";
import { useTransportPaths } from "@/features/telemetry";
import { ServerCards } from "@/platforms/desktop/screens/servers/ServerCards";
import { SubscriptionSourceFields } from "@/platforms/desktop/screens/servers/SubscriptionSourceFields";
import type { DesktopAppState } from "@/platforms/desktop/useDesktopApp";
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from "@/shared/ui/surface/dialog";
import type { SubscriptionDraft, SubscriptionSource } from "@/types";

type Props = Pick<DesktopAppState,
  | "baselineConfig" | "subscriptionDraft" | "busy" | "connectionBusy"
  | "subscriptionProgress" | "progressPhase" | "progressPct" | "meta" | "hasInstalledSubscription"
  | "PHASE_LABELS" | "formatDate" | "handleInstallSubscription" | "handleUpdateSubscription"
  | "handleDeleteSubscription" | "capabilities" | "selectedProfileTag" | "profileSelectionNotice"
  | "selectProfile" | "tuningDraft" | "handleSaveTuning" | "connectionMode" | "connectionPhase"
>;

function subscriptionLabel(source: SubscriptionSource | null | undefined): string {
  if (source?.type === "url") {
    try {
      const url = new URL(source.url);
      return ["https:", "http:"].includes(url.protocol) ? url.hostname : "Подписка по ссылке";
    } catch {
      return "Подписка по ссылке";
    }
  }
  return source?.type === "local_file" ? "Локальный файл" : "Подписка";
}

export function DesktopSubscriptionsScreen(app: Props) {
  const [dialog, setDialog] = useState<"add" | "replace" | "delete" | null>(null);
  const [draft, setDraft] = useState<SubscriptionDraft>(app.subscriptionDraft);
  const { hasInstalledSubscription: installed, capabilities, selectedProfileTag, subscriptionProgress } = app;
  const locked = app.busy || app.connectionBusy;
  const profiles = supportedProfiles(capabilities);
  const unsupported = unsupportedProfiles(capabilities);
  const sourceLabel = subscriptionLabel(app.baselineConfig?.subscription_source);
  const paths = useTransportPaths({
    platform: "desktop", allowRelayFallback: app.connectionMode === "proxy",
    enabled: Boolean(selectedProfileTag),
    refreshKey: `${selectedProfileTag}|${app.meta?.last_update}|${app.connectionPhase}|${app.connectionMode}`,
  });
  const openImport = (kind: "add" | "replace") => {
    setDraft({ sourceType: kind === "add" ? app.subscriptionDraft.sourceType : "url", url: "", localFile: "" });
    setDialog(kind);
  };
  const dialogTitle = dialog === "delete" ? "Удалить подписку?" : dialog === "replace" ? "Заменить подписку" : "Добавить подписку или сервер";

  return (
    <NeoScreenFrame data-screen="desktop-servers" title="Серверы и подписки">
      <div className="@container">
        <div className="grid items-start gap-4 @min-[520px]:grid-cols-[minmax(0,1.25fr)_minmax(0,1fr)]">
          <section className="grid min-w-0 gap-4">
            <NeoPanel className="grid gap-3 p-4">
              <div className="flex items-center gap-3">
                <Link2 aria-hidden className="size-5 shrink-0 text-primary-fixed" />
                <div className="min-w-0">
                  <h2 className="break-words font-display text-lg">{installed ? sourceLabel : "Подписка не установлена"}</h2>
                  {installed && <p className="text-sm text-on-surface-variant">Обновлено · {app.formatDate(app.meta?.last_update)}</p>}
                </div>
              </div>
              <div className="flex flex-wrap gap-2">
                <NeoButton disabled={locked} onClick={() => openImport("add")}><Plus aria-hidden className="size-4" /> Добавить</NeoButton>
                <NeoButton variant="secondary" disabled={locked || !installed} onClick={app.handleUpdateSubscription}><RefreshCw aria-hidden className="size-4" /> Обновить</NeoButton>
                <NeoButton variant="secondary" disabled={locked || !installed} onClick={() => openImport("replace")}><Replace aria-hidden className="size-4" /> Заменить</NeoButton>
                <NeoButton variant="ghost" className="text-error" disabled={locked || !installed} onClick={() => setDialog("delete")}><Trash2 aria-hidden className="size-4" /> Удалить</NeoButton>
              </div>
              {subscriptionProgress && (
                <div role="status" className="grid gap-2 text-sm text-on-surface-variant">
                  {app.PHASE_LABELS[app.progressPhase]} {subscriptionProgress.message}
                  <NeoProgressBar value={app.progressPct} />
                </div>
              )}
              {app.profileSelectionNotice && <p role="status" className="text-sm text-tertiary-fixed">{app.profileSelectionNotice}</p>}
            </NeoPanel>
            {installed && (
              <div className="grid gap-3">
                <h2 className="font-display text-lg">Серверы подписки ({profiles.length})</h2>
                <ServerCards profiles={profiles} selectedTag={selectedProfileTag}
                  paths={paths.snapshot?.paths} disabled={locked} onSelect={(tag) => void app.selectProfile(tag)} />
                <p className="text-sm text-on-surface-variant">Неподдерживаемые профили: {unsupported.length}</p>
                {unsupported.length > 0 && <UnsupportedReason warnings={unsupported.flatMap((profile) => profile.warnings ?? [])} />}
                {capabilities?.skipped_errors?.length ? <UnsupportedReason warnings={capabilities.skipped_errors} /> : null}
              </div>
            )}
            {!installed && (
              <ContextEmptyPanel title="Добавьте серверы" description="Вставьте ссылку подписки или импортируйте локальный файл."
                primaryAction={{ label: "Установить подписку", onClick: () => openImport("add") }} />
            )}
          </section>
          <div className="min-w-0 @min-[520px]:@max-[730px]:[&_[role=radiogroup]]:grid-cols-1">
            <XrayPresetGrid variant="desktop" capabilities={capabilities} hasSubscription={installed}
              tuning={app.tuningDraft} onApply={app.handleSaveTuning} busy={locked} />
          </div>
        </div>
      </div>

      <Dialog open={dialog !== null} onOpenChange={(next) => { if (!next && !locked) setDialog(null); }}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{dialogTitle}</DialogTitle>
            <DialogDescription className="text-sm text-on-surface-variant">
              {dialog === "delete" ? "Все серверы подписки будут удалены с этого устройства." : (
                <>
                  Вставьте URL подписки, ссылку vless:// или укажите путь к локальному файлу.
                  {installed && " Новый источник заменит текущую подписку."}
                </>
              )}
            </DialogDescription>
          </DialogHeader>
          {dialog === "delete" ? (
            <DialogFooter>
              <NeoButton variant="secondary" disabled={locked} onClick={() => setDialog(null)}>Отмена</NeoButton>
              <NeoButton variant="destructive" disabled={locked} onClick={() => { setDialog(null); void app.handleDeleteSubscription(); }}>Удалить</NeoButton>
            </DialogFooter>
          ) : (
            <form className="grid gap-4" onSubmit={async (event) => {
              event.preventDefault();
              if (!locked && await app.handleInstallSubscription(draft)) setDialog(null);
            }}>
              <SubscriptionSourceFields draft={draft} disabled={locked} onChange={setDraft} />
              {subscriptionProgress?.phase === "error" && <p role="alert" className="text-sm text-error">{subscriptionProgress.message}</p>}
              <DialogFooter>
                <NeoButton type="button" variant="secondary" disabled={locked} onClick={() => setDialog(null)}>Отмена</NeoButton>
                <NeoButton type="submit" disabled={locked}>{dialog === "replace" ? "Сохранить" : "Добавить"}</NeoButton>
              </DialogFooter>
            </form>
          )}
        </DialogContent>
      </Dialog>
    </NeoScreenFrame>
  );
}
