import type { IpcErrorKind } from "@/types/generated/IpcErrorKind";
import type { ProxyError } from "@/types/generated/ProxyError";

/**
 * Wire kinds the UI recognises. Widened to `string` so kinds the service emits before the
 * generated union is regenerated (`egress_unreachable`, contract N1) still parse by kind.
 */
const IPC_ERROR_KINDS: readonly string[] = [
  "unauthorized",
  "invalid_input",
  "not_found",
  "unsupported",
  "service_busy",
  "os_adapter",
  "engine",
  "subscription",
  "io",
  "connect_probe_exhausted",
  "connect_probe_unavailable",
  "egress_unreachable",
  "stale_xray_config",
  "internal",
];

export const IPC_ERROR_COPY: Record<IpcErrorKind, string> = {
  unauthorized: "Нет доступа к службе Fracture",
  invalid_input: "Некорректные данные запроса",
  not_found: "Профиль или подписка не найдены",
  unsupported: "Операция не поддерживается на этой платформе",
  service_busy: "Служба занята, повторите через секунду",
  os_adapter: "Не удалось изменить системные настройки сети",
  engine: "Ошибка движка Xray",
  subscription: "Не удалось обработать подписку",
  io: "Ошибка чтения или записи",
  connect_probe_exhausted: "Не удалось подобрать рабочий способ подключения",
  connect_probe_unavailable: "Проверка способа подключения недоступна",
  egress_unreachable: "Нет выхода в сеть через прокси",
  stale_xray_config: "Сохранённая конфигурация устарела, обновите подписку",
  internal: "Внутренняя ошибка службы",
};

/** Copy for kinds not (yet) in the generated `IpcErrorKind` union; looked up by kind only. */
export const IPC_EXTRA_KIND_COPY: Readonly<Record<string, string>> = {
  egress_unreachable:
    "Сервер недоступен: соединение не прошло проверку, системный прокси не включён",
};

export const IPC_CODE_COPY: Record<string, string> = {
  "subscription.source_change_requires_install":
    "Источник подписки меняется только установкой подписки",
};

function isIpcErrorKind(value: unknown): value is IpcErrorKind {
  return (
    typeof value === "string" &&
    IPC_ERROR_KINDS.includes(value)
  );
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return value != null && typeof value === "object";
}

export function parseIpcErrorKind(err: unknown): IpcErrorKind | null {
  const candidates = [err];
  if (err instanceof Error) {
    candidates.push(err.message);
  }
  for (const candidate of candidates) {
    const fromObject = kindFromObject(candidate);
    if (fromObject) {
      return fromObject;
    }
    if (typeof candidate === "string") {
      const trimmed = candidate.trim();
      if (isIpcErrorKind(trimmed)) {
        return trimmed;
      }
      if (trimmed.startsWith("{") || trimmed.startsWith("[")) {
        try {
          const parsed: unknown = JSON.parse(trimmed);
          const fromJson = kindFromObject(parsed);
          if (fromJson) {
            return fromJson;
          }
        } catch {
          // Not a JSON IPC frame — fall through to raw string toast.
        }
      }
    }
  }
  return null;
}

function kindFromObject(value: unknown): IpcErrorKind | null {
  if (!isRecord(value)) {
    return null;
  }
  if (isIpcErrorKind(value.kind)) {
    return value.kind;
  }
  if (isRecord(value.error) && isIpcErrorKind(value.error.kind)) {
    return value.error.kind;
  }
  return null;
}

function isProxyError(value: unknown): value is ProxyError {
  return (
    isRecord(value) &&
    isIpcErrorKind(value.kind) &&
    typeof value.code === "string" &&
    typeof value.user_message === "string"
  );
}

function proxyErrorFromUnknown(err: unknown): ProxyError | null {
  if (isProxyError(err)) {
    return err;
  }
  if (isRecord(err) && isProxyError(err.error)) {
    return err.error;
  }
  const text = err instanceof Error ? err.message : typeof err === "string" ? err : null;
  const trimmed = text?.trim();
  if (trimmed?.startsWith("{")) {
    try {
      const parsed: unknown = JSON.parse(trimmed);
      if (parsed !== err) {
        return proxyErrorFromUnknown(parsed);
      }
    } catch {
      // Plain text message — handled by caller.
    }
  }
  return null;
}

export function ipcErrorCopy(err: unknown): string {
  const proxy = proxyErrorFromUnknown(err);
  const codeCopy =
    proxy && Object.hasOwn(IPC_CODE_COPY, proxy.code)
      ? IPC_CODE_COPY[proxy.code]
      : undefined;
  if (codeCopy) {
    return codeCopy;
  }
  const userMessage = proxy?.user_message.trim();
  if (userMessage) {
    return userMessage;
  }
  const kind: string | null = parseIpcErrorKind(err);
  if (kind) {
    return Object.hasOwn(IPC_ERROR_COPY, kind)
      ? IPC_ERROR_COPY[kind as IpcErrorKind]
      : (IPC_EXTRA_KIND_COPY[kind] ?? IPC_ERROR_COPY.internal);
  }
  if (err instanceof Error && err.message.trim()) {
    return err.message;
  }
  const text = String(err ?? "").trim();
  if (text && text !== "undefined" && text !== "[object Object]") {
    return text;
  }
  return IPC_ERROR_COPY.internal;
}
