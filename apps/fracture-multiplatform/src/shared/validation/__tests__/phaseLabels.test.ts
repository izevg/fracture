import { describe, expect, it } from "vitest";

import { PHASE_LABELS } from "../validation";

describe("PHASE_LABELS i18n", () => {
  it("uses Russian labels for subscription progress phases", () => {
    // Arrange / Act / Assert — defect: English HUD labels in RU UI
    expect(PHASE_LABELS.downloading).toBe("Загрузка");
    expect(PHASE_LABELS.generating).toBe("Генерация");
    expect(PHASE_LABELS.validating).toBe("Проверка");
    expect(PHASE_LABELS.applying).toBe("Применение");
    expect(PHASE_LABELS.done).toBe("Готово");
    expect(PHASE_LABELS.error).toBe("Ошибка");
  });
});
