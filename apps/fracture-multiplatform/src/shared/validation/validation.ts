import type { RuleKind, SubscriptionProgressPhase, TunnelSettings } from "@/types";

function isValidIpv4(value: string): boolean {
  const parts = value.split(".");
  if (parts.length !== 4) return false;
  return parts.every((part) => {
    if (!/^\d{1,3}$/.test(part)) return false;
    const n = Number(part);
    return n >= 0 && n <= 255 && String(n) === String(Number(part));
  });
}

function isValidIpv6(value: string): boolean {
  // Mirrors Rust `Ipv6Addr::from_str`: 8 hextets, one optional "::", optional trailing dotted IPv4.
  if (!value.includes(":") || !/^[0-9A-Fa-f:.]+$/.test(value)) return false;
  const halves = value.split("::");
  if (halves.length > 2) return false;
  const parse = (part: string, allowV4: boolean): number | null => {
    if (part === "") return 0;
    const groups = part.split(":");
    let count = 0;
    for (let i = 0; i < groups.length; i += 1) {
      const g = groups[i];
      if (allowV4 && i === groups.length - 1 && g.includes(".")) {
        if (!isValidIpv4(g)) return null;
        count += 2;
      } else if (/^[0-9A-Fa-f]{1,4}$/.test(g)) {
        count += 1;
      } else {
        return null;
      }
    }
    return count;
  };
  if (halves.length === 1) return parse(halves[0], true) === 8;
  const head = parse(halves[0], false);
  const tail = parse(halves[1], true);
  return head !== null && tail !== null && head + tail <= 7;
}

function isValidIp(value: string): boolean {
  return isValidIpv4(value) || isValidIpv6(value);
}

/** True for a valid IPv4 dotted-quad or IPv6 literal (no prefix). */
export function isIpLiteral(value: string): boolean {
  return isValidIp(value);
}

/** Mirrors Rust `infer_rule_kind` (mobile.rs): '/' -> cidr; IP literal -> ip; else domain. */
export function inferRuleKind(raw: string): RuleKind {
  const value = raw.trim();
  if (value.includes("/")) return "cidr";
  if (isIpLiteral(value)) return "ip";
  return "domain";
}

export function validateDomain(value: string): string | null {
  const domain = value.startsWith("*.") ? value.slice(2) : value;
  if (!domain) return "Wildcard domain must contain a suffix after '*.'";
  if (domain.includes("/")) return "Domain must not contain '/'";
  if (domain.startsWith(".") || domain.endsWith(".") || domain.includes("..")) {
    return "Domain has invalid dot placement";
  }
  if (/\s/.test(domain)) return "Domain must not contain whitespace";
  if (isValidIp(domain)) return "Use the IP rule kind for IP addresses";

  const labels = domain.split(".");
  const valid = labels.every(
    (label) =>
      label.length > 0 &&
      label.length <= 63 &&
      /^[A-Za-z0-9-]+$/.test(label) &&
      !label.startsWith("-") &&
      !label.endsWith("-"),
  );

  return valid ? null : "Domain contains invalid labels";
}

export function validateIp(value: string): string | null {
  if (value.includes("/")) return "Use the CIDR rule kind for network ranges";
  return isValidIp(value) ? null : "Invalid IP address";
}

export function validateCidr(value: string): string | null {
  const parts = value.split("/");
  if (parts.length !== 2) return "CIDR must be in the form address/prefix";
  const [address, prefixRaw] = parts;
  if (!isValidIp(address)) return "Invalid network address in CIDR";
  if (!/^\d+$/.test(prefixRaw)) return "Invalid CIDR prefix length";

  const prefix = Number(prefixRaw);
  const max = isValidIpv4(address) ? 32 : 128;
  if (prefix < 0 || prefix > max) {
    return `Prefix length must be between 0 and ${max}`;
  }

  return null;
}

