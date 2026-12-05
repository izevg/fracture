import type { ReactNode } from "react";
import * as React from "react";

import { cn } from "@/shared/ui/utils";

import type { NeoNavItem } from "./NeoBottomNav";

export interface NeoSidebarProps {
  items: NeoNavItem[];
  onItemSelect?: (id: string) => void;
  /** Brand mark shown in the header area (icon or logo). */
  brand?: ReactNode;
  /** Optional secondary links rendered above the footer divider. */
  footerItems?: NeoNavItem[];
  className?: string;
}

function NeoSidebarLink({
  item,
  onSelect,
}: {
  item: NeoNavItem;
  onSelect?: (id: string) => void;
}) {
  return (
    <button
      type="button"
      aria-current={item.active ? "page" : undefined}
      aria-label={item.label}
      title={item.label}
      onClick={() => onSelect?.(item.id)}
      className={cn(
        "neo-nav-pop neo-focus-ring flex min-h-[44px] w-full items-center gap-3 rounded-lg border px-3 py-2 text-left font-body text-body-md",
        item.active
          ? "border-primary-fixed/50 bg-primary-container/15 text-primary-fixed"
          : "border-transparent text-on-surface-variant hover:bg-surface-container hover:text-on-surface",
      )}
    >
      <span className="flex shrink-0 items-center justify-center [&_svg]:size-5" aria-hidden="true">
        {item.icon}
      </span>
      <span className="min-w-0 wrap-anywhere">{item.label}</span>
    </button>
  );
}

export const NeoSidebar = React.forwardRef<HTMLElement, NeoSidebarProps>(
  ({ items, onItemSelect, brand, footerItems, className }, ref) => {
    return (
      <nav
        ref={ref}
        aria-label="Боковая навигация"
        className={cn(
          "relative z-40 flex h-full w-60 shrink-0 flex-col overflow-hidden border-r border-outline-variant/35 bg-surface-container-lowest",
          className,
        )}
      >
        {brand !== undefined && (
          <div className="flex h-20 min-w-0 items-center justify-center overflow-hidden border-b border-outline-variant/35 px-4">
            {brand}
          </div>
        )}

        <div className="flex flex-1 flex-col gap-1.5 p-4">
          {items.map((item) => (
            <NeoSidebarLink key={item.id} item={item} onSelect={onItemSelect} />
          ))}
        </div>

        {footerItems && footerItems.length > 0 && (
          <div className="flex flex-col gap-1.5 border-t border-outline-variant/35 p-4">
            {footerItems.map((item) => (
              <NeoSidebarLink
                key={item.id}
                item={item}
                onSelect={onItemSelect}
              />
            ))}
          </div>
        )}
      </nav>
    );
  },
);

NeoSidebar.displayName = "NeoSidebar";
