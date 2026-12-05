import { describe, expect, it } from "vitest";

import { parseChangelog } from "..";

describe("parseChangelog", () => {
  it("groups English and Russian headings while preserving inline Markdown", () => {
    const notes = [
      "# Changelog", "## [2.0.0] - 2026-12-05", "### Features",
      "- **Сигнальный канал WebRTC** поддерживается", "  на Android TV.",
      "### Улучшено", "* Быстрее запуск",
      "### Bug Fixes", "1. Исправлено [падение](https://example.com/42)",
    ].join("\n");

    expect(parseChangelog(notes)).toEqual([
      { category: "new", title: "Features", items: ["**Сигнальный канал WebRTC** поддерживается на Android TV."] },
      { category: "improved", title: "Улучшено", items: ["Быстрее запуск"] },
      { category: "fixed", title: "Bug Fixes", items: ["Исправлено [падение](https://example.com/42)"] },
    ]);
  });

  it("keeps uncategorized release notes and their headings", () => {
    expect(parseChangelog("## Совместимость\n\nДля Android TV.\n\n- Поддержка пульта")).toEqual([
      { category: "new", title: "Совместимость", items: ["Для Android TV.", "Поддержка пульта"] },
    ]);
    expect(parseChangelog(" \n ")).toEqual([]);
  });
});
