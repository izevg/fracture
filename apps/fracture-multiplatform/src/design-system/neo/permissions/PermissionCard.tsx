import { CircleAlert, CircleCheck, ShieldAlert } from "lucide-react";
import type { ReactNode } from "react";

import { cn } from "@/shared/ui/utils";

import { NeoButton } from "../controls/NeoButton";

export type PermissionCardVariant = "desktop" | "mobile" | "tablet" | "tv";
export type PermissionStatus = "granted" | "required" | "restricted";

export interface PermissionCardProps {
  title: ReactNode;
  description?: ReactNode;
  status: PermissionStatus;
  variant?: PermissionCardVariant;
  action?: {
    label: ReactNode;
    onClick: () => void;
    disabled?: boolean;
  };
  className?: string;
}

const badgeStyles = {
  granted: {
    label: "Выдано",
    icon: CircleCheck,
    className: "border-primary-fixed/40 bg-primary-container/15 text-primary-fixed",
  },
  required: {
    label: "Требуется",
    icon: CircleAlert,
    className: "border-outline-variant/40 bg-surface-container-highest text-on-surface-variant",
  },
  restricted: {
    label: "Ограничено",
    icon: ShieldAlert,
    className: "border-error/40 bg-error-container/25 text-error",
  },
};

const cardStyles: Record<PermissionCardVariant, string> = {
  desktop: "flex-wrap items-center justify-between rounded-lg bg-surface-container-low p-4",
  mobile: "flex-col rounded-xl bg-surface-container/85 p-4",
  tablet: "flex-wrap items-center justify-between rounded-xl bg-surface-container/85 p-5",
  tv: "flex-wrap items-center justify-between rounded-xl bg-[var(--tv-surface-elevated)] p-5",
};

export function PermissionCard({ title, description, status, variant = "desktop", action, className }: PermissionCardProps) {
  const badge = badgeStyles[status];
  const StatusIcon = badge.icon;
  const isTv = variant === "tv";

  return (
    <article className={cn(
      "flex min-w-0 gap-3 border",
      cardStyles[variant],
      isTv ? "border-[color:var(--tv-border-crisp)]" : "border-outline-variant/40",
      status === "granted" && "border-primary-fixed/45",
      className,
    )}>
      <div className="min-w-0 flex-1 space-y-1">
        <div className="flex flex-wrap items-center gap-2">
          <h2 className={cn("wrap-anywhere text-on-surface", variant === "mobile" ? "font-body text-body-md" : "font-headline text-headline-sm")}>
            {title}
          </h2>
          <span className={cn(
            "inline-flex items-center gap-1 rounded-full border px-2 py-0.5 font-label uppercase",
            isTv ? "text-[length:var(--tv-text-min)]" : "text-label-caps",
            badge.className,
          )}>
            <StatusIcon aria-hidden="true" className="size-3 shrink-0" />
            {status === "required" && variant === "desktop" ? "Требуются права" : badge.label}
          </span>
        </div>
        {description != null && (
          <p className={cn("font-body wrap-anywhere text-on-surface-variant", isTv ? "text-base" : "text-body-sm")}>
            {description}
          </p>
        )}
      </div>
      {action && (
        <NeoButton
          type="button"
          variant={status === "granted" ? "ghost" : "secondary"}
          size={isTv ? "lg" : "default"}
          className={cn(
            variant === "mobile" && "w-full",
            isTv && "font-body text-base normal-case tracking-normal",
            status === "granted" && "border-outline-variant/45 bg-surface-container-high text-on-surface",
          )}
          onClick={action.onClick}
          disabled={action.disabled}
          wrap
        >
          {action.label}
        </NeoButton>
      )}
    </article>
  );
}
