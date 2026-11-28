import { beforeEach, describe, expect, it, vi } from "vitest";

import { getDesktopFixture } from "@/shared/ipc/fixtures/desktop";

import {
  __resetMockState,
  deleteAndroidSubscription,
  emitMockEvent,
  getAndroidPermissionStatus,
  getAndroidVpnStatus,
  getConfig,
  getStoredAndroidSubscription,
  installSubscription,
  listenAndroidPermissionStatusChanged,
  listenAndroidVpnStatusChanged,
  listenStatusUpdated,
  listenSystemDidWake,
  getDeviceProfile,
  openAndroidSettings,
  previewAndroidXrayConfig,
  selectProfile,
} from "./mock";

describe("ipc mock", () => {
  beforeEach(() => {
    localStorage.clear();
    __resetMockState("connected");
  });

  it("getConfig returns AppConfig with selected_profile_tag from connected fixture", async () => {
    // Arrange
    const fixture = getDesktopFixture("connected");

    // Act
    const config = await getConfig();

    // Assert — falsifies untyped / empty mock config
    expect(config.selected_profile_tag).toBe(fixture.config.selected_profile_tag);
    expect(config.subscription_metadata.profile_count).toBe(
      fixture.config.subscription_metadata.profile_count,
    );
    expect(config.local_port).toBe(fixture.config.local_port);
  });

  it("mock event bus delivers status-updated to listener", async () => {
    // Arrange
    const handler = vi.fn();
    const unlisten = await listenStatusUpdated(handler);
    const { getStatus } = await import("./mock");
    const payload = await getStatus();

    // Act
    emitMockEvent("status-updated", payload);

    // Assert — falsifies silent event bus
    expect(handler).toHaveBeenCalledTimes(1);
    expect(handler).toHaveBeenCalledWith(payload);

    unlisten();
  });

  it("mock event bus delivers system-did-wake to listener", async () => {
    // Arrange
    const handler = vi.fn();
    const unlisten = await listenSystemDidWake(handler);

    // Act
    emitMockEvent("system-did-wake", undefined);

    // Assert — falsifies missing wake event wiring
    expect(handler).toHaveBeenCalledTimes(1);

    unlisten();
  });

  it("switching scenario after persist discards prior scenario mutations", async () => {
    // Arrange — mutate + persist under scenario A
    await selectProfile("proxy-grpc-1");
    expect((await getConfig()).selected_profile_tag).toBe("proxy-grpc-1");

    // Act — switch to scenario B (URL/scenario wins)
    __resetMockState("wizard-first-run");
    const config = await getConfig();
    const fixtureB = getDesktopFixture("wizard-first-run");

    // Assert — state matches B fixture, not A's persisted profile
    expect(config.selected_profile_tag).toBe(fixtureB.config.selected_profile_tag);
    expect(config.subscription_source).toEqual(fixtureB.config.subscription_source);
    expect(config.subscription_metadata.profile_count).toBe(
      fixtureB.config.subscription_metadata.profile_count,
    );
    expect(config.onboarding?.completed_at ?? null).toBe(
      fixtureB.config.onboarding?.completed_at ?? null,
    );
  });

  it("installSubscription does not set completed_at when it was unset", async () => {
    // Arrange — fresh onboarding (unset completed_at)
    __resetMockState("wizard-first-run");
    const before = await getConfig();
    expect(before.onboarding?.completed_at ?? null).toBeNull();

    // Act
    await installSubscription({ url: "https://example.com/new-sub" });
    const after = await getConfig();

    // Assert — subscription applied, onboarding not completed by install
    expect(after.subscription_source).toEqual({
      type: "url",
      url: "https://example.com/new-sub",
    });
    expect(after.selected_profile_tag).toBe(
      getDesktopFixture("connected").config.selected_profile_tag,
    );
    expect(after.onboarding?.completed_at ?? null).toBeNull();
  });

  it("previewAndroidXrayConfig on wizard-first-run returns supported profiles for URL", async () => {
    // Arrange — empty subscription fixture (asymmetry vs install used to return 0 profiles)
    __resetMockState("wizard-first-run");
    expect((await getConfig()).subscription_metadata.profile_count).toBe(0);

    // Act
    const preview = await previewAndroidXrayConfig({
      subscriptionUrl: "https://example.com/sub",
    });

    // Assert — mirrors install success capabilities without persisting storage
    const connected = getDesktopFixture("connected").config;
    expect(preview.profile_count).toBe(connected.subscription_metadata.profile_count);
    expect(preview.capabilities?.supported_profile_count).toBeGreaterThan(0);
    expect(preview.selected_profile_tag).toBe(connected.selected_profile_tag);
    expect(await getStoredAndroidSubscription()).toBeNull();
  });

  it("deleteAndroidSubscription clears vpn and emits vpnStatusChanged", async () => {
    // Arrange — connected scenario starts with VPN connected
    const handler = vi.fn();
    const unlisten = await listenAndroidVpnStatusChanged(handler);
    expect((await getAndroidVpnStatus()).state).toBe("connected");

    // Act
    await deleteAndroidSubscription();
    const vpn = await getAndroidVpnStatus();

    // Assert
    expect(vpn.state).toBe("disconnected");
    expect(vpn.active_outbound).toBeNull();
    expect(vpn.listening).toBe(false);
    expect(handler).toHaveBeenCalledTimes(1);
    expect(handler).toHaveBeenCalledWith(vpn);

    unlisten();
  });

  it("openAndroidSettings emits permissionStatusChanged with grants", async () => {
    // Arrange
    __resetMockState("wizard-first-run");
    const handler = vi.fn();
    const unlisten = await listenAndroidPermissionStatusChanged(handler);
    const before = await getAndroidPermissionStatus();

    // Act
    const result = await openAndroidSettings("app_notifications");
    const after = await getAndroidPermissionStatus();

    // Assert — falsifies silent settings mock / missing resume event
    expect(result).toEqual({ opened: "app_notifications", fallback_used: false });
    expect(before.notifications_enabled).not.toBe(true);
    expect(after.notifications_enabled).toBe(true);
    expect(after.battery_optimization_ignored).toBe(true);
    expect(handler).toHaveBeenCalledTimes(1);
    expect(handler).toHaveBeenCalledWith(after);

    unlisten();
  });

  it("getDeviceProfile returns a phone-shaped mock profile", async () => {
    await expect(getDeviceProfile()).resolves.toEqual({
      is_tv: false,
      has_touchscreen: true,
      sdk_int: 34,
    });
  });
});

describe("mock macOS service knobs", () => {
  it("simulates stale, unapproved and unreachable service, and resets", async () => {
    const mock = await import("@/shared/ipc/mock");
    mock.__setMockMacosService({
      stale: true,
      installKind: "unsigned_launchd",
      daemonStatus: "requires_approval",
      unreachable: true,
    });
    expect((await mock.getMacosServiceFreshness()).stale).toBe(true);
    expect((await mock.getMacosServiceFreshness()).install_kind).toBe("unsigned_launchd");
    expect((await mock.getMacosDaemonStatus()).status).toBe("requires_approval");
    await expect(mock.getStatus()).rejects.toThrow();
    await expect(mock.getConfig()).rejects.toThrow();

    mock.__resetMockState("configured-offline");
    expect((await mock.getMacosServiceFreshness()).stale).toBe(false);
    expect((await mock.getMacosDaemonStatus()).status).toBe("enabled");
    await expect(mock.getStatus()).resolves.toBeTruthy();
  });
});
