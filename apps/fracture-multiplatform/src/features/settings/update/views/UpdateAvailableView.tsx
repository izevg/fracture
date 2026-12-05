import { useEffect, useId, useMemo, useReducer, useRef, useState } from "react";
import { ArrowRight, Download } from "lucide-react";

import { NeoBadge, NeoButton, NeoPanel, NeoProgressBar } from "@/design-system/neo";
import { installDesktopUpdate, onUpdateProgress, openDesktopReleases } from "@/shared/ipc/tauri";
import { cn } from "@/shared/ui/utils";
import type { DesktopUpdate, FeatureVariant, UpdateProgressEvent } from "@/types";

import { parseChangelog, WhatsNewView } from "../changelog";
import { ReleaseNotes } from "../ReleaseNotes";
import { updateErrorCopy } from "./updateErrorCopy";

type UpdateOffer = Extract<DesktopUpdate, { status: "available" }>;

export interface UpdateAvailableViewProps {
  variant: FeatureVariant;
  offer: UpdateOffer;
  installedVersion: string;
  releaseDate?: string | null;
  onRemindLater: () => void;
  onSkipVersion: (version: string) => void;
  onInstalled?: () => void;
  isAndroid?: boolean;
}

type InstallState =
  | { kind: "idle" }
  | { kind: "installing"; progress: UpdateProgressEvent | null }
  | { kind: "done" }
  | { kind: "error"; message: string };

type InstallAction = InstallState | { kind: "progress"; progress: UpdateProgressEvent };

function reduceInstall(state: InstallState, action: InstallAction): InstallState {
  if (action.kind !== "progress") return action;
  return state.kind === "installing" ? { ...state, progress: action.progress } : state;
}

const phaseLabel = {
  downloading: "Загрузка пакета…",
  verifying: "Проверка подписи…",
  installing: "Установка обновления…",
} satisfies Record<UpdateProgressEvent["phase"], string>;

function progressPercent(progress: UpdateProgressEvent | null): number | null {
  if (!progress) return null;
  const { percent, total_bytes, downloaded_bytes } = progress;
  const ratio = percent ?? (total_bytes && total_bytes > 0 ? downloaded_bytes / total_bytes * 100 : null);
  if (ratio === null || !Number.isFinite(ratio)) return null;
  return Math.min(100, Math.max(0, Math.round(ratio)));
}

const RELEASE_SIZE = new Intl.NumberFormat("ru-RU", { minimumFractionDigits: 1, maximumFractionDigits: 1 });
const withVersionPrefix = (value: string) => `v${value.replace(/^v/i, "")}`;

export function UpdateAvailableView(props: UpdateAvailableViewProps) {
  return <UpdateOfferContent key={props.offer.version} {...props} />;
}

