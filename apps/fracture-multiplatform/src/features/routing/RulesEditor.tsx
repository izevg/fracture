import { useState } from "react";
import { toast } from "sonner";

import { NeoBadge, NeoButton } from "@/design-system/neo";
import { Checkbox } from "@/shared/ui/form/checkbox";
import { Input } from "@/shared/ui/form/input";
import { Label } from "@/shared/ui/form/label";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/shared/ui/form/select";
import { inferRuleKind, validateRuleValue } from "@/shared/validation/validation";
import type { BypassEntry, RuleKind, WhitelistEntry } from "@/types";

type RuleEntry = WhitelistEntry | BypassEntry;

interface RulesEditorProps {
  title: string;
  description: string;
  entries: RuleEntry[];
  onChange: (entries: RuleEntry[]) => void;
  defaultKind?: RuleKind;
  /** Value + kind only (no enabled flag / comment), for stores that persist plain strings. */
  simple?: boolean;
}

export function RulesEditor({
  title,
  description,
  entries,
  onChange,
  defaultKind = "domain",
  simple = false,
}: RulesEditorProps) {
  const [addValue, setAddValue] = useState("");
  const [addKind, setAddKind] = useState<RuleKind>(defaultKind);
  const [addComment, setAddComment] = useState("");
  const [addError, setAddError] = useState<string | null>(null);

  const updateEntry = (id: string, patch: Partial<RuleEntry>) => {
    onChange(
      entries.map((entry) =>
        entry.id === id
          ? {
              ...entry,
              ...patch,
              ...(simple && patch.value !== undefined
                ? { kind: inferRuleKind(patch.value.trim()) }
                : {}),
            }
          : entry,
      ),
    );
  };

  const deleteEntry = (id: string) => {
    onChange(entries.filter((entry) => entry.id !== id));
  };

  const handleAdd = () => {
    const kind = simple ? inferRuleKind(addValue.trim()) : addKind;
    const err = validateRuleValue(addValue, kind);
    if (err) {
      setAddError(err);
      return;
    }
    setAddError(null);
    onChange([
      ...entries,
      {
        id: crypto.randomUUID(),
        enabled: true,
        value: addValue.trim(),
        kind,
        comment: addComment.trim() || null,
      },
    ]);
    setAddValue("");
    setAddComment("");
  };

  return (
    <div className="space-y-4">
      <div>
        <h3 className="text-base font-semibold">{title}</h3>
        <p className="text-sm text-muted-foreground">{description}</p>
      </div>

      {entries.length === 0 ? (
        <p className="text-sm text-muted-foreground">Список пуст.</p>
      ) : (
        <div className="overflow-x-auto rounded-md border">
          <table className="w-full text-sm">
            <thead className="bg-muted/50">
              <tr className="text-left">
                <th className="p-2">Значение</th>
                <th className="p-2">Тип</th>
                {!simple && <th className="p-2">Включено</th>}
                {!simple && <th className="p-2">Комментарий</th>}
                <th className="p-2" />
              </tr>
            </thead>
            <tbody>
              {entries.map((entry) => {
                const rowError = validateRuleValue(entry.value, entry.kind);
                return (
                  <tr key={entry.id} className={rowError ? "bg-destructive/5" : ""}>
                    <td className="p-2 align-top">
                      <Input
                        value={entry.value}
                        onChange={(e) =>
                          updateEntry(entry.id, { value: e.target.value })
                        }
                        className={rowError ? "border-destructive" : ""}
                      />
                      {rowError && (
                        <p className="mt-1 text-xs text-destructive">{rowError}</p>
                      )}
                    </td>
                    <td className="p-2 align-top">
                      {simple ? (
                        <NeoBadge>{inferRuleKind(entry.value.trim())}</NeoBadge>
                      ) : (
                      <Select
                        value={entry.kind}
                        onValueChange={(v) =>
                          updateEntry(entry.id, { kind: v as RuleKind })
                        }
                      >
                        <SelectTrigger>
                          <SelectValue />
                        </SelectTrigger>
                        <SelectContent>
                          <SelectItem value="domain">domain</SelectItem>
                          <SelectItem value="ip">ip</SelectItem>
                          <SelectItem value="cidr">cidr</SelectItem>
                        </SelectContent>
                      </Select>
                      )}
                    </td>
                    {!simple && (
                      <>
                        <td className="p-2 align-top">
                          <Checkbox
                            checked={entry.enabled}
                            onCheckedChange={(checked) =>
                              updateEntry(entry.id, { enabled: checked === true })
                            }
                          />
                        </td>
                        <td className="p-2 align-top">
                          <Input
                            value={entry.comment ?? ""}
                            placeholder="—"
                            onChange={(e) =>
                              updateEntry(entry.id, {
                                comment: e.target.value.trim() || null,
                              })
                            }
                          />
                        </td>
                      </>
                    )}
                    <td className="p-2 align-top">
                      <NeoButton variant="destructive" size="sm" onClick={() => deleteEntry(entry.id)}>
                        Удалить
                      </NeoButton>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}

      <div className="rounded-md border p-4 space-y-3">
        <h4 className="text-sm font-medium">Добавить правило</h4>
        <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-4">
          <div className="space-y-1">
            <Label>Значение</Label>
            <Input
              value={addValue}
              onChange={(e) => setAddValue(e.target.value)}
              className={addError ? "border-destructive" : ""}
            />
            {addError && (
              <p className="text-xs text-destructive">{addError}</p>
            )}
          </div>
          {!simple && (
          <div className="space-y-1">
            <Label>Тип</Label>
            <Select
              value={addKind}
              onValueChange={(v) => setAddKind(v as RuleKind)}
            >
              <SelectTrigger>
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="domain">domain</SelectItem>
                <SelectItem value="ip">ip</SelectItem>
                <SelectItem value="cidr">cidr</SelectItem>
              </SelectContent>
            </Select>
          </div>
          )}
          {!simple && (
            <div className="space-y-1">
              <Label>Комментарий</Label>
              <Input value={addComment} onChange={(e) => setAddComment(e.target.value)} />
            </div>
          )}
          <div className="flex items-end">
            <NeoButton variant="secondary" onClick={handleAdd}>
              Добавить
            </NeoButton>
          </div>
        </div>
      </div>
    </div>
  );
}

export function validateRulesList(
  whitelist: WhitelistEntry[],
  bypass: BypassEntry[],
): boolean {
  for (const entry of [...whitelist, ...bypass]) {
    if (validateRuleValue(entry.value, entry.kind)) return false;
  }

  const checkDuplicates = (entries: RuleEntry[]) => {
    const seen = new Set<string>();
    for (const entry of entries.filter((e) => e.enabled)) {
      const key = `${entry.kind}:${entry.value.trim()}`;
      if (seen.has(key)) return false;
      seen.add(key);
    }
    return true;
  };

  if (!checkDuplicates(whitelist) || !checkDuplicates(bypass)) {
    toast.error("Удалите дубликаты включённых правил перед сохранением");
    return false;
  }

  return true;
}
