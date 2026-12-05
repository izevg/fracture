import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { RefreshCw, Wifi } from "lucide-react";

import { NeoButton, NeoPanel, TvQrCard } from "@/design-system/neo";
import { onTvPairingReceived, startTvPairing, stopTvPairing } from "@/shared/ipc/tauri";
import type { TvPairingMode, TvPairingReceivedPayload, TvPairingSession } from "@/types";

type PairingState =
  | { kind: "starting" | "unavailable" | "receiving" | "received" | "failed" }
  | { kind: "waiting"; session: TvPairingSession };

interface TvQrPairingPanelProps {
  mode: TvPairingMode;
  onReceive: (payload: TvPairingReceivedPayload) => Promise<boolean>;
  onComplete: () => void;
}

// The native pairing listener is a singleton. Finish cleanup before another view starts it.
let pairingQueue: Promise<void> = Promise.resolve();

function enqueuePairing(task: () => Promise<void>) {
  pairingQueue = pairingQueue.then(task, task);
}

export function TvQrPairingPanel({ mode, onReceive, onComplete }: TvQrPairingPanelProps) {
  const [revision, setRevision] = useState(0);
  const [state, setState] = useState<PairingState>({ kind: "starting" });
  const [now, setNow] = useState(Date.now);
  const restoreRetryFocus = useRef(false);
  const retryAction = useRef<HTMLDivElement>(null);
  const callbacks = useRef({ onReceive, onComplete });
  callbacks.current = { onReceive, onComplete };

  useEffect(() => {
    let disposed = false;
    let started = false;
    let receiving = false;
    let expiresAt = 0;
    let unlisten: (() => void) | undefined;
    let completion: number | undefined;

    async function receive(payload: TvPairingReceivedPayload) {
      if (disposed || receiving || Date.now() >= expiresAt || payload.mode !== mode) return;
      if (mode === "vk_auth" ? payload.payload_kind !== "vk_token" : payload.payload_kind === "vk_token") return;
      receiving = true;
      setState({ kind: "receiving" });
      try {
        const ok = await callbacks.current.onReceive(payload);
        if (disposed) return;
        setState({ kind: ok ? "received" : "failed" });
        if (ok) completion = window.setTimeout(() => callbacks.current.onComplete(), 650);
      } catch {
        // IPC errors may contain the received URL or credentials.
        console.warn("[fracture] TV pairing payload could not be saved");
        if (!disposed) setState({ kind: "failed" });
      }
    }

    enqueuePairing(async () => {
      if (disposed) return;
      try {
        unlisten = await onTvPairingReceived((payload) => void receive(payload));
        if (disposed) return;
        started = true;
        const session = await startTvPairing(mode);
        if (disposed) return;
        if (!session.lan_ip || session.lan_ip === "127.0.0.1" || !session.pair_url) {
          setState({ kind: "unavailable" });
          return;
        }
        expiresAt = session.expires_at_unix * 1000;
        setState({ kind: "waiting", session });
      } catch (error) {
        console.warn("[fracture] TV pairing session could not start", error);
        if (!disposed) setState({ kind: "unavailable" });
      }
    });

    const ticking = window.setInterval(() => setNow(Date.now()), 1000);
    return () => {
      disposed = true;
      window.clearInterval(ticking);
      window.clearTimeout(completion);
      enqueuePairing(async () => {
        try {
          unlisten?.();
        } finally {
          if (started) await stopTvPairing().catch((error: unknown) => {
            console.warn("[fracture] TV pairing session could not stop", error);
          });
        }
      });
    };
  }, [mode, revision]);

  const seconds = state.kind === "waiting"
    ? Math.max(0, Math.ceil((state.session.expires_at_unix * 1000 - now) / 1000))
    : 0;
  const waiting = state.kind === "waiting" && seconds > 0;
  const canRetry = state.kind === "waiting" || state.kind === "unavailable" || state.kind === "failed";
  useLayoutEffect(() => {
    if (restoreRetryFocus.current && retryAction.current) {
      retryAction.current.querySelector("button")?.focus();
      restoreRetryFocus.current = false;
    }
  }, [canRetry]);
  const title = mode === "subscription" ? "Отсканируйте с телефона" : "Вход по QR с телефона";
  const status = {
    starting: "Готовим код сопряжения…",
    unavailable: "Локальный адрес недоступен. Подключите телевизор к Wi-Fi и повторите попытку.",
    receiving: "Данные получены. Сохраняем…",
    received: mode === "subscription" ? "Подписка сохранена" : "Авторизация сохранена",
    failed: "Не удалось сохранить данные. Обновите код и отправьте их снова.",
    waiting: waiting ? "Ожидаем передачу с телефона…" : "Срок действия кода истёк.",
  }[state.kind];

  return (
    <NeoPanel className="grid content-start gap-4 p-5" aria-label={title}>
      <h2 className="font-display text-headline-lg-mobile">{title}</h2>
      <p className="flex items-start gap-2 text-sm text-on-surface-variant">
        <Wifi className="size-5 shrink-0 text-tertiary-fixed" aria-hidden />
        Телефон и телевизор должны быть в одной Wi-Fi сети — интернет не требуется.
      </p>
      {state.kind === "waiting" && waiting && (
        <>
          <TvQrCard
            url={state.session.pair_url}
            code={state.session.pairing_code}
            className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-2 p-4 text-start [&>div]:self-end [&>p]:self-start [&>svg]:row-span-2 [&>svg]:w-44"
            status={status}
          />
          <p className="break-all font-code-sm text-sm text-tertiary-fixed">
            http://{state.session.lan_ip.includes(":") ? `[${state.session.lan_ip}]` : state.session.lan_ip}:{state.session.port}
          </p>
          <p className="text-sm text-on-surface-variant">Код действует ещё {seconds} сек.</p>
        </>
      )}
      {!waiting && <p role="status" className="text-sm text-primary-fixed">{status}</p>}
      {canRetry && (
        <div ref={retryAction} className="justify-self-start">
          <NeoButton variant="secondary" className="min-h-14" onClick={() => {
            restoreRetryFocus.current = true;
            setNow(Date.now());
            setState({ kind: "starting" });
            setRevision((previous) => previous + 1);
          }}>
            <RefreshCw className="size-4" aria-hidden />
            {state.kind === "unavailable" ? "Повторить" : "Обновить код"}
          </NeoButton>
        </div>
      )}
    </NeoPanel>
  );
}
