import { useEffect, useReducer, useState } from "react";

import { NeoButton, NeoPanel, NeoSwitch } from "@/design-system/neo";
import {
  checkDesktopUpdate,
  getAutomaticUpdateChecks,
  installDesktopUpdate,
  openDesktopReleases,
  setAutomaticUpdateChecks,
} from "@/shared/ipc/tauri";
import type { DesktopUpdate, DesktopUpdateError } from "@/types";

import { ReleaseNotes } from "./ReleaseNotes";

type Offer = Extract<DesktopUpdate, { status: "available" }>;
type State =
  | { status: "idle" | "checking" }
  | { status: "result"; result: DesktopUpdate }
  | { status: "installing"; offer: Offer }
  | { status: "installed" }
  | { status: "error"; error: DesktopUpdateError; offer?: Offer };

type Event =
  | { type: "check" }
  | { type: "result"; result: DesktopUpdate }
  | { type: "install"; offer: Offer }
  | { type: "installed" }
  | { type: "error"; error: DesktopUpdateError };

const errorMessage = {
  busy: "Другая операция обновления ещё выполняется.",
  preferences: "Не удалось сохранить настройки обновления.",
  network: "Не удалось получить релиз с GitHub. Попробуйте ещё раз.",
  invalid_release: "В релизе GitHub указаны некорректные данные.",
  invalid_signature: "Подпись списка файлов релиза не прошла проверку.",
  invalid_asset: "Файл обновления не прошёл проверку.",
  release_changed: "Версия или способ установки изменились. Проверьте обновления ещё раз.",
  disconnect_first: "Пакет проверен. Отключите Fracture, оставив его сервис запущенным, и повторите установку.",
  disconnect_failed: "Не удалось отключить Fracture. Отключите соединение и повторите установку.",
  permission_required: "Разрешите Fracture устанавливать приложения из этого источника в настройках Android, затем повторите установку.",
  service_update_required: "Сначала установите системный сервис этой версии из DEB или RPM, затем обновите AppImage.",
  install_failed: "Не удалось установить обновление. Проверьте разрешения и попробуйте ещё раз.",
} satisfies Record<DesktopUpdateError, string>;

const stagedAfterError: Partial<Record<DesktopUpdateError, boolean>> = {
  disconnect_first: true,
  disconnect_failed: true,
  permission_required: true,
  service_update_required: true,
  invalid_asset: false,
};

function reduce(state: State, event: Event): State {
  switch (event.type) {
    case "check":
      return { status: "checking" };
    case "result":
      return { status: "result", result: event.result };
    case "install":
      return { status: "installing", offer: event.offer };
    case "installed":
      return { status: "installed" };
    case "error":
      return {
        status: "error",
        error: event.error,
        offer: state.status === "installing" ? {
          ...state.offer,
          staged: stagedAfterError[event.error] ?? state.offer.staged,
        } : undefined,
      };
  }
}

function isUpdateError(error: unknown): error is DesktopUpdateError {
  return typeof error === "string" && Object.hasOwn(errorMessage, error);
}

