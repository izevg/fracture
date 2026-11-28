import { AlertTriangle } from "lucide-react";

import { cn } from "@/shared/ui/utils";

export interface UnsupportedReasonProps {
  warnings?: string[];
  skipped_errors?: string[];
  compact?: boolean;
  className?: string;
}

export function UnsupportedReason({
  warnings = [],
  skipped_errors = [],
  compact = false,
  className,
}: UnsupportedReasonProps) {
  const items = [...warnings, ...skipped_errors].filter(Boolean);

  if (items.length === 0) {
    return null;
  }

  return (
    <div
      role="note"
      className={cn(
        "rounded-md border border-amber-500/40 bg-amber-500/10 text-amber-950 dark:text-amber-100",
        compact ? "p-2 text-xs" : "p-3 text-sm",
        className,
      )}
    >
      <div className={cn("flex gap-2", compact ? "items-start" : "items-center")}>
        <AlertTriangle
          className={cn("shrink-0 text-amber-600 dark:text-amber-300", compact ? "size-3.5" : "size-4")}
          aria-hidden
        />
        <div className="min-w-0 space-y-1">
          {items.map((item) => (
            <p key={item} className="break-words">
              {item}
            </p>
          ))}
        </div>
      </div>
    </div>
  );
}
