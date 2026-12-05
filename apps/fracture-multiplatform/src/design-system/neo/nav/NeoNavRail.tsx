import type { ReactNode } from "react";
import * as React from "react";

import { useMergedRef } from "@/shared/ui/useMergedRef";
import { useRovingFocus } from "@/shared/ui/focus/rovingFocus";
import { cn } from "@/shared/ui/utils";

import type { NeoNavItem } from "./NeoBottomNav";

export type NeoNavRailVariant = "tablet" | "tv";

export interface NeoNavRailProps {
  items: NeoNavItem[];
  onItemSelect?: (id: string) => void;
  footerItems?: NeoNavItem[];
  brand?: ReactNode;
  className?: string;
  onArrowIntoContent?: () => void;
  variant?: NeoNavRailVariant;
}

function RailLink({
  item,
  onSelect,
  variant,
}: {
  item: NeoNavItem;
  onSelect?: (id: string) => void;
  variant: NeoNavRailVariant;
}) {
  const isTv = variant === "tv";
  return (
    <button
      type="button"
      data-roving-item=""
      aria-current={item.active ? "page" : undefined}
      aria-label={item.label}
      title={item.label}
      onClick={() => onSelect?.(item.id)}
      className={cn(
        "neo-nav-pop neo-focus-ring flex w-full min-w-0 items-center rounded-lg border",
        isTv
          ? "min-h-[56px] gap-3 px-4 py-2 text-left font-body text-base"
          : "min-h-[52px] flex-col justify-center gap-1 py-2 text-center font-label text-label-caps tracking-normal uppercase",
        item.active
          ? cn("bg-primary-container/15 text-primary-fixed", isTv ? "border-primary-fixed/60" : "border-primary-fixed/50")
          : "border-transparent text-on-surface-variant hover:bg-surface-container-low hover:text-on-surface",
      )}
    >
      <span className="flex shrink-0 items-center justify-center [&_svg]:size-5" aria-hidden="true">
        {item.icon}
      </span>
      <span className={isTv ? "min-w-0 wrap-anywhere" : "max-w-full truncate"}>{item.label}</span>
    </button>
  );
}

export const NeoNavRail = React.forwardRef<HTMLElement, NeoNavRailProps>(
  ({ items, onItemSelect, footerItems, brand, className, onArrowIntoContent, variant = "tablet" }, ref) => {
    const isTv = variant === "tv";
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
        aria-label={isTv ? "Навигация Android TV" : "Основная навигация"}
        data-nav="rail"
        data-variant={variant}
        className={cn(
          "relative z-40 flex shrink-0 flex-col gap-3 bg-surface-container-lowest",
          isTv
            ? "w-[220px] self-start rounded-xl border border-outline/45 p-3"
            : "h-full w-20 overflow-y-auto border-r border-outline-variant/35 px-2 py-4 pl-[max(0.5rem,env(safe-area-inset-left))] pb-[max(1rem,env(safe-area-inset-bottom))]",
          className,
        )}
      >
        <div className={cn(
          "flex min-w-0 shrink-0 items-center",
          isTv ? "gap-3 border-b border-outline-variant/35 px-3 py-2" : "justify-center",
        )}>
          {brand === undefined ? (
            <>
              <span aria-hidden="true" className={cn(
                "grid shrink-0 place-items-center rounded-lg border border-primary-fixed/50 bg-surface-container-high font-display font-bold text-primary-fixed",
                isTv ? "size-9" : "size-10",
              )}>
                F
              </span>
              {isTv && <span className="font-code text-base tracking-widest text-on-surface">FRACTURE</span>}
            </>
          ) : brand}
        </div>

        <div className="flex shrink-0 grow flex-col gap-2">
          {items.map((item) => (
            <RailLink key={item.id} item={item} onSelect={onItemSelect} variant={variant} />
          ))}
        </div>

        {footerItems && footerItems.length > 0 && (
          <div className="flex shrink-0 flex-col gap-2 border-t border-outline-variant/35 pt-3">
            {footerItems.map((item) => (
              <RailLink
                key={item.id}
                item={item}
                onSelect={onItemSelect}
                variant={variant}
              />
            ))}
          </div>
        )}
      </nav>
    );
  },
);

NeoNavRail.displayName = "NeoNavRail";
