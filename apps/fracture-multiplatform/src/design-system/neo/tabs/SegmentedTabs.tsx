import type { AriaAttributes, KeyboardEvent, ReactNode } from "react";

import { nextRovingIndex } from "@/shared/ui/focus/rovingFocus";
import { cn } from "@/shared/ui/utils";

export interface SegmentedTab<Value extends string = string> {
  value: Value;
  label: ReactNode;
  count?: number;
  id?: string;
  panelId?: string;
}

export interface SegmentedTabsProps<Value extends string = string>
  extends Pick<AriaAttributes, "aria-label" | "aria-labelledby"> {
  options: readonly SegmentedTab<Value>[];
  value: NoInfer<Value>;
  onValueChange: (value: NoInfer<Value>) => void;
  className?: string;
}

export function SegmentedTabs<Value extends string>({
  options,
  value,
  onValueChange,
  className,
  ...aria
}: SegmentedTabsProps<Value>) {
  const selectedIndex = options.findIndex((option) => option.value === value);

  function onTabKeyDown(event: KeyboardEvent<HTMLButtonElement>, index: number) {
    const { key, currentTarget } = event;
    let nextIndex: number;
    switch (key) {
      case "ArrowLeft":
        nextIndex = nextRovingIndex(index, -1, options.length);
        break;
      case "ArrowRight":
        nextIndex = nextRovingIndex(index, 1, options.length);
        break;
      case "Home":
        nextIndex = 0;
        break;
      case "End":
        nextIndex = options.length - 1;
        break;
      default:
        return;
    }

    event.preventDefault();
    const tabs = currentTarget.parentElement?.querySelectorAll<HTMLButtonElement>('[role="tab"]');
    tabs?.[nextIndex]?.focus();
    const tab = options[nextIndex];
    if (tab && tab.value !== value) {
      onValueChange(tab.value);
    }
  }

  return (
    <div
      role="tablist"
      className={cn("inline-flex max-w-full min-w-0 flex-wrap gap-1 rounded-lg border border-outline-variant/40 bg-surface-container-lowest p-1", className)}
      {...aria}
    >
      {options.map(({ value: optionValue, label, count, id, panelId }, index) => {
        const selected = index === selectedIndex;
        return (
          <button
            key={optionValue}
            id={id}
            type="button"
            role="tab"
            aria-selected={selected}
            aria-controls={panelId}
            tabIndex={index === Math.max(selectedIndex, 0) ? 0 : -1}
            onClick={() => {
              if (!selected) onValueChange(optionValue);
            }}
            onKeyDown={(event) => onTabKeyDown(event, index)}
            className={cn(
              "neo-focus-ring min-h-[44px] flex-auto rounded-md border px-2 py-1.5 text-center font-label text-label-caps break-normal whitespace-nowrap uppercase transition-colors duration-tab ease-emil focus-visible:relative focus-visible:z-10",
              selected
                ? "border-primary-fixed/50 bg-primary-container/15 text-primary-fixed"
                : "border-transparent text-on-surface-variant hover:bg-surface-container hover:text-on-surface",
            )}
          >
            {label}{count !== undefined ? ` · ${count}` : null}
          </button>
        );
      })}
    </div>
  );
}
