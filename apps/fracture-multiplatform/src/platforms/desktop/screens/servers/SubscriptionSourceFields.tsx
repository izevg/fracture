import { FileText, Link2 } from "lucide-react";

import { NeoButton, NeoInputFrame } from "@/design-system/neo";
import type { SubscriptionDraft } from "@/types";

export function SubscriptionSourceFields({ draft, disabled, onChange }: {
  draft: SubscriptionDraft;
  disabled?: boolean;
  onChange: (draft: SubscriptionDraft) => void;
}) {
  const local = draft.sourceType === "local_file";
  return (
    <div className="grid gap-3">
      <NeoInputFrame
        className="[&_input]:min-h-11"
        key={draft.sourceType} label={local ? "Путь к локальному файлу" : "URL подписки"}
        placeholder={local ? "/path/to/subscription.txt" : "https://…"}
        inputMode={local ? "text" : "url"} autoComplete="off" spellCheck={false} required
        disabled={disabled} value={local ? draft.localFile : draft.url}
        onChange={(event) => onChange(local ? { ...draft, localFile: event.target.value } : { ...draft, url: event.target.value })}
      />
      <NeoButton
        type="button" variant="ghost" className="justify-self-start" disabled={disabled}
        onClick={() => onChange({ ...draft, sourceType: local ? "url" : "local_file" })}
      >
        {local ? <Link2 aria-hidden className="size-4" /> : <FileText aria-hidden className="size-4" />}
        {local ? "Указать URL подписки" : "Импортировать локальный файл"}
      </NeoButton>
    </div>
  );
}
