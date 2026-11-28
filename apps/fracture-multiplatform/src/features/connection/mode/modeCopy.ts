import type { ConnectionMode } from "@/types";

export const CONNECTION_MODE_LABEL: Record<ConnectionMode, string> = {
  proxy: "Прокси",
  tunnel: "Туннель",
};

export const CONNECTION_MODE_HINT: Record<ConnectionMode, string> = {
  proxy:
    "Прокси: через Fracture идут приложения, которые учитывают системный прокси.",
  tunnel:
    "Туннель: весь трафик устройства, включая приложения, игнорирующие прокси (snap/flatpak, игры).",
};

/** Why a mode is unavailable on this platform (helper text + tooltip). */
export const CONNECTION_MODE_UNSUPPORTED: Record<ConnectionMode, string> = {
  proxy: "Системный прокси на Linux не поддерживается - используйте туннель",
  tunnel: "Туннель недоступен на этой платформе - используйте прокси",
};
