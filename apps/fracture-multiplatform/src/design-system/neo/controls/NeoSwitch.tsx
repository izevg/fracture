import { cva, type VariantProps } from "class-variance-authority";
import * as React from "react";

import { cn } from "@/shared/ui/utils";

const trackVariants = cva(
  [
    "relative inline-flex shrink-0 cursor-pointer items-center rounded-full",
    "bg-surface-container-highest",
    "transition-[background-color,box-shadow] duration-300 ease-out",
    "neo-focus-ring-track",
    "peer-disabled:cursor-not-allowed peer-disabled:opacity-50",
    "after:absolute after:rounded-full after:bg-inverse-surface after:transition-transform after:duration-300 after:ease-out",
    "after:border after:border-outline-variant/30",
    "peer-checked:after:translate-x-full",
  ],
  {
    variants: {
      variant: {
        default: "peer-checked:bg-primary-fixed peer-checked:neo-connected-glow-reduced",
        tertiary:
          "peer-checked:bg-tertiary-fixed peer-checked:shadow-[0_0_15px_var(--neo-glow-tertiary-soft)]",
        error: "peer-checked:bg-error peer-checked:ring-2 peer-checked:ring-error/30",
      },
      size: {
        default: "h-6 w-11 after:left-[2px] after:top-[2px] after:h-5 after:w-5",
        sm: "h-5 w-9 after:left-[2px] after:top-[2px] after:h-4 after:w-4",
      },
    },
    defaultVariants: {
      variant: "default",
      size: "default",
    },
  },
);

export type NeoSwitchVariant = NonNullable<
  VariantProps<typeof trackVariants>["variant"]
>;

export type NeoSwitchSize = NonNullable<VariantProps<typeof trackVariants>["size"]>;

export interface NeoSwitchProps
  extends Omit<React.InputHTMLAttributes<HTMLInputElement>, "size" | "type">,
    VariantProps<typeof trackVariants> {
  onCheckedChange?: (checked: boolean) => void;
}

export const NeoSwitch = React.forwardRef<HTMLInputElement, NeoSwitchProps>(
  (
    {
      className,
      variant,
      size,
      checked,
      defaultChecked,
      onCheckedChange,
      onChange,
      onKeyDown,
      disabled,
      id,
      ...props
    },
    ref,
  ) => {
    const generatedId = React.useId();
    const inputId = id ?? generatedId;

    const handleChange = (event: React.ChangeEvent<HTMLInputElement>) => {
      onChange?.(event);
      onCheckedChange?.(event.target.checked);
    };

    const handleKeyDown = (event: React.KeyboardEvent<HTMLInputElement>) => {
      onKeyDown?.(event);
      if (event.defaultPrevented || disabled) {
        return;
      }
      if (event.key !== "Enter") {
        return;
      }
      event.preventDefault();
      if (checked !== undefined) {
        onCheckedChange?.(!checked);
        return;
      }
      event.currentTarget.click();
    };

    return (
      <label
        htmlFor={inputId}
        className={cn(
          "neo-switch relative inline-flex cursor-pointer items-center",
          disabled && "cursor-not-allowed opacity-50",
          className,
        )}
      >
        <input
          ref={ref}
          id={inputId}
          type="checkbox"
          role="switch"
          className="peer sr-only"
          checked={checked}
          defaultChecked={defaultChecked}
          disabled={disabled}
          onChange={handleChange}
          onKeyDown={handleKeyDown}
          {...props}
        />
        <span
          aria-hidden
          className={cn(trackVariants({ variant, size }))}
        />
      </label>
    );
  },
);

NeoSwitch.displayName = "NeoSwitch";
