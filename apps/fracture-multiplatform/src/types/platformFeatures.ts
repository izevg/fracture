export type FeatureVariant = "desktop" | "tablet" | "mobile" | "tv";

export type TvPairingMode = "subscription" | "vk_auth";

export interface TvPairingSession {
  pair_url: string;
  lan_ip: string;
  port: number;
  pairing_code: string;
  mode: TvPairingMode;
  expires_at_unix: number;
}

export interface TvPairingReceivedPayload {
  mode: TvPairingMode;
  payload_kind: "url" | "body" | "vk_token";
  value: string;
}

export type MacosSettingsPane =
  | "login_items" | "network" | "notifications" | "privacy_security"
  | "full_disk_access" | "firewall" | "system_extensions";

export interface DesktopPermissionsStatus {
  platform: "macos" | "windows" | "linux";
  service_installed: boolean;
  service_needs_approval: boolean;
  service_version_mismatch: boolean;
  tun_capable: boolean;
  kill_switch_capable: boolean;
}

export interface UpdateProgressEvent {
  phase: "downloading" | "verifying" | "installing";
  downloaded_bytes: number;
  total_bytes: number | null;
  percent: number | null;
}
