import { X } from "lucide-react";
import { useState } from "react";

import { NeoBadge, NeoButton, NeoInputFrame, NeoPanel, NeoSwitch, SegmentedTabs } from "@/design-system/neo";
import { inferRuleKind, validateRuleValue } from "@/shared/validation/validation";
import type { RuleKind, WhitelistEntry } from "@/types";

const lists = [
  { value: "bypass", label: "Обход напрямую" },
  { value: "proxy", label: "Проксировать" },
] as const;
const filters = [
  { value: "all", label: "Все" },
  { value: "domain", label: "Домены" },
  { value: "network", label: "IP/CIDR" },
] as const;
const kindLabels: Record<RuleKind, string> = { domain: "Домен", ip: "IP", cidr: "CIDR" };
const presets = [
  { label: "Локальные сети (LAN)", values: ["192.168.0.0/16", "10.0.0.0/8", "172.16.0.0/12"] },
  { label: "Банки РФ", values: ["*.sberbank.ru", "*.vtb.ru", "*.tbank.ru"] },
  { label: "Госуслуги", values: ["*.gosuslugi.ru"] },
];

export function DesktopRulesEditor({ bypass, whitelist, setBypass, setWhitelist, disabled }: {
  bypass: WhitelistEntry[];
  whitelist: WhitelistEntry[];
  setBypass: (entries: WhitelistEntry[]) => void;
  setWhitelist: (entries: WhitelistEntry[]) => void;
  disabled: boolean;
}) {
  const [list, setList] = useState<(typeof lists)[number]["value"]>("bypass");
  const [filter, setFilter] = useState<(typeof filters)[number]["value"]>("all");
  const [value, setValue] = useState("");
  const [error, setError] = useState<string | null>(null);
  const entries = list === "bypass" ? bypass : whitelist;
  const setEntries = list === "bypass" ? setBypass : setWhitelist;
  const visible = entries.filter(({ kind }) => filter === "all" || (filter === "domain" ? kind === "domain" : kind !== "domain"));

  function add(values: readonly string[]) {
    const additions = values.map((raw) => {
      const value = raw.trim();
      return { value, kind: inferRuleKind(value) };
    });
    const validation = additions.map(({ value, kind }) => validateRuleValue(value, kind)).find(Boolean);
    if (validation) {
      setError(validation);
      return;
    }
    const existing = new Set(additions.map(({ value }) => value.toLowerCase()));
    const next = entries.map((entry) => existing.has(entry.value.toLowerCase()) ? { ...entry, enabled: true } : entry);
    for (const addition of additions) {
      if (!next.some((entry) => entry.value.toLowerCase() === addition.value.toLowerCase())) {
        next.push({ ...addition, id: crypto.randomUUID(), enabled: true, comment: null });
      }
    }
    setEntries(next);
    setError(null);
    setValue("");
    setFilter("all");
  }

  return (
    <NeoPanel className="grid content-start gap-4 p-4">
      <h2 className="font-display text-lg">Правила доменов и сетей</h2>
      <div className="flex flex-wrap items-start gap-2">
        <SegmentedTabs aria-label="Назначение правила" options={lists.map((item) => ({
          ...item, count: item.value === "bypass" ? bypass.length : whitelist.length,
        }))} value={list} onValueChange={setList} />
        <SegmentedTabs aria-label="Тип правила" options={filters} value={filter} onValueChange={setFilter} />
      </div>
      <form className="flex items-end gap-2" onSubmit={(event) => { event.preventDefault(); if (!disabled) add([value]); }}>
        <NeoInputFrame className="flex-1 [&_input]:min-h-11" label="Домен, IP или CIDR" placeholder="example.org"
          value={value} disabled={disabled} onChange={(event) => { setValue(event.target.value); setError(null); }} />
        <NeoButton type="submit" disabled={disabled || !value.trim()}>Добавить</NeoButton>
      </form>
      {error && <p role="alert" className="text-sm text-error">{error}</p>}
      {list === "bypass" && (
        <div className="flex flex-wrap gap-2">
          {presets.map((preset) => (
            <NeoButton key={preset.label} type="button" variant="secondary" disabled={disabled}
              onClick={() => add(preset.values)}>+ {preset.label}</NeoButton>
          ))}
        </div>
      )}
      {visible.length ? (
        <ul className="grid gap-2">
          {visible.map((entry) => (
            <li key={entry.id} className="flex flex-wrap items-center gap-2 rounded-lg border border-outline-variant/40 bg-surface-container-low px-3">
              <span className="min-w-0 flex-1 break-all font-mono text-sm" title={entry.comment ?? undefined}>{entry.value}</span>
              <NeoBadge>{kindLabels[entry.kind]}</NeoBadge>
              <NeoSwitch aria-label={`Включить правило ${entry.value}`} className="min-h-11" disabled={disabled} checked={entry.enabled}
                onCheckedChange={(enabled) => setEntries(entries.map((item) => item.id === entry.id ? { ...item, enabled } : item))} />
              <NeoButton aria-label={`Удалить правило ${entry.value}`} variant="ghost" className="min-w-11"
                disabled={disabled} onClick={() => setEntries(entries.filter(({ id }) => id !== entry.id))}>
                <X aria-hidden className="size-4" />
              </NeoButton>
            </li>
          ))}
        </ul>
      ) : <p className="rounded-lg border border-dashed border-outline-variant/50 p-4 text-sm text-on-surface-variant">В этом списке нет правил.</p>}
    </NeoPanel>
  );
}
