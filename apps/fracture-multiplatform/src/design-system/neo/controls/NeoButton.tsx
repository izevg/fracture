import { cva, type VariantProps } from "class-variance-authority";

import { Button, type ButtonProps } from "@/shared/ui/action/button";
import { cn } from "@/shared/ui/utils";

const neoButtonVariants = cva(
  [
    "neo-hover-glow neo-active-press",
    "font-label-caps text-label-caps uppercase tracking-widest",
    "rounded-lg border shadow-none",
    "transition-colors duration-300 ease-out",
    "neo-focus-ring",
  ],
  {
    variants: {
      variant: {
        primary:
          "border-primary-fixed/30 bg-primary-fixed text-on-primary-fixed hover:bg-primary-fixed-dim hover:border-primary-fixed/50 neo-connected-glow-reduced",
        secondary:
          "border-secondary-fixed/30 bg-secondary-container text-on-secondary-container hover:bg-secondary-container/90 hover:border-secondary-fixed/50",
        ghost:
          "border-transparent bg-transparent text-on-surface-variant hover:bg-surface-container hover:text-primary-fixed hover:border-outline-variant/30",
        destructive:
          "border-error/30 bg-error-container text-on-error-container hover:bg-error-container/90 hover:border-error/50",
      },
      size: {
        default: "h-9 px-4 py-2",
        sm: "h-8 px-3 text-[10px]",
        lg: "h-10 px-8 text-xs",
        icon: "h-9 w-9 p-0",
      },
      wrap: {
        true: "h-auto whitespace-normal break-words text-center",
        false: "whitespace-nowrap",
      },
    },
    compoundVariants: [
      { wrap: true, size: "default", class: "min-h-9" },
      { wrap: true, size: "sm", class: "min-h-8" },
      { wrap: true, size: "lg", class: "min-h-10" },
      { wrap: true, size: "icon", class: "min-h-9" },
    ],
    defaultVariants: {
      variant: "primary",
      size: "default",
      wrap: false,
    },
  },
);

export type NeoButtonVariant = NonNullable<
  VariantProps<typeof neoButtonVariants>["variant"]
>;

export type NeoButtonSize = NonNullable<
  VariantProps<typeof neoButtonVariants>["size"]
>;

export interface NeoButtonProps
  extends Omit<ButtonProps, "variant" | "size">,
    VariantProps<typeof neoButtonVariants> {}

export function NeoButton({
  className,
  variant,
  size,
  wrap = false,
  asChild = false,
  ...props
}: NeoButtonProps) {
  return (
    <Button
      asChild={asChild}
      variant="ghost"
      size={size === "icon" ? "default" : size}
      className={cn(neoButtonVariants({ variant, size, wrap }), className)}
      {...props}
    />
  );
}
