import { useState } from "react";
import { Clipboard, Link2 } from "lucide-react";
import { NeoBadge, NeoButton, NeoInputFrame, NeoPanel } from "@/design-system/neo";
import { ProfileSelector, UnsupportedReason } from "@/features/profile";
import type { UseMobileAppReturn } from "@/platforms/mobile/useMobileApp";

interface SubscriptionImportFormProps {
  app: UseMobileAppReturn;
  wizard?: boolean;
  onInstalled?: () => void;
}

export function SubscriptionImportForm({ app, wizard, onInstalled }: SubscriptionImportFormProps) {
  const [preferredProfile, setPreferredProfile] = useState<string | null>(null);
  const [clipboardError, setClipboardError] = useState(false);
  const body = app.subscriptionSource === "body";

  async function paste() {
    setClipboardError(false);
    try {
      const content = await navigator.clipboard.readText();
      if (body) app.handleSubscriptionBodyChange(content);
      else app.handleSubscriptionUrlChange(content);
    } catch (error) {
      console.warn("[fracture] subscription clipboard unavailable", error);
      setClipboardError(true);
    }
  }

  return (
    <NeoPanel className="grid gap-4 p-5">
      <header className="grid gap-2">
        <Link2 className="size-6 text-primary-fixed" aria-hidden />
        <h2 className="font-display text-lg">{wizard ? "Подключите подписку" : "Добавить подписку"}</h2>
        <p className="text-sm text-on-surface-variant">Вставьте ссылку или конфигурацию от вашего провайдера.</p>
      </header>
      <form className="grid gap-3" onSubmit={(event) => {
        event.preventDefault();
        void app.handleInstall(preferredProfile).then((installed) => {
          if (installed) onInstalled?.();
        });
      }}>
        {body ? (
          <label className="grid gap-2 text-sm">
            Текст подписки
            <textarea
              className="neo-focus-ring min-h-24 w-full rounded-lg border border-outline-variant bg-surface-container-lowest p-3 font-mono"
              value={app.subscriptionBody}
              onChange={(event) => app.handleSubscriptionBodyChange(event.currentTarget.value)}
              spellCheck={false}
              required
            />
          </label>
        ) : (
          <NeoInputFrame
            type="url"
            label="URL подписки"
            placeholder="https://…"
            value={app.subscriptionUrl}
            autoCapitalize="none"
            spellCheck={false}
            onChange={(event) => app.handleSubscriptionUrlChange(event.currentTarget.value)}
            required
          />
        )}
        <div className="flex flex-wrap gap-2">
          <NeoButton type="button" variant="secondary" onClick={() => void paste()}>
            <Clipboard className="size-4" aria-hidden /> Вставить
          </NeoButton>
          <NeoButton type="button" variant="ghost" onClick={() => app.handleSubscriptionSourceChange(body ? "url" : "body")}>
            {body ? "Вставить ссылку" : "Вставить конфигурацию текстом"}
          </NeoButton>
        </div>
        {clipboardError && <p role="alert" className="text-sm text-error">Буфер обмена недоступен. Вставьте данные вручную.</p>}
        {!wizard && (
          <NeoInputFrame
            label="Локальный порт"
            type="number"
            value={Number.isFinite(app.port) ? app.port : ""}
            onChange={(event) => app.handlePortChange(event.currentTarget.valueAsNumber)}
          />
        )}
        {app.portError && <p role="alert" className="text-sm text-error">{app.portError}</p>}
        {app.preview && (
          <div className="grid gap-2">
            <NeoBadge variant="meta">Найдено серверов: {app.preview.profile_count}</NeoBadge>
            <ProfileSelector
              capabilities={app.preview.capabilities ?? null}
              selectedTag={preferredProfile ?? app.preview.selected_profile_tag ?? null}
              onSelect={setPreferredProfile}
              busy={app.busy}
            />
            {app.preview.skipped_errors.length > 0 && <UnsupportedReason skipped_errors={app.preview.skipped_errors} compact />}
          </div>
        )}
        <div className="flex flex-wrap gap-2">
          <NeoButton type="submit" disabled={app.busy}>{wizard ? "Продолжить" : "Сохранить"}</NeoButton>
          <NeoButton type="button" variant="secondary" disabled={app.busy} onClick={() => {
            setPreferredProfile(null);
            void app.handlePreview();
          }}>Проверить подписку</NeoButton>
        </div>
      </form>
    </NeoPanel>
  );
}
