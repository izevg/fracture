import { useEffect, useReducer, useState } from "react";

import { NeoBadge, NeoButton, NeoPanel } from "@/design-system/neo";
import { ICE_SIGNALING_LABEL } from "@/shared/constants";
import {
  completeVkLoginFromUrl,
  getVkAuthStatus,
  logoutVk,
  openExternalUrl,
  openVkAuthInBrowser,
  startVkLogin,
  testVkTurnCredentials,
} from "@/shared/ipc/tauri";
import type { FeatureVariant, TvPairingMode } from "@/types";

import {
  INITIAL_RELAY_AUTH_STATE,
  isRelayAuthBusy,
  reduceRelayAuth,
} from "./relayAuthReducer";

function errorMessage(error: unknown, fallback: string): string {
  if (typeof error === "string" && error.trim().length > 0) {
    return error;
  }
  if (error instanceof Error && error.message.trim().length > 0) {
    return error.message;
  }
  return fallback;
}

interface RelayAuthPanelProps {
  variant?: FeatureVariant;
  onStartTvPairing?: (mode: TvPairingMode) => void | Promise<void>;
}

export function RelayAuthPanel({ variant, onStartTvPairing }: RelayAuthPanelProps = {}) {
  const compact = variant !== undefined;
  const tv = variant === "tv";
  const actionSize = tv ? "min-h-12" : "min-h-11";
  const [state, dispatch] = useReducer(reduceRelayAuth, INITIAL_RELAY_AUTH_STATE);
  const [redirectUrl, setRedirectUrl] = useState("");

  useEffect(() => {
    let disposed = false;
    void getVkAuthStatus()
      .then((status) => {
        if (!disposed) dispatch({ type: "loaded", status });
      })
      .catch((error: unknown) => {
        console.warn("[fracture] relay auth auth status load failed", error);
        if (!disposed) {
          dispatch({
            type: "load_failed",
            message: errorMessage(error, "Не удалось получить статус авторизации"),
          });
        }
      });
    return () => {
      disposed = true;
    };
  }, []);

  const busy = isRelayAuthBusy(state);
  const Title = compact ? "h3" : "h2";
  const userId = state.status.user_id;
  const maskedId = userId ? ` · ID ••••${userId.length > 4 ? userId.slice(-4) : ""}` : "";

  const handleLogin = async () => {
    dispatch({ type: "login_start" });
    try {
      const status = await startVkLogin();
      setRedirectUrl("");
      dispatch({ type: "login_done", status });
    } catch (error: unknown) {
      console.warn("[fracture] relay auth login failed", error);
      dispatch({
        type: "login_failed",
        message: errorMessage(error, "Не удалось авторизоваться"),
      });
    }
  };

  const handleOpenBrowserFlow = async () => {
    dispatch({ type: "browser_flow_open" });
    try {
      const url = await openVkAuthInBrowser();
      // On Android, the command returns the URL so the WebView can launch the external browser.
      if (typeof window !== "undefined" && /android/i.test(navigator.userAgent)) {
        if (compact) await openExternalUrl(url);
        else window.open(url, "_blank", "noopener,noreferrer");
      }
    } catch (error: unknown) {
      console.warn("[fracture] relay auth open browser failed", error);
      dispatch({
        type: "login_failed",
        message: errorMessage(error, "Не удалось открыть браузер для авторизации"),
      });
    }
  };

  const handleSubmitBrowserUrl = async () => {
    dispatch({ type: "login_start" });
    try {
      const status = await completeVkLoginFromUrl(redirectUrl);
      setRedirectUrl("");
      dispatch({ type: "login_done", status });
    } catch (error: unknown) {
      console.warn("[fracture] relay auth browser login completion failed", error);
      dispatch({
        type: "login_failed",
        message: errorMessage(error, "Не удалось сохранить токен из ссылки"),
      });
    }
  };

  const handleLogout = async () => {
    dispatch({ type: "logout_start" });
    try {
      const status = await logoutVk();
      setRedirectUrl("");
      dispatch({ type: "logout_done", status });
    } catch (error: unknown) {
      console.warn("[fracture] relay auth logout failed", error);
      dispatch({
        type: "logout_failed",
        message: errorMessage(error, "Не удалось выйти из аккаунта"),
      });
    }
  };

  const handleTestChannel = async () => {
    dispatch({ type: "test_start" });
    try {
      const result = await testVkTurnCredentials();
      dispatch({ type: "test_done", result });
    } catch (error: unknown) {
      console.warn("[fracture] relay channel test failed", error);
      dispatch({
        type: "test_failed",
        message: errorMessage(error, "Не удалось проверить сигнальный канал"),
      });
    }
  };

  const handleTvPairing = async () => {
    if (!onStartTvPairing) return;
    dispatch({ type: "login_start" });
    try {
      await onStartTvPairing("vk_auth");
      dispatch({ type: "login_done", status: await getVkAuthStatus() });
    } catch (error: unknown) {
      console.warn("[fracture] relay auth tv pairing failed", error);
      dispatch({ type: "login_failed", message: "Не удалось начать авторизацию с телефона" });
    }
  };

  return (
    <NeoPanel elevated className="p-5 md:p-6">
      <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
        <Title className="font-display text-headline-lg-mobile text-on-surface">
          {ICE_SIGNALING_LABEL}
        </Title>
        <NeoBadge variant={state.status.connected ? "connected" : "default"}>
          {state.phase === "loading"
            ? "Проверка…"
            : state.status.connected
              ? `Авторизован${compact ? maskedId : ""}`
              : "Требуется вход"}
        </NeoBadge>
      </div>

      <p className="font-body-md text-body-md text-on-surface-variant">
        Использует авторизованный ICE-сигналинг для резервного маршрута.
      </p>

      {!compact && state.status.connected && state.status.user_id ? (
        <p className="mt-3 font-code-sm text-code-sm text-on-surface-variant">
          ID аккаунта: <span className="text-on-surface">{state.status.user_id}</span>
        </p>
      ) : null}

      <div className="mt-4 flex flex-wrap gap-3">
        {!state.status.connected ? tv ? (
          <NeoButton
            variant="primary"
            className={actionSize}
            disabled={busy || !onStartTvPairing}
            onClick={() => void handleTvPairing()}
          >
            {state.phase === "signing_in" ? "Ожидание входа…" : "Войти по QR с телефона"}
          </NeoButton>
        ) : (
          <>
            <NeoButton
              variant="primary"
              className={actionSize}
              disabled={busy}
              onClick={() => void handleLogin()}
            >
              {state.phase === "signing_in" ? "Ожидание входа…" : "Авторизоваться"}
            </NeoButton>
            <NeoButton
              variant="secondary"
              className={actionSize}
              disabled={busy}
              onClick={() => void handleOpenBrowserFlow()}
            >
              Через браузер
            </NeoButton>
          </>
        ) : (
          <>
            <NeoButton
              variant="secondary"
              className={actionSize}
              disabled={busy}
              onClick={() => void handleTestChannel()}
            >
              {state.phase === "testing" ? "Проверка канала…" : "Проверить канал"}
            </NeoButton>
            {!compact && (
              <>
                <NeoButton
                  variant="ghost"
                  className={actionSize}
                  disabled={busy}
                  onClick={() => void handleLogin()}
                >
                  {state.phase === "signing_in" ? "Ожидание входа…" : "Сменить аккаунт"}
                </NeoButton>
                <NeoButton
                  variant="ghost"
                  className={actionSize}
                  disabled={busy}
                  onClick={() => void handleOpenBrowserFlow()}
                >
                  Через браузер
                </NeoButton>
              </>
            )}
            <NeoButton
              variant="destructive"
              className={actionSize}
              disabled={busy}
              onClick={() => void handleLogout()}
            >
              {state.phase === "signing_out" ? "Выход…" : "Выйти"}
            </NeoButton>
          </>
        )}
      </div>

      {state.browserFlowOpen ? (
        <div className="mt-4 rounded-xl border border-outline-variant/25 bg-surface-container-low/60 p-4">
          <p className="text-sm text-on-surface-variant">
            1. Браузер использует существующий сеанс, если вы уже вошли.
            При необходимости авторизуйтесь.
            <br />
            2. После перехода на страницу с предупреждением скопируйте полный адрес из
            адресной строки и вставьте ниже.
          </p>
          <div className="mt-3 flex flex-col gap-2 sm:flex-row">
            <input
              type="password"
              autoComplete="off"
              spellCheck={false}
              aria-label="Адрес страницы после входа"
              placeholder="Вставьте полный адрес"
              value={redirectUrl}
              disabled={busy}
              onChange={(event) => setRedirectUrl(event.target.value)}
              className="neo-focus-ring min-h-11 flex-1 rounded-lg border border-outline-variant/30 bg-surface-container px-3 py-2 font-code-sm text-code-sm text-on-surface placeholder:text-on-surface-variant/60"
            />
            <NeoButton
              variant="primary"
              className={actionSize}
              disabled={busy || redirectUrl.trim().length === 0}
              onClick={() => void handleSubmitBrowserUrl()}
            >
              Сохранить вход
            </NeoButton>
            <NeoButton
              variant="ghost"
              className={actionSize}
              disabled={busy}
              onClick={() => {
                setRedirectUrl("");
                dispatch({ type: "browser_flow_close" });
              }}
            >
              Отмена
            </NeoButton>
          </div>
        </div>
      ) : null}

      {state.lastTest ? (
        <div
          role="status"
          className="mt-4 rounded-lg border border-primary/30 bg-primary/10 px-3 py-2 text-sm text-on-surface"
        >
          Готов · серверов:{" "}
          <span className="font-code-sm text-code-sm text-primary-fixed">
            {state.lastTest.server_count}
          </span>
          {state.lastTest.primary_address ? (
            <>
              {" · "}
              <span className="font-code-sm text-code-sm">
                {state.lastTest.primary_address}
              </span>
            </>
          ) : null}
        </div>
      ) : null}

      {state.error ? (
        <div
          role="alert"
          className="mt-4 rounded-lg border border-error/40 bg-error-container/10 px-3 py-2 text-sm text-error"
        >
          {state.error}
        </div>
      ) : null}
    </NeoPanel>
  );
}
