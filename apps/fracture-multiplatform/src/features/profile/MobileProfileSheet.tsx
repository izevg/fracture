import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
} from "@/shared/ui/surface/dialog";
import { useBackStackSheet } from "@/features/navigation";
import { cn } from "@/shared/ui/utils";
import type { SubscriptionCapabilities } from "@/types";

import { ProfileSelector } from "./ProfileSelector";

export interface MobileProfileSheetProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  capabilities: SubscriptionCapabilities | null;
  selectedTag: string | null;
  notice?: string | null;
  busy?: boolean;
  onSelect: (tag: string) => void;
}

export function MobileProfileSheet({
  open,
  onOpenChange,
  capabilities,
  selectedTag,
  notice,
  busy = false,
  onSelect,
}: MobileProfileSheetProps) {
  useBackStackSheet(open, () => {
    onOpenChange(false);
  });

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent
        className={cn(
          "left-0 right-0 top-auto max-h-[85dvh] landscape:max-h-[70dvh] w-full max-w-none translate-x-0 translate-y-0 overflow-y-auto",
          "rounded-b-none rounded-t-2xl border-b-0 border-outline-variant/30 bg-surface-container-low p-5 pb-8",
          "data-[state=open]:animate-in data-[state=closed]:animate-out",
          "data-[state=closed]:slide-out-to-bottom data-[state=open]:slide-in-from-bottom",
        )}
      >
        <DialogHeader className="text-left">
          <DialogTitle className="font-display text-headline-lg-mobile text-on-surface">
            Профиль подписки
          </DialogTitle>
        </DialogHeader>

        <ProfileSelector
          capabilities={capabilities}
          selectedTag={selectedTag}
          notice={notice}
          busy={busy}
          compact
          onSelect={onSelect}
        />
      </DialogContent>
    </Dialog>
  );
}
