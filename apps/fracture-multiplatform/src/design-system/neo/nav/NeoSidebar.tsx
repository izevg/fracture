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
  footer = false,
}: {
  item: NeoNavItem;
  onSelect?: (id: string) => void;
  footer?: boolean;
}) {
  return (
    <button
      type="button"
      aria-current={item.active ? "page" : undefined}
      aria-label={item.label}
      title={item.label}
      onClick={() => onSelect?.(item.id)}
      className={cn(
        "neo-nav-pop neo-focus-ring group flex w-full items-center rounded-lg p-3",
        footer && "active:scale-95!",
        item.active
          ? "neo-sidebar-active-shimmer border border-primary-fixed/20 bg-primary-container/10 text-primary-fixed neo-connected-glow-reduced"
          : "border border-transparent text-on-surface-variant hover:bg-surface-container hover:text-on-surface",
      )}
    >
      <span
        className={cn(
          "flex shrink-0 items-center justify-center transition-transform duration-300 group-hover:scale-110 [&_svg]:size-6",
          item.active && "neo-text-glow-primary",
        )}
      >
        {item.icon}
      </span>
      <span className="ml-4 hidden font-label-caps text-label-caps uppercase tracking-widest lg:block">
        {item.label}
      </span>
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
          "relative z-40 flex h-full w-20 shrink-0 flex-col overflow-hidden border-r border-outline-variant/20 bg-surface-container-lowest transition-all duration-300 lg:w-60",
          className,
        )}
      >
        {brand !== undefined && (
          <div className="flex h-20 min-w-0 items-center justify-center overflow-hidden border-b border-outline-variant/20 px-2 lg:px-4">
            {brand}
          </div>
        )}

        <div className="flex flex-1 flex-col gap-2 px-3 py-6">
          {items.map((item) => (
            <NeoSidebarLink key={item.id} item={item} onSelect={onItemSelect} />
          ))}
        </div>

        {footerItems && footerItems.length > 0 && (
          <div className="mb-4 border-t border-outline-variant/20 p-3">
            {footerItems.map((item) => (
              <NeoSidebarLink
                key={item.id}
                item={item}
                onSelect={onItemSelect}
                footer
              />
            ))}
          </div>
        )}
      </nav>
    );
  },
);

NeoSidebar.displayName = "NeoSidebar";
