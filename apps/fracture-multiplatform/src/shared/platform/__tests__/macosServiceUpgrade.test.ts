import { describe, expect, it } from "vitest";

import {
  macosServiceInstallKindLabel,
  macosServiceUpgradeCopy,
  shouldShowMacosServiceUpgradeBanner,
} from "../macosServiceUpgrade";

describe("macosServiceUpgrade", () => {
  it("shows banner for stale unsigned install", () => {
    expect(
      shouldShowMacosServiceUpgradeBanner({
        stale: true,
        install_kind: "unsigned_launchd",
        bundled_service_mtime_ms: 2,
        installed_service_mtime_ms: 1,
        service_build: null,
        app_build: { version: "1.0.6", git_sha: "abc1234" },
      }),
    ).toBe(true);
  });

  it("maps unsigned install to upgrade action with plain user copy", () => {
    const copy = macosServiceUpgradeCopy({
      stale: true,
      install_kind: "unsigned_launchd",
      bundled_service_mtime_ms: 2,
      installed_service_mtime_ms: 1,
      service_build: null,
      app_build: { version: "1.0.6", git_sha: "abc1234" },
    });
    expect(copy.primaryAction).toBe("upgrade_unsigned");
    expect(copy.primaryLabel).toBe("Обновить");
    expect(copy.body).toBe(
      "Служба устарела. Обновите, чтобы команды работали.",
    );
    expect(copy.body).not.toMatch(/\b(IPC|legacy|SMAppService|unsigned)\b/i);
    expect(macosServiceInstallKindLabel("unsigned_launchd")).toContain(
      "osascript",
    );
    expect(copy.detail).toContain("osascript");
  });

  it("keeps technical install labels out of main body for signed installs", () => {
    const copy = macosServiceUpgradeCopy({
      stale: true,
      install_kind: "signed",
      bundled_service_mtime_ms: 2,
      installed_service_mtime_ms: 1,
      service_build: null,
      app_build: { version: "1.0.6", git_sha: "abc1234" },
    });
    expect(copy.primaryLabel).toBe("Обновить");
    expect(copy.body).not.toMatch(/\b(IPC|SMAppService|signed-служб)\b/i);
    expect(copy.detail).toContain("SMAppService");
  });
});

describe("macosServiceUpgrade build mismatch", () => {
  const base = {
    bundled_service_mtime_ms: 1,
    installed_service_mtime_ms: 1,
    stale: false,
    install_kind: "unsigned_launchd" as const,
    app_build: { version: "1.0.6", git_sha: "b6eaed8" },
  };

  it("shows banner and wizard action on mismatch even when mtime is fresh", () => {
    const f = { ...base, service_build: { version: "1.0.5", git_sha: "5b1e76b" } };
    expect(shouldShowMacosServiceUpgradeBanner(f)).toBe(true);
    const copy = macosServiceUpgradeCopy(f);
    expect(copy.primaryAction).toBe("open_setup_wizard");
    expect(copy.body).toContain("1.0.6 (b6eaed8)");
    expect(copy.body).toContain("1.0.5 (5b1e76b)");
  });

  it("hides banner on match and on unknown service build", () => {
    expect(
      shouldShowMacosServiceUpgradeBanner({ ...base, service_build: { ...base.app_build } }),
    ).toBe(false);
    expect(shouldShowMacosServiceUpgradeBanner({ ...base, service_build: null })).toBe(false);
  });
});