function UpdateOfferContent({
  variant, offer, installedVersion, releaseDate, onRemindLater, onSkipVersion, onInstalled,
  isAndroid = variant === "mobile" || variant === "tv" || offer.installer_source === "sideload",
}: UpdateAvailableViewProps) {
  const headingId = useId();
  const [showNotes, setShowNotes] = useState(false);
  const [install, dispatch] = useReducer(reduceInstall, { kind: "idle" });
  const busy = useRef(false);
  const mounted = useRef(false);
  const progressCleanup = useRef<(() => void) | null>(null);

  function stopWatchingProgress() {
    progressCleanup.current?.();
    progressCleanup.current = null;
  }

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      stopWatchingProgress();
    };
  }, []);
  const highlights = useMemo(() => parseChangelog(offer.notes).flatMap((section) => section.items).slice(0, 3), [offer.notes]);
  const wide = variant === "desktop" || variant === "tablet";
  const playStore = offer.installer_source === "play_store";
  const inAppInstall = !playStore && offer.can_install;
  const working = install.kind === "installing";
  const progress = install.kind === "installing" ? install.progress : null;
  const percent = progressPercent(progress);
  const actionLabel = playStore
    ? "Открыть Google Play"
    : offer.can_install ? "Установить и перезапустить" : "Релизы на GitHub";

  async function runPrimaryAction() {
    if (busy.current) return;
    busy.current = true;
    dispatch({ kind: "installing", progress: null });
    try {
      if (inAppInstall) {
        try {
          const unlisten = await onUpdateProgress((event) => {
            if (mounted.current) dispatch({ kind: "progress", progress: event });
          });
          if (!mounted.current) {
            unlisten();
            return;
          }
          progressCleanup.current = unlisten;
        } catch (error) {
          console.warn("[fracture] update progress listener failed", error);
          if (!mounted.current) return;
        }
      }
      if (playStore || offer.can_install) await installDesktopUpdate(offer.version);
      else await openDesktopReleases();
      if (mounted.current) {
        dispatch({ kind: inAppInstall ? "done" : "idle" });
        if (inAppInstall) onInstalled?.();
      }
    } catch (error) {
      console.warn("[fracture] update action failed", error);
      if (mounted.current) dispatch({ kind: "error", message: updateErrorCopy(error, isAndroid) });
    } finally {
      stopWatchingProgress();
      busy.current = false;
    }
  }

  if (showNotes) {
    return (
      <WhatsNewView
        variant={variant}
        version={offer.version}
        notes={offer.notes}
        releaseDate={releaseDate}
        buildNumber={offer.build_number}
        xrayVersion={offer.xray_version}
        installed={false}
        onContinue={() => setShowNotes(false)}
      />
    );
  }

  return (
    <NeoPanel
      role="region"
      aria-labelledby={headingId}
      elevated
      className={cn("mx-auto grid w-full max-w-[680px] gap-5 p-4", wide && "p-6", variant === "tv" && "max-w-[850px] p-7")}
    >
      <header className="flex items-start gap-4">
        <span className="grid size-12 shrink-0 place-items-center rounded-xl border border-primary-fixed/30 bg-primary-fixed/10 text-primary-fixed">
          <Download aria-hidden className="size-6" />
        </span>
        <div className="grid gap-2">
          <NeoBadge variant="connected" className="w-fit normal-case">
            Stable{offer.download_size_bytes != null ? ` · ${RELEASE_SIZE.format(offer.download_size_bytes / 1_000_000)} МБ` : ""}
          </NeoBadge>
          <h2 id={headingId} className="font-display text-headline-lg-mobile text-on-surface">
            Доступно обновление Fracture {withVersionPrefix(offer.version)}
          </h2>
        </div>
      </header>
      <table aria-label="Версии Fracture" className="w-full border-separate border-spacing-0 overflow-hidden rounded-lg border border-outline-variant/30 bg-surface-container-low text-sm">
        <tbody>
          <tr>
            <th scope="row" className="p-3 text-start font-normal text-on-surface-variant">Установлена</th>
            <td className="p-3 text-end font-mono tabular-nums text-on-surface">{withVersionPrefix(installedVersion)}</td>
          </tr>
          <tr>
            <th scope="row" className="border-t border-outline-variant/30 p-3 text-start font-normal text-on-surface-variant">Новая версия</th>
            <td className="border-t border-outline-variant/30 p-3 text-end font-mono tabular-nums text-primary-fixed">{withVersionPrefix(offer.version)}</td>
          </tr>
        </tbody>
      </table>

      {highlights.length > 0 && (
        <div className="grid gap-2 rounded-lg border border-outline-variant/30 bg-surface-container-low p-4">
          <h3 className="font-display font-semibold text-on-surface">Главное в релизе</h3>
          <ReleaseNotes notes={highlights.map((item) => `- ${item}`).join("\n")} />
          <NeoButton type="button" variant="ghost" disabled={working} className="min-h-11 w-fit text-tertiary-fixed" onClick={() => setShowNotes(true)}>
            Полный список <ArrowRight aria-hidden className="size-4" />
          </NeoButton>
        </div>
      )}

      {working && inAppInstall && (
        <div className="grid gap-2">
          <div role="status" className="flex justify-between gap-3 text-sm text-tertiary-fixed">
            <span>{phaseLabel[progress?.phase ?? (offer.staged ? "installing" : "downloading")]}</span>
            {percent !== null && <span className="font-mono tabular-nums">{percent}%</span>}
          </div>
          {percent === null ? (
            <progress aria-label="Ход обновления" className="h-2 w-full accent-primary-fixed" />
          ) : (
            <NeoProgressBar aria-label="Ход обновления" value={percent} />
          )}
        </div>
      )}
      {install.kind === "error" && <p role="alert" className="text-sm text-error">{install.message}</p>}
      {install.kind === "done" && <p role="status" className="text-sm text-primary-fixed">Обновление передано установщику.</p>}

      <footer className={cn("flex flex-wrap items-center gap-2", variant === "mobile" && "flex-col items-stretch")}>
        <NeoButton type="button" wrap className={variant === "tv" ? "min-h-12" : "min-h-11"} disabled={working || install.kind === "done"} onClick={() => void runPrimaryAction()}>
          {actionLabel}
        </NeoButton>
        <NeoButton type="button" variant="secondary" className={variant === "tv" ? "min-h-12" : "min-h-11"} disabled={working} onClick={onRemindLater}>
          Напомнить позже
        </NeoButton>
        {wide && <NeoButton type="button" variant="ghost" className="min-h-11" disabled={working} onClick={() => onSkipVersion(offer.version)}>Пропустить эту версию</NeoButton>}
      </footer>
    </NeoPanel>
  );
}
