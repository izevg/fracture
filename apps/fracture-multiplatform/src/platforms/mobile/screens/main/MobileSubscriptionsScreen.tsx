import { Label } from "@/shared/ui/form/label";
import { Textarea } from "@/shared/ui/form/input";
import { Plus, RefreshCw, Trash2 } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import { ContextEmptyPanel } from "@/features/settings";
import {
  NeoBadge,
  NeoButton,
  NeoFab,
  NeoInputFrame,
  NEO_CARD_HOVER_TITLE_CLASS,
  NeoPanel,
  ProfileInstallLabel,
} from "@/design-system/neo";
import {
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
import { useBackStackSheet } from "@/features/navigation";
import type { UseMobileAppReturn } from "@/platforms/mobile/useMobileApp";
import { noSupportedProfilesContent, subscriptionEmptyContent } from "@/shared/copy/emptyStates";
import {
  getValidatedSelectedProfile,
  supportedProfiles,
  unsupportedProfiles,
} from "@/features/profile";
import { cn } from "@/shared/ui/utils";

interface MobileSubscriptionsScreenProps {
  app: UseMobileAppReturn;
}

export function MobileSubscriptionsScreen({ app }: MobileSubscriptionsScreenProps) {
  const {
    port,
    portError,
    subscriptionSource,
    subscriptionBody,
    subscriptionUrl,
    busy,
    preview,
    persistedSubscription,
    restoredFromStorage,
    hasStoredSubscription,
    capabilities,
    selectedProfileTag,
    profileSelectionNotice,
    selectProfile,
    handlePortChange,
    handleSubscriptionSourceChange,
    handleSubscriptionBodyChange,
    handleSubscriptionUrlChange,
    handlePreview,
    handleInstall,
    handleDeleteSubscription,
    handleUpdateSubscription,
    navigateTo,
  } = app;

  const formRef = useRef<HTMLDivElement>(null);
  const urlFieldRef = useRef<HTMLDivElement>(null);
  const [deleteOpen, setDeleteOpen] = useState(false);
  useBackStackSheet(deleteOpen, () => setDeleteOpen(false));
  const [pendingProfileTag, setPendingProfileTag] = useState<string | null>(null);

  const previewCapabilities = preview?.capabilities ?? null;
  const pendingProfile = getValidatedSelectedProfile(previewCapabilities, pendingProfileTag);
  const storedCapabilities = capabilities;

  useEffect(() => {
    if (preview) {
      setPendingProfileTag(preview.selected_profile_tag ?? null);
    } else {
      setPendingProfileTag(null);
    }
  }, [preview]);

  const confirmDelete = () => {
    setDeleteOpen(false);
    void handleDeleteSubscription();
  };

  const focusUrlField = () => {
    handleSubscriptionSourceChange("url");
    urlFieldRef.current?.scrollIntoView({ behavior: "smooth", block: "center" });
  };

  const pendingProfileName = pendingProfile
    ? pendingProfile.display_name || pendingProfile.tag
    : null;

  const previewSkippedErrors = previewCapabilities?.skipped_errors ?? preview?.skipped_errors ?? [];
  const previewUnsupportedWarnings = unsupportedProfiles(previewCapabilities).flatMap(
    (profile) => profile.warnings ?? [],
  );
  const noSubscriptionContent = subscriptionEmptyContent("no_subscription", "mobile");
  const previewHasSupportedProfiles = supportedProfiles(previewCapabilities).length > 0;
  const previewNoSupportedContent = noSupportedProfilesContent(previewCapabilities);
  const storedHasSupportedProfiles = supportedProfiles(storedCapabilities).length > 0;
  const storedNoSupportedContent = noSupportedProfilesContent(storedCapabilities);
  const storedUnsupportedWarnings = unsupportedProfiles(storedCapabilities).flatMap(
    (profile) => profile.warnings ?? [],
  );
  const storedSkippedErrors = storedCapabilities?.skipped_errors ?? [];

  return (
    <div className="relative flex w-full flex-col gap-6">
      <header>
        <h1
          tabIndex={-1}
          data-screen-heading=""
          className="neo-focus-ring font-display text-headline-lg-mobile text-tertiary md:text-headline-lg"
        >
          Подписки
        </h1>
        <p className="mt-1 font-body-md text-body-md text-on-surface-variant">
          Проверка и сохранение конфигурации для мобильного клиента
        </p>
      </header>

      {!hasStoredSubscription && (
        <ContextEmptyPanel
          title={noSubscriptionContent.title}
          description={noSubscriptionContent.description}
          primaryAction={{
            label: noSubscriptionContent.primaryCta.label,
            onClick: focusUrlField,
          }}
        />
      )}

      {hasStoredSubscription && persistedSubscription && (
        <NeoPanel interactive elevated className="flex flex-col gap-4 p-5 md:p-6">
          <div className="flex flex-wrap items-start justify-between gap-3">
            <div className="min-w-0 space-y-2">
              <h2
                className={cn(
                  "truncate font-code-sm text-code-sm text-on-surface",
                  NEO_CARD_HOVER_TITLE_CLASS,
                )}
              >
                {persistedSubscription.source_kind === "url"
                  ? "URL подписки (сохранена)"
                  : "Подписка из тела (сохранена)"}
              </h2>
              <div className="flex flex-wrap items-center gap-2">
                <NeoBadge variant={persistedSubscription.stored ? "success" : "default"}>
                  {persistedSubscription.stored ? "Сохранено" : "Не сохранено"}
                </NeoBadge>
                <span className="text-xs text-on-surface-variant">
                  Источник: <strong>{persistedSubscription.source_kind}</strong>
                </span>
              </div>
              {restoredFromStorage && persistedSubscription.stored && (
                <p className="text-xs text-on-surface-variant">
                  Конфигурация восстановлена из хранилища устройства
                </p>
              )}
            </div>
          </div>

          {persistedSubscription.preview && (
            <dl className="grid gap-2 text-sm">
              <div>
                <dt className="text-on-surface-variant">Профилей</dt>
                <dd>
                  <strong className="font-code-sm text-code-sm text-primary-fixed">
                    {persistedSubscription.preview.profile_count}
                  </strong>
                </dd>
              </div>
            </dl>
          )}

          {storedCapabilities && !storedHasSupportedProfiles && (
            <ContextEmptyPanel
              compact
              className="border-outline-variant/20"
              title={storedNoSupportedContent.title}
              description={storedNoSupportedContent.description}
              primaryAction={{
                label: "Обновить с сервера",
                onClick: () => void handleUpdateSubscription(),
              }}
            >
              <p className="text-sm text-on-surface-variant">
                {storedNoSupportedContent.diagnosticsHint}
              </p>
              {(storedSkippedErrors.length > 0 || storedUnsupportedWarnings.length > 0) && (
                <UnsupportedReason
                  warnings={storedUnsupportedWarnings}
                  skipped_errors={storedSkippedErrors}
                  compact
                />
              )}
            </ContextEmptyPanel>
          )}

          {storedCapabilities && storedHasSupportedProfiles && (
            <div className="space-y-3 border-t border-outline-variant/20 pt-4">
              <header className="space-y-1">
                <h3 className="font-body-md text-body-md font-semibold text-on-surface">
                  Профили подписки
                </h3>
                <p className="font-code-sm text-code-sm text-on-surface-variant">
                  Поддерживаемых:{" "}
                  <strong className="text-on-surface">
                    {storedCapabilities.supported_profile_count ?? 0}
                  </strong>
                  {" · "}
                  Неподдерживаемых:{" "}
                  <strong className="text-on-surface">
                    {storedCapabilities.unsupported_profile_count ?? 0}
                  </strong>
                </p>
              </header>

              <ProfileSelector
                capabilities={storedCapabilities}
                selectedTag={selectedProfileTag}
                notice={profileSelectionNotice}
                busy={busy}
                compact
                onSelect={(tag) => void selectProfile(tag)}
              />
            </div>
          )}

          {persistedSubscription.source_kind === "body" && (
            <NeoPanel className="border-outline-variant/30 bg-surface-container-low p-3">
              <p className="text-xs text-on-surface-variant">
                Автообновление недоступно для источника «Тело». Измените содержимое ниже и нажмите
                «Сохранить», чтобы заменить конфигурацию вручную.
              </p>
            </NeoPanel>
          )}

          <div className="flex flex-wrap justify-end gap-2">
            {persistedSubscription.source_kind === "url" && (
              <NeoButton
                type="button"
                variant="secondary"
                size="sm"
                disabled={busy}
                data-focus-key="sub-update"
                onClick={() => void handleUpdateSubscription()}
              >
                <RefreshCw className="mr-1.5 size-4" />
                Обновить с сервера
              </NeoButton>
            )}
            <NeoButton
              type="button"
              variant="ghost"
              size="sm"
              disabled={busy}
              data-focus-key="sub-delete"
              className="text-error hover:bg-error/10 hover:text-error"
              onClick={() => setDeleteOpen(true)}
            >
              <Trash2 className="mr-1.5 size-4" />
              Удалить
            </NeoButton>
          </div>
        </NeoPanel>
      )}

      <NeoPanel ref={formRef} elevated className="flex min-w-0 flex-col gap-5 p-5 md:p-6">
        <NeoInputFrame
          label="Порт TUN-стека (маршрутизация)"
          type="number"
          min={1}
          max={65535}
          value={port}
          onChange={(e) => {
            const next = Number.parseInt(e.target.value, 10);
            handlePortChange(next);
          }}
          frameClassName={portError ? "border-error/50" : undefined}
        />
        {portError && (
          <p className="text-xs text-error">{portError}</p>
        )}

        <div className="space-y-2">
          <span className="font-label-caps text-label-caps uppercase tracking-widest text-on-surface-variant">
            Источник
          </span>
          <div className="flex flex-wrap gap-2" aria-label="Источник" role="group">
            <NeoButton
              type="button"
              aria-pressed={subscriptionSource === "url"}
              variant={subscriptionSource === "url" ? "primary" : "ghost"}
              size="sm"
              disabled={busy}
              data-focus-key="sub-source-url"
              onClick={() => handleSubscriptionSourceChange("url")}
            >
              URL
            </NeoButton>
            <NeoButton
              type="button"
              aria-pressed={subscriptionSource === "body"}
              variant={subscriptionSource === "body" ? "primary" : "ghost"}
              size="sm"
              disabled={busy}
              data-focus-key="sub-source-body"
              onClick={() => handleSubscriptionSourceChange("body")}
            >
              Тело
            </NeoButton>
          </div>
        </div>

        {subscriptionSource === "url" ? (
          <div ref={urlFieldRef}>
            <NeoInputFrame
              label="URL подписки"
              type="url"
              value={subscriptionUrl}
              onChange={(e) => handleSubscriptionUrlChange(e.target.value)}
              placeholder="https://example.com/subscription"
            />
          </div>
        ) : (
          <div className="space-y-1.5">
            <Label className="font-label-caps text-label-caps uppercase tracking-widest text-on-surface-variant">
              Тело подписки
            </Label>
            <div
              className={cn(
                "rounded-lg border border-outline-variant/30 bg-surface-container-low p-px",
                "focus-within:border-primary-fixed/50 focus-within:neo-connected-glow-reduced",
              )}
            >
              <Textarea
                rows={8}
                value={subscriptionBody}
                onChange={(e) => handleSubscriptionBodyChange(e.target.value)}
                placeholder="vless://… или base64-подписка"
                className="min-h-[160px] resize-y border-0 bg-surface-container font-code-sm text-code-sm shadow-none focus-visible:ring-1 focus-visible:ring-primary-fixed/50"
              />
            </div>
          </div>
        )}

        <div className="flex min-w-0 flex-col gap-2 sm:flex-row sm:flex-wrap">
          <NeoButton
            className="w-full sm:w-auto"
            disabled={busy}
            data-focus-key="sub-preview"
            onClick={() => void handlePreview()}
          >
            Предпросмотр
          </NeoButton>
          <NeoButton
            wrap
            className="w-full min-w-0 sm:w-auto"
            disabled={busy}
            variant="secondary"
            data-focus-key="sub-install"
            onClick={() => void handleInstall(pendingProfileTag)}
          >
            <ProfileInstallLabel profileName={pendingProfileName} />
          </NeoButton>
        </div>

        {preview && previewCapabilities && !hasStoredSubscription && !previewHasSupportedProfiles && (
          <ContextEmptyPanel
            title={previewNoSupportedContent.title}
            description={previewNoSupportedContent.description}
            primaryAction={{
              label: "Проверить подписку",
              onClick: () =>
                formRef.current?.scrollIntoView({ behavior: "smooth", block: "start" }),
            }}
            secondaryAction={{
              label: "Открыть мастер настройки",
              onClick: () => navigateTo("setup-wizard"),
            }}
          >
            <p className="text-sm text-on-surface-variant">
              {previewNoSupportedContent.diagnosticsHint}
            </p>
            {(previewSkippedErrors.length > 0 || previewUnsupportedWarnings.length > 0) && (
              <UnsupportedReason
                warnings={previewUnsupportedWarnings}
                skipped_errors={previewSkippedErrors}
                compact
              />
            )}
          </ContextEmptyPanel>
        )}

        {preview && previewCapabilities && !hasStoredSubscription && previewHasSupportedProfiles && (
          <NeoPanel elevated className="flex flex-col gap-4 p-4 md:p-5">
            <header className="space-y-1">
              <h3 className="font-display text-headline-lg-mobile text-on-surface">
                Профили подписки
              </h3>
              <p className="font-code-sm text-code-sm text-on-surface-variant">
                Поддерживаемых:{" "}
                <strong className="text-on-surface">
                  {previewCapabilities.supported_profile_count ?? 0}
                </strong>
                {" · "}
                Неподдерживаемых:{" "}
                <strong className="text-on-surface">
                  {previewCapabilities.unsupported_profile_count ?? 0}
                </strong>
              </p>
            </header>

            <ProfileSelector
              capabilities={previewCapabilities}
              selectedTag={pendingProfileTag}
              compact
              busy={busy}
              onSelect={setPendingProfileTag}
            />

            {(previewSkippedErrors.length > 0 || previewUnsupportedWarnings.length > 0) && (
              <UnsupportedReason
                warnings={previewUnsupportedWarnings}
                skipped_errors={previewSkippedErrors}
                compact
              />
            )}

            <p className="text-xs text-on-surface-variant">
              При сохранении будет записан выбранный поддерживаемый профиль
              {pendingProfile
                ? ` («${pendingProfile.display_name || pendingProfile.tag}»)`
                : ""}
              .
            </p>
          </NeoPanel>
        )}
      </NeoPanel>

      <NeoFab
        aria-label="Добавить подписку"
        onClick={() => {
          handleSubscriptionSourceChange("url");
          formRef.current?.scrollIntoView({ behavior: "smooth", block: "start" });
        }}
      >
        <Plus className="size-6" />
      </NeoFab>

      <Dialog open={deleteOpen} onOpenChange={setDeleteOpen}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>Удалить подписку?</DialogTitle>
          </DialogHeader>
          <p className="text-sm text-on-surface-variant">
            Сохранённая конфигурация будет удалена с устройства. VPN-подключение станет
            недоступно до установки новой подписки.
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
    </div>
  );
}