export function validateRuleValue(value: string, kind: RuleKind): string | null {
  const trimmed = value.trim();
  if (!trimmed) return "Value must not be empty";

  switch (kind) {
    case "domain":
      return validateDomain(trimmed);
    case "ip":
      return validateIp(trimmed);
    case "cidr":
      return validateCidr(trimmed);
    default:
      return "Unsupported rule kind";
  }
}

export function validatePort(port: number): string | null {
  if (!Number.isFinite(port) || port < 1 || port > 65535) {
    return "Port must be between 1 and 65535";
  }
  return null;
}

export const TUNNEL_MTU_MIN = 1280;
export const TUNNEL_MTU_MAX = 9000;

export const DEFAULT_TUNNEL_SETTINGS: TunnelSettings = {
  mtu: 1500,
  ipv6: false,
  dns_servers: ["1.1.1.1", "8.8.8.8"],
  interface_name: null,
  bypass_cidrs: [],
};

export function validateMtu(mtu: number): string | null {
  if (!Number.isInteger(mtu) || mtu < TUNNEL_MTU_MIN || mtu > TUNNEL_MTU_MAX) {
    return `MTU должен быть целым числом от ${TUNNEL_MTU_MIN} до ${TUNNEL_MTU_MAX}`;
  }
  return null;
}

export function validateDnsServer(value: string): string | null {
  const trimmed = value.trim();
  if (!trimmed) return "Адрес DNS не должен быть пустым";
  return isValidIp(trimmed) ? null : "Неверный IP-адрес DNS";
}

export interface TunnelSettingsErrors {
  mtu: string | null;
  /** Index-aligned with `dns_servers`; `null` when the entry is valid. */
  dns: Array<string | null>;
  dnsList: string | null;
  /** Index-aligned with `bypass_cidrs`; `null` when the entry is valid. */
  bypass: Array<string | null>;
}

export function validateTunnelSettings(settings: TunnelSettings): TunnelSettingsErrors {
  return {
    mtu: validateMtu(settings.mtu),
    dns: settings.dns_servers.map(validateDnsServer),
    dnsList: settings.dns_servers.length === 0 ? "Укажите хотя бы один DNS-сервер" : null,
    bypass: settings.bypass_cidrs.map((cidr) =>
      cidr.trim() ? validateCidr(cidr.trim()) : "CIDR не должен быть пустым",
    ),
  };
}

export function hasTunnelSettingsErrors(errors: TunnelSettingsErrors): boolean {
  return (
    errors.mtu !== null ||
    errors.dnsList !== null ||
    errors.dns.some((e) => e !== null) ||
    errors.bypass.some((e) => e !== null)
  );
}

export function parseServicesText(text: string): string[] {
  return text
    .split("\n")
    .map((s) => s.trim())
    .filter(Boolean);
}

export function servicesToText(services: string[] | undefined): string {
  return (services ?? []).join("\n");
}

export function formatDate(iso: string | null | undefined): string {
  if (!iso) return "—";
  try {
    return new Date(iso).toLocaleString();
  } catch {
    return iso;
  }
}

export const PHASE_ORDER: SubscriptionProgressPhase[] = [
  "downloading",
  "generating",
  "validating",
  "applying",
  "done",
  "error",
];

export const PHASE_LABELS: Record<SubscriptionProgressPhase, string> = {
  downloading: "Загрузка",
  generating: "Генерация",
  validating: "Проверка",
  applying: "Применение",
  done: "Готово",
  error: "Ошибка",
};

export function phaseProgress(phase: SubscriptionProgressPhase): number {
  const idx = PHASE_ORDER.indexOf(phase);
  if (idx === -1) return 0;
  if (phase === "done" || phase === "error") return 100;
  return Math.round(((idx + 1) / (PHASE_ORDER.length - 1)) * 100);
}

export function isMacOS(): boolean {
  return /Mac|iPhone|iPad|iPod/.test(navigator.userAgent);
}

export function isWindows(): boolean {
  return navigator.userAgent.includes("Windows");
}