export function UpdatePanel({
  automaticOffer = null,
  isAndroid = false,
}: {
  automaticOffer?: Offer | null;
  isAndroid?: boolean;
}) {
  const [state, send] = useReducer(reduce, { status: "idle" });
  const [automaticChecks, setAutomaticChecks] = useState<boolean | null>(null);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    let disposed = false;
    void getAutomaticUpdateChecks().then((enabled) => {
      if (!disposed) setAutomaticChecks(enabled);
    }).catch((error: unknown) => {
      console.warn("[fracture] desktop updater preferences unavailable", error);
      if (!disposed) send({ type: "error", error: "preferences" });
    });
    return () => { disposed = true; };
  }, []);

  const result = state.status === "result" ? state.result : null;
  const offer = result?.status === "available" ? result
    : state.status === "installing" || state.status === "error" ? state.offer
      : state.status === "idle" ? automaticOffer : null;
  const busy = state.status === "checking" || state.status === "installing";
  const canInstall = offer?.can_install
    && (state.status !== "error" || state.error !== "release_changed");

  async function check() {
    send({ type: "check" });
    try {
      send({ type: "result", result: await checkDesktopUpdate() });
    } catch (error) {
      console.warn("[fracture] desktop update check failed", error);
      send({ type: "error", error: isUpdateError(error) ? error : "network" });
    }
  }

  async function install(update: Offer) {
    send({ type: "install", offer: update });
    try {
      await installDesktopUpdate(update.version);
      send({ type: "installed" });
    } catch (error) {
      console.warn("[fracture] desktop update installation failed", error);
      send({ type: "error", error: isUpdateError(error) ? error : "install_failed" });
    }
  }

  async function changeAutomaticChecks(enabled: boolean) {
    setSaving(true);
    try {
      await setAutomaticUpdateChecks(enabled);
      setAutomaticChecks(enabled);
    } catch (error) {
      console.warn("[fracture] cannot save automatic update checks", error);
      send({ type: "error", error: "preferences" });
    } finally {
      setSaving(false);
    }
  }

  async function openReleases() {
    try {
      await openDesktopReleases();
    } catch (error) {
      console.warn("[fracture] opening GitHub Releases failed", error);
      send({ type: "error", error: "network" });
    }
  }

  return (
    <NeoPanel className="p-4 md:p-6">
      <h2 className="mb-3 font-display text-headline-lg-mobile text-on-surface">
        Обновления
      </h2>
      <div className="mb-3 flex items-center justify-between gap-3">
        <p className="text-sm text-on-surface-variant">Автоматически проверять обновления на GitHub</p>
        <NeoSwitch
          aria-label="Автоматически проверять обновления на GitHub"
          checked={automaticChecks ?? false}
          disabled={automaticChecks === null || saving}
          className="min-h-11"
          onCheckedChange={(enabled) => void changeAutomaticChecks(enabled)}
        />
      </div>
      <div className="flex flex-wrap gap-2">
        <NeoButton variant="secondary" className="min-h-11" disabled={busy} onClick={() => void check()}>
          Проверить обновления
        </NeoButton>
        {offer && canInstall ? (
          <NeoButton className="min-h-11" disabled={busy} onClick={() => void install(offer)}>
            {offer.staged ? "Установить и перезапустить" : "Скачать и установить"}
          </NeoButton>
        ) : null}
        <NeoButton variant="secondary" className="min-h-11" disabled={busy} onClick={() => void openReleases()}>
          Релизы на GitHub
        </NeoButton>
      </div>
      <div role="status" className="mt-3 space-y-2 text-sm text-on-surface-variant">
        {state.status === "checking" ? <p>Проверяем релизы GitHub…</p> : null}
        {result?.status === "up_to_date" ? <p>Установлена актуальная версия.</p> : null}
        {result?.status === "unavailable" ? <p>Публичных стабильных релизов пока нет.</p> : null}
        {state.status === "installing" ? (
          <p>{state.offer.staged ? "Передаём обновление установщику…" : "Скачиваем и проверяем обновление…"}</p>
        ) : null}
        {state.status === "installed" ? <p>Обновление передано установщику.</p> : null}
        {state.status === "error" ? <p>{errorMessage[state.error]}</p> : null}
      </div>
      {offer ? (
        <div className="mt-3 space-y-2">
          <h3 className="font-display text-on-surface">{`Доступна версия ${offer.version}`}</h3>
          {!offer.can_install ? (
            <p className="text-sm text-on-surface-variant">
              Для этой установки загрузите пакет на GitHub.
            </p>
          ) : null}
          {canInstall && offer.staged ? (
            <p className="text-sm text-on-surface-variant">Пакет скачан и проверен.</p>
          ) : null}
          {isAndroid && canInstall ? (
            <p className="text-sm text-on-surface-variant">Подтвердите установку в системном окне Android.</p>
          ) : null}
          {offer.notes ? (
            <details>
              <summary className="neo-focus-ring min-h-11 cursor-pointer py-3 text-on-surface">
                Что изменилось
              </summary>
              <ReleaseNotes notes={offer.notes} />
            </details>
          ) : null}
        </div>
      ) : null}
    </NeoPanel>
  );
}
