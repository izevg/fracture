import { RefreshCw, Trash2 } from "lucide-react";
import { useRef, useState } from "react";

import { ContextEmptyPanel } from "@/features/settings";
import {
  NeoButton,
  NeoInputFrame,
  NEO_CARD_HOVER_TITLE_CLASS,
  NeoPanel,
  NeoProgressBar,
  NeoScreenFrame,
} from "@/design-system/neo";
import {
  ProfileFeatureGrid,
  ProfileSelector,
  UnsupportedReason,
} from "@/features/profile";
import { Button } from "@/shared/ui/action/button";
import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/shared/ui/surface/dialog";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/shared/ui/form/select";
import { Label } from "@/shared/ui/form/label";
import type { DesktopAppState } from "@/platforms/desktop/useDesktopApp";
import type {
  SubscriptionDraft,
  SubscriptionProgressPhase,
  SubscriptionSource,
} from "@/types";
import { noSupportedProfilesContent, subscriptionEmptyContent } from "@/shared/copy/emptyStates";
import { supportedProfiles, unsupportedProfiles } from "@/features/profile";
import { redactSubscriptionUrl } from "@/shared/security/redaction";
import { cn } from "@/shared/ui/utils";

type Props = Pick<
  DesktopAppState,
  | "baselineConfig"
  | "subscriptionDraft"
  | "setSubscriptionDraft"
  | "busy"
  | "subscriptionProgress"
  | "progressPhase"
  | "progressPct"
  | "meta"
  | "hasInstalledSubscription"
  | "PHASE_LABELS"
  | "formatDate"
  | "handleInstallSubscription"
  | "handleUpdateSubscription"
  | "handleDeleteSubscription"
  | "capabilities"
  | "selectedProfileTag"
  | "profileSelectionNotice"
  | "selectProfile"
  | "setActiveScreen"
>;

function persistedSubscriptionLabel(source: SubscriptionSource | null | undefined): string {
  if (!source) return "Подписка";
  if (source.type === "url") {
    return redactSubscriptionUrl(source.url);
  }
  if (source.type === "local_file") {
    return source.path.trim() || "Локальный файл";
  }
  return "Локальный файл";
}

function persistedSubscriptionSourceTypeLabel(
  source: SubscriptionSource | null | undefined,
): string {
  if (!source) return "";
  return source.type === "url" ? "Источник: URL" : "Источник: локальный файл";
}

