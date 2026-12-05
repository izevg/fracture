export type ChangelogCategory = "new" | "improved" | "fixed";

export interface ChangelogSection {
  category: ChangelogCategory;
  title: string;
  items: string[];
}

const CATEGORY_HEADINGS: Record<string, ChangelogCategory> = {
  added: "new",
  features: "new",
  новое: "new",
  changed: "improved",
  performance: "improved",
  improved: "improved",
  improvements: "improved",
  улучшено: "improved",
  fixed: "fixed",
  "bug fixes": "fixed",
  исправлено: "fixed",
};

function isReleaseHeading(heading: string): boolean {
  return /^(?:changelog|список изменений|\[?unreleased\]?|\[?v?\d+\.\d+\.\d+(?=$|[\s\](-]))/i.test(heading);
}

export function parseChangelog(markdown: string): ChangelogSection[] {
  const sections: ChangelogSection[] = [];
  const fallback = () => ({ category: "new" as const, title: "Изменения", items: [] });
  let section: ChangelogSection = fallback();
  let continuation = false;
  let fence = "";

  const endSection = () => {
    if (section.items.length) sections.push(section);
    continuation = false;
  };

  for (const line of markdown.split(/\r?\n/)) {
    const fenceMatch = /^\s{0,3}(`{3,}|~{3,})/.exec(line)?.[1];
    if (fenceMatch) {
      if (!fence) fence = fenceMatch;
      else if (fenceMatch.startsWith(fence)) fence = "";
      continuation = false;
      continue;
    }
    if (fence) continue;

    const heading = /^\s{0,3}#{1,6}\s+(.+?)\s*#*\s*$/.exec(line)?.[1];
    if (heading) {
      endSection();
      const label = heading.replace(/^[^\p{L}\p{N}]+/u, "").replace(/[^\p{L}\p{N}]+$/u, "");
      section = isReleaseHeading(heading) ? fallback() : {
        category: Object.hasOwn(CATEGORY_HEADINGS, label.toLowerCase()) ? CATEGORY_HEADINGS[label.toLowerCase()] : "new",
        title: label || heading,
        items: [],
      };
      continue;
    }

    const value = line.trim();
    if (!value || /^\[[^\]]+\]:\s/.test(value)) {
      continuation = false;
      continue;
    }

    const bullet = /^(?:[-*+]|\d+[.)])\s+(.+)$/.exec(value)?.[1];
    if (bullet) {
      section.items.push(bullet);
    } else if (continuation && section.items.length) {
      section.items[section.items.length - 1] += ` ${value}`;
    } else {
      section.items.push(value);
    }
    continuation = true;
  }

  endSection();
  return sections;
}
