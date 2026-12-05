import { useId } from "react";
import { Check, Cpu } from "lucide-react";

import { NeoBadge, NeoButton, NeoPanel } from "@/design-system/neo";
import { cn } from "@/shared/ui/utils";
import type { FeatureVariant } from "@/types";

import { ReleaseNotes } from "../ReleaseNotes";
import { parseChangelog, type ChangelogCategory } from "./parseChangelog";

const categories: ReadonlyArray<{ id: ChangelogCategory; label: string; accent: string }> = [
  { id: "new", label: "Новое", accent: "border-s-primary-fixed text-primary-fixed" },
  { id: "improved", label: "Улучшено", accent: "border-s-tertiary-fixed text-tertiary-fixed" },
  { id: "fixed", label: "Исправлено", accent: "border-s-outline text-on-surface-variant" },
];

export interface WhatsNewViewProps {
  variant: FeatureVariant;
  version: string;
  notes: string;
  buildNumber?: string | null;
  releaseDate?: string | null;
  xrayVersion?: string | null;
  onContinue: () => void;
  onOpenSettings?: () => void;
  installed?: boolean;
}

export function WhatsNewView({
  variant, version, notes, buildNumber, releaseDate, xrayVersion, onContinue,
  onOpenSettings, installed = true,
}: WhatsNewViewProps) {
  const headingId = useId();
  const sections = parseChangelog(notes);
  const buildLine = [buildNumber && `Сборка ${buildNumber}`, releaseDate].filter(Boolean).join(" · ");
  const wide = variant === "desktop" || variant === "tablet";

  return (
    <NeoPanel
      role="region"
      aria-labelledby={headingId}
      elevated
      className={cn("mx-auto grid w-full gap-5 p-4", wide && "max-w-[680px] p-6", variant === "tv" && "max-w-5xl p-7")}
    >
      <header className="grid gap-2">
        <div className="flex flex-wrap items-center gap-3">
          {installed && <NeoBadge variant="connected"><Check aria-hidden className="mr-1 size-3" />Установлено</NeoBadge>}
          {buildLine && <span className="font-mono text-sm tabular-nums text-on-surface-variant">{buildLine}</span>}
          {xrayVersion && <NeoBadge variant="default"><Cpu aria-hidden className="mr-1 size-3" />Xray {xrayVersion}</NeoBadge>}
        </div>
        <h2 id={headingId} className="font-display text-headline-lg-mobile text-on-surface">
          Что нового в Fracture v{version.replace(/^v/i, "")}
        </h2>
      </header>

      {sections.length > 0 ? (
        <div className={cn("grid gap-3", variant === "tv" && "grid-cols-3")}>
          {categories.map(({ id, label, accent }) => {
            const matching = sections.filter((section) => section.category === id);
            if (!matching.length) return null;
            return (
              <article key={id} className={cn("grid content-start gap-3 rounded-lg border border-s-4 border-outline-variant/30 bg-surface-container-low p-4", accent)}>
                <p className="font-mono text-xs font-bold uppercase tracking-wider">[{label}]</p>
                {matching.map(({ title, items }, index) => (
                  <div key={`${title}-${index}`}>
                    <h3 className="mb-1 font-display text-base text-on-surface">{title}</h3>
                    <ReleaseNotes notes={items.map((item) => `- ${item}`).join("\n")} />
                  </div>
                ))}
              </article>
            );
          })}
        </div>
      ) : <p className="text-sm text-on-surface-variant">Примечания к выпуску отсутствуют.</p>}

      <footer className={cn("flex flex-wrap gap-3", variant === "mobile" ? "flex-col" : "justify-end")}>
        {wide && onOpenSettings && (
          <NeoButton type="button" variant="ghost" className="min-h-11" onClick={onOpenSettings}>Открыть настройки</NeoButton>
        )}
        <NeoButton type="button" className={variant === "tv" ? "min-h-12" : "min-h-11"} onClick={onContinue}>
          {installed ? "Понятно, к подключению" : "К обновлению"}
        </NeoButton>
      </footer>
    </NeoPanel>
  );
}
