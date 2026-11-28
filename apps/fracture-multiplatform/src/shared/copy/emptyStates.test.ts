import { describe, expect, it } from "vitest";

import {
  actionableUnavailableCopy,
  friendlyServiceError,
  noSupportedProfilesContent,
  routingScreenSummary,
  subscriptionEmptyContent,
} from "./emptyStates";

describe("emptyStates", () => {
  describe("subscriptionEmptyContent", () => {
    it("returns URL-first copy for no_subscription on desktop", () => {
      const content = subscriptionEmptyContent("no_subscription", "desktop");

      expect(content.title).toBe("Добавьте подписку");
      expect(content.primaryCta.label).toBe("Вставить URL подписки");
      expect(content.secondaryCta?.label).toBe("Импортировать файл");
      expect(content.description).toContain("VLESS-подписка");
      expect(content.description).not.toContain("Android");
    });

    it("adds mobile hint for no_subscription on mobile", () => {
      const content = subscriptionEmptyContent("no_subscription", "mobile");

      expect(content.description).toContain("Android");
    });

    it("returns diagnostics-oriented copy for no_supported_profiles", () => {
      const content = subscriptionEmptyContent("no_supported_profiles");

      expect(content.title).toBe("Нет поддерживаемых профилей");
      expect(content.primaryCta.label).toBe("Обновить подписку");
      expect(content.secondaryCta?.label).toBe("Открыть мастер настройки");
    });
  });

  describe("noSupportedProfilesContent", () => {
    it("mentions skipped links when diagnostics are present", () => {
      const content = noSupportedProfilesContent({
        skipped_errors: ["link 1 invalid", "link 2 unsupported"],
        unsupported_profile_count: 0,
        profiles: [],
      });

      expect(content.diagnosticsHint).toContain("Пропущено ссылок: 2");
    });

    it("falls back to supported protocol hint without diagnostics", () => {
      const content = noSupportedProfilesContent(null);

      expect(content.diagnosticsHint).toContain("VLESS");
    });
  });

  describe("actionableUnavailableCopy", () => {
    it("maps English rust strings to Russian actionable copy", () => {
      expect(
        actionableUnavailableCopy(
          "import a subscription with supported profiles",
          "import subscription",
        ),
      ).toEqual({
        reason: "Импортируйте подписку с поддерживаемыми профилями",
        nextAction: "Импортировать подписку",
      });

      expect(
        actionableUnavailableCopy(
          "requires platform VPN permission",
          "grant vpn permission",
        ),
      ).toEqual({
        reason: "Нужно разрешение VPN на устройстве",
        nextAction: "Подтвердите разрешение VPN",
      });

      expect(
        actionableUnavailableCopy(
          "no supported profile provides TransportXhttp",
          "select a profile that supports this feature",
        ),
      ).toEqual({
        reason: "В подписке нет профиля с нужной возможностью",
        nextAction: "Выберите подходящий профиль",
      });
    });

    it("passes through already localized strings", () => {
      expect(
        actionableUnavailableCopy("Сначала установите подписку", "Импортировать подписку"),
      ).toEqual({
        reason: "Сначала установите подписку",
        nextAction: "Импортировать подписку",
      });
    });

    it("maps Finalmask / transport / invalid-profile warnings to Russian", () => {
      expect(
        actionableUnavailableCopy("Finalmask requires Xray 1.8.0 or newer", "update xray runtime"),
      ).toEqual({
        reason: "Финал-маска требует Xray версии 1.8.0 or newer",
        nextAction: "Обновите Xray",
      });
      expect(actionableUnavailableCopy("unsupported transport grpc").reason).toBe(
        "Транспорт не поддерживается",
      );
      expect(actionableUnavailableCopy("invalid pbk in profile").reason).toBe(
        "Некорректные параметры профиля",
      );
    });
  });

  describe("friendlyServiceError", () => {
    it("softens technical IPC errors for toasts", () => {
      expect(friendlyServiceError("IPC timeout while invoke")).toBe(
        "Не удалось связаться со службой. Перезапустите приложение.",
      );
      expect(friendlyServiceError("Сначала установите подписку")).toBe(
        "Сначала установите подписку",
      );
    });
  });

  describe("routingScreenSummary", () => {
    it("formats whitelist and bypass counts with Russian pluralization", () => {
      expect(routingScreenSummary(0, 0)).toBe(
        "Белый список: 0 правил · Обход: 0 правил",
      );
      expect(routingScreenSummary(1, 2)).toBe(
        "Белый список: 1 правило · Обход: 2 правила",
      );
      expect(routingScreenSummary(5, 11)).toBe(
        "Белый список: 5 правил · Обход: 11 правил",
      );
    });
  });
});
