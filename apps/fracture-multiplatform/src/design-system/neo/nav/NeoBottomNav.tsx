import type { ReactNode } from "react";
import * as React from "react";

import { useMergedRef } from "@/shared/ui/useMergedRef";
import { useRovingFocus } from "@/shared/ui/focus/rovingFocus";
import { cn } from "@/shared/ui/utils";

export interface NeoNavItem {
  id: string;
  label: string;
  icon: ReactNode;
  active: boolean;
}

export interface NeoBottomNavProps {
  items: NeoNavItem[];
  onItemSelect?: (id: string) => void;
  className?: string;
}

export const NeoBottomNav = React.forwardRef<HTMLElement, NeoBottomNavProps>(
  ({ items, onItemSelect, className }, ref) => {
    const localRef = React.useRef<HTMLElement>(null);
    const setRef = useMergedRef(localRef, ref);
    const activeId = items.find((item) => item.active)?.id;

    useRovingFocus({
      containerRef: localRef,
      orientation: "horizontal",
      activeId,
    });

    return (
      <nav
        ref={setRef}
        aria-label="Основная навигация"
        data-nav="bottom"
        className={cn(
          "z-50 w-full shrink-0 rounded-t-xl border-t border-primary-fixed/10 bg-surface-container-lowest/80 shadow-[0_-10px_40px_rgba(0,0,0,0.5)] backdrop-blur-2xl",
          "pl-[env(safe-area-inset-left)] pr-[env(safe-area-inset-right)]",
          className,
        )}
      >
        <div className="flex w-full items-center justify-around px-2 pb-[calc(env(safe-area-inset-bottom,0px)+0.5rem)] pt-1">
          {items.map((item) => (
            <button
              key={item.id}
              type="button"
              data-roving-item=""
              aria-current={item.active ? "page" : undefined}
              aria-label={item.label}
              onClick={() => onItemSelect?.(item.id)}
              className={cn(
                "neo-nav-pop neo-focus-ring flex min-h-12 min-w-12 flex-1 flex-col items-center justify-center gap-0.5 rounded-lg px-1 py-1",
                item.active
                  ? "bg-primary-container/10 text-primary-fixed neo-connected-glow-reduced"
                  : "text-on-surface-variant/60 hover:text-primary-fixed",
              )}
            >
              <span
                className={cn(
                  "flex items-center justify-center [&_svg]:size-6",
                  item.active && "neo-text-glow-primary",
                )}
              >
                {item.icon}
              </span>
              <span className="max-w-full truncate font-label-caps text-label-caps uppercase tracking-widest">
                {item.label}
              </span>
            </button>
          ))}
        </div>
      </nav>
    );
  },
);

NeoBottomNav.displayName = "NeoBottomNav";