export function DesktopSubscriptionsScreen({
  baselineConfig,
  subscriptionDraft,
  setSubscriptionDraft,
  busy,
  subscriptionProgress,
  progressPhase,
  progressPct,
  meta,
  hasInstalledSubscription,
  PHASE_LABELS,
  formatDate,
  handleInstallSubscription,
  handleUpdateSubscription,
  handleDeleteSubscription,
  capabilities,
  selectedProfileTag,
  profileSelectionNotice,
  selectProfile,
}: Props) {
  const [deleteOpen, setDeleteOpen] = useState(false);
  const urlFieldRef = useRef<HTMLDivElement>(null);
  const installedSource = baselineConfig?.subscription_source;

  const confirmDelete = () => {
    setDeleteOpen(false);
    void handleDeleteSubscription();
  };

  const focusUrlField = () => {
    setSubscriptionDraft((d) => ({ ...d, sourceType: "url" }));
    urlFieldRef.current?.scrollIntoView({ behavior: "smooth", block: "center" });
  };

  const unsupportedProfileWarnings = unsupportedProfiles(capabilities).flatMap(
    (profile) => profile.warnings ?? [],
  );
  const skippedErrors = capabilities?.skipped_errors ?? [];
  const noSubscriptionContent = subscriptionEmptyContent("no_subscription", "desktop");
  const hasSupportedProfiles = supportedProfiles(capabilities).length > 0;
  const noSupportedContent = noSupportedProfilesContent(capabilities);

  return (
    <NeoScreenFrame title="Подписки" mainClassName="max-w-5xl">
      {!hasInstalledSubscription && (
        <ContextEmptyPanel
          className="mb-6"
          title={noSubscriptionContent.title}
          description={noSubscriptionContent.description}
          primaryAction={{
            label: noSubscriptionContent.primaryCta.label,
            onClick: focusUrlField,
          }}
        />
      )}

      {hasInstalledSubscription && (
        <NeoPanel interactive elevated className="mb-6 min-w-0 overflow-hidden p-6">
          <header className="mb-4 flex items-start justify-between gap-4">
            <div className="min-w-0 space-y-1">
              <h2
                className={cn(
                  "truncate font-display text-headline-lg-mobile text-on-surface md:text-headline-lg",
                  NEO_CARD_HOVER_TITLE_CLASS,
                )}
              >
                {persistedSubscriptionLabel(installedSource)}
              </h2>
              <p className="font-code-sm text-code-sm text-on-surface-variant">
                {persistedSubscriptionSourceTypeLabel(installedSource)}
              </p>
            </div>
          </header>

          <dl className="mb-4 grid gap-4 font-code-sm text-code-sm sm:grid-cols-2">
            <div>
              <dt className="text-on-surface-variant">Последнее обновление</dt>
              <dd className="text-on-surface">{formatDate(meta?.last_update)}</dd>
            </div>
            <div>
              <dt className="text-on-surface-variant">Количество профилей</dt>
              <dd className="text-on-surface">{meta?.profile_count ?? "—"}</dd>
            </div>
            {meta?.last_error && (
              <div className="text-error sm:col-span-2">{meta.last_error}</div>
            )}
          </dl>

          <div className="flex flex-wrap gap-2">
            <NeoButton
              variant="secondary"
              size="sm"
              disabled={busy}
              onClick={handleUpdateSubscription}
            >
              <RefreshCw className="mr-1.5 size-4" />
              Обновить
            </NeoButton>
            <NeoButton
              variant="ghost"
              size="sm"
              disabled={busy}
              className="text-error hover:bg-error/10 hover:text-error"
              onClick={() => setDeleteOpen(true)}
            >
              <Trash2 className="mr-1.5 size-4" />
              Удалить
            </NeoButton>
          </div>
        </NeoPanel>
      )}

      {hasInstalledSubscription && capabilities && !hasSupportedProfiles && (
        <ContextEmptyPanel
          className="mb-6"
          title={noSupportedContent.title}
          description={noSupportedContent.description}
          primaryAction={{
            label: "Обновить подписку",
            onClick: () => void handleUpdateSubscription(),
          }}
        >
          <p className="text-sm text-on-surface-variant">
            {noSupportedContent.diagnosticsHint}
          </p>
          {(skippedErrors.length > 0 || unsupportedProfileWarnings.length > 0) && (
            <UnsupportedReason
              warnings={unsupportedProfileWarnings}
              skipped_errors={skippedErrors}
            />
          )}
        </ContextEmptyPanel>
      )}

      {hasInstalledSubscription && capabilities && hasSupportedProfiles && (
        <NeoPanel elevated className="mb-6 min-w-0 overflow-hidden p-6">
          <header className="mb-4 space-y-1">
            <h2 className="font-display text-headline-lg-mobile text-on-surface md:text-headline-lg">
              Профили подписки
            </h2>
            <p className="font-code-sm text-code-sm text-on-surface-variant">
              Поддерживаемых:{" "}
              <strong className="text-on-surface">
                {capabilities.supported_profile_count ?? 0}
              </strong>
              {" · "}
              Неподдерживаемых:{" "}
              <strong className="text-on-surface">
                {capabilities.unsupported_profile_count ?? 0}
              </strong>
            </p>
          </header>

          <ProfileSelector
            capabilities={capabilities}
            selectedTag={selectedProfileTag}
            notice={profileSelectionNotice}
            busy={busy}
            onSelect={(tag) => void selectProfile(tag)}
          />

          {(skippedErrors.length > 0 || unsupportedProfileWarnings.length > 0) && (
            <div className="mt-4 space-y-2">
              <UnsupportedReason
                warnings={unsupportedProfileWarnings}
                skipped_errors={skippedErrors}
              />
            </div>
          )}

          <div className="mt-6 border-t border-outline-variant/20 pt-4">
            <p className="mb-3 font-label-caps text-label-caps text-on-surface-variant">
              Возможности подписки
            </p>
            <ProfileFeatureGrid capabilities={capabilities} compact />
          </div>
        </NeoPanel>
      )}

      <NeoPanel elevated className="min-w-0 overflow-hidden p-6">
        <header className="mb-6 space-y-2">
          <h2 className="font-display text-headline-lg-mobile text-on-surface md:text-headline-lg">
            Источник подписки
          </h2>
          <p className="font-body-md text-body-md break-words text-on-surface-variant">
            Установка или обновление VLESS-подписки; служба проверяет конфиг через Xray перед
            применением.
          </p>
        </header>

        <div className="space-y-4">
          <div className="space-y-2">
            <Label className="font-label-caps text-label-caps uppercase tracking-widest text-on-surface-variant">
              Тип источника
            </Label>
            <Select
              value={subscriptionDraft.sourceType}
              onValueChange={(v) =>
                setSubscriptionDraft((d: SubscriptionDraft) => ({
                  ...d,
                  sourceType: v as SubscriptionDraft["sourceType"],
                }))
              }
            >
              <SelectTrigger className="w-full min-w-0 max-w-full border-outline-variant/30 bg-surface-container-low font-code-sm">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="url">URL</SelectItem>
                <SelectItem value="local_file">Локальный файл</SelectItem>
              </SelectContent>
            </Select>
          </div>

          {subscriptionDraft.sourceType === "url" ? (
            <div ref={urlFieldRef}>
              <NeoInputFrame
                label="URL подписки"
                type="url"
                value={subscriptionDraft.url}
                onChange={(e) =>
                  setSubscriptionDraft((d) => ({ ...d, url: e.target.value }))
                }
                placeholder="https://example.com/subscription"
              />
            </div>
          ) : (
            <NeoInputFrame
              label="Путь к локальному файлу"
              value={subscriptionDraft.localFile}
              onChange={(e) =>
                setSubscriptionDraft((d) => ({ ...d, localFile: e.target.value }))
              }
              placeholder="/path/to/subscription.txt"
            />
          )}

          <div className="flex flex-wrap gap-2">
            <NeoButton disabled={busy} onClick={handleInstallSubscription}>
              Установить подписку
            </NeoButton>
            <NeoButton variant="secondary" disabled={busy} onClick={handleUpdateSubscription}>
              Обновить подписку
            </NeoButton>
          </div>

          {subscriptionProgress && (
            <NeoPanel interactive className="space-y-2 p-4">
              <div
                className={cn(
                  "font-label-caps text-label-caps uppercase text-on-surface",
                  NEO_CARD_HOVER_TITLE_CLASS,
                )}
              >
                {PHASE_LABELS[progressPhase as SubscriptionProgressPhase]}
              </div>
              <NeoProgressBar
                value={progressPct}
                variant={
                  progressPhase === "error"
                    ? "error"
                    : progressPhase === "done"
                      ? "done"
                      : "default"
                }
              />
              {subscriptionProgress.message && (
                <p className="font-code-sm text-code-sm text-on-surface-variant">
                  {subscriptionProgress.message}
                </p>
              )}
            </NeoPanel>
          )}

          {!hasInstalledSubscription && (
            <dl className="grid gap-4 font-code-sm text-code-sm sm:grid-cols-2">
              <div>
                <dt className="text-on-surface-variant">Последнее обновление</dt>
                <dd className="text-on-surface">{formatDate(meta?.last_update)}</dd>
              </div>
              <div>
                <dt className="text-on-surface-variant">Количество профилей</dt>
                <dd className="text-on-surface">{meta?.profile_count ?? "—"}</dd>
              </div>
              {meta?.last_error && (
                <div className="text-error sm:col-span-2">{meta.last_error}</div>
              )}
            </dl>
          )}
        </div>
      </NeoPanel>

      <Dialog open={deleteOpen} onOpenChange={setDeleteOpen}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>Удалить подписку?</DialogTitle>
          </DialogHeader>
          <p className="text-sm text-on-surface-variant">
            Конфигурация Xray и метаданные подписки будут удалены. Прокси и движок перейдут в
            состояние без активной подписки.
          </p>
          <DialogFooter>
            <Button variant="secondary" disabled={busy} onClick={() => setDeleteOpen(false)}>
              Отмена
            </Button>
            <Button variant="destructive" disabled={busy} onClick={confirmDelete}>
              Удалить
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </NeoScreenFrame>
  );
}
