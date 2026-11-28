import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/shared/ui/surface/dialog";
import { Button } from "@/shared/ui/action/button";
import { useBackStackSheet } from "@/features/navigation";
import type { ApplySummary } from "@/types";

function formatRuleDelta(name: string, delta: ApplySummary["whitelist"]) {
  const parts: string[] = [];
  if (delta.added) parts.push(`добавлено: ${delta.added}`);
  if (delta.modified) parts.push(`изменено: ${delta.modified}`);
  if (delta.removed) parts.push(`удалено: ${delta.removed}`);
  if (!parts.length) return null;
  return `${name} — ${parts.join(", ")}`;
}

interface ApplyDialogProps {
  open: boolean;
  summary: ApplySummary | null;
  onOpenChange: (open: boolean) => void;
  onConfirm: () => void;
}

export function ApplyDialog({
  open,
  summary,
  onOpenChange,
  onConfirm,
}: ApplyDialogProps) {
  useBackStackSheet(open, () => onOpenChange(false));
  const items: string[] = [];
  if (summary) {
    const wl = formatRuleDelta("Белый список", summary.whitelist);
    const bp = formatRuleDelta("Обход", summary.bypass);
    if (wl) items.push(wl);
    if (bp) items.push(bp);
    if (!items.length) items.push("Изменений в правилах не обнаружено");
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>Подтвердите применение</DialogTitle>
        </DialogHeader>
        <ul className="list-disc pl-5 text-sm space-y-1">
          {items.map((item) => (
            <li key={item}>{item}</li>
          ))}
        </ul>
        {summary?.needs_xray_restart && (
          <p className="text-sm text-muted-foreground">Ядро Xray будет перезапущено</p>
        )}
        {summary?.updates_os_bypass && (
          <p className="text-sm text-muted-foreground">Список обхода ОС будет обновлён</p>
        )}
        <DialogFooter>
          <Button variant="secondary" onClick={() => onOpenChange(false)}>
            Отмена
          </Button>
          <Button onClick={onConfirm}>Применить изменения</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
