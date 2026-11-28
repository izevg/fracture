import type { ReactNode } from "react";
import * as React from "react";

import { useMergedRef } from "@/shared/ui/useMergedRef";
import { useRovingFocus } from "@/shared/ui/focus/rovingFocus";
import { cn } from "@/shared/ui/utils";

import type { NeoNavItem } from "./NeoBottomNav";

export interface NeoNavRailProps {
  items: NeoNavItem[];
  onItemSelect?: (id: string) => void;
  footerItems?: NeoNavItem[];
  brand?: ReactNode;
  className?: string;
  onArrowIntoContent?: () => void;
}

function RailLink({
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
      data-roving-item=""
      aria-current={item.active ? "page" : undefined}
      aria-label={item.label}
      onClick={() => onSelect?.(item.id)}
      className={cn(
        "neo-nav-pop neo-focus-ring group flex min-h-12 w-full min-w-12 flex-col items-center justify-center gap-1 rounded-lg p-2",
        footer && "active:scale-95!",
        item.active
          ? "neo-sidebar-active-shimmer border border-primary-fixed/20 bg-primary-container/10 text-primary-fixed neo-connected-glow-reduced"
          : "border border-transparent text-on-surface-variant hover:bg-surface-container hover:text-on-surface",
      )}
    >
      <span
        className={cn(
          "flex shrink-0 items-center justify-center [&_svg]:size-6",
          item.active && "neo-text-glow-primary",
        )}
      >
        {item.icon}
      </span>
      <span className="max-w-full truncate px-0.5 text-center font-label-caps text-label-caps uppercase tracking-widest">
        {item.label}
      </span>
    </button>
  );
}

export const NeoNavRail = React.forwardRef<HTMLElement, NeoNavRailProps>(
  ({ items, onItemSelect, footerItems, brand, className, onArrowIntoContent }, ref) => {
    const localRef = React.useRef<HTMLElement>(null);
    const setRef = useMergedRef(localRef, ref);
    const activeId =
      items.find((item) => item.active)?.id ??
      footerItems?.find((item) => item.active)?.id;

    useRovingFocus({
      containerRef: localRef,
      orientation: "vertical",
      activeId,
      onCrossEnd: onArrowIntoContent,
    });

    return (
      <nav
        ref={setRef}
        aria-label="Основная навигация"
        data-nav="rail"
        className={cn(
          "relative z-40 flex h-full w-[4.75rem] shrink-0 flex-col overflow-hidden border-r border-outline-variant/20 bg-surface-container-lowest",
          "pl-[env(safe-area-inset-left)] pb-[env(safe-area-inset-bottom)]",
          className,
        )}
      >
        {brand !== undefined && (
          <div className="flex h-16 min-w-0 items-center justify-center overflow-hidden border-b border-outline-variant/20 px-1">
            {brand}
          </div>
        )}

        <div className="flex flex-1 flex-col gap-1 px-1.5 py-3">
          {items.map((item) => (
            <RailLink key={item.id} item={item} onSelect={onItemSelect} />
          ))}
        </div>

        {footerItems && footerItems.length > 0 && (
          <div className="border-t border-outline-variant/20 p-1.5">
            {footerItems.map((item) => (
              <RailLink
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

NeoNavRail.displayName = "NeoNavRail";
