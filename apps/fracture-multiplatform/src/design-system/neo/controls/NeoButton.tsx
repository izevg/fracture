import { cva, type VariantProps } from "class-variance-authority";
import { Children } from "react";

import { Button, type ButtonProps } from "@/shared/ui/action/button";
import { cn } from "@/shared/ui/utils";

const neoButtonVariants = cva(
  [
    "font-label-caps text-label-caps uppercase tracking-widest",
    "max-w-full min-w-0 rounded-md border shadow-none [&_svg]:shrink-0",
    "transition-[scale,background-color,border-color,color] motion-safe:active:scale-[0.97]",
    "[transition-duration:var(--neo-motion-press),var(--neo-motion-hover),var(--neo-motion-hover),var(--neo-motion-hover)]",
    "[transition-timing-function:ease-out,var(--neo-ease-emil),var(--neo-ease-emil),var(--neo-ease-emil)]",
    "neo-focus-ring",
  ],
  {
    variants: {
      variant: {
        primary:
          "border-primary-fixed/30 bg-primary-fixed text-on-primary-fixed hover:bg-primary-fixed-dim hover:border-primary-fixed/50",
        secondary:
          "border-secondary-fixed/30 bg-secondary-container text-on-secondary-container hover:bg-secondary-container/90 hover:border-secondary-fixed/50",
        ghost:
          "border-transparent bg-transparent text-on-surface-variant hover:bg-surface-container hover:text-primary-fixed hover:border-outline-variant/30",
        destructive:
          "border-error/30 bg-error-container text-on-error-container hover:bg-error-container/90 hover:border-error/50",
      },
      size: {
        default: "min-h-[44px] px-4 py-2",
        sm: "min-h-[44px] px-3 py-2 text-[10px]",
        lg: "min-h-[56px] px-6 py-2 text-xs",
        icon: "size-11 p-0",
      },
      wrap: {
        true: "h-auto whitespace-normal wrap-anywhere break-words text-center",
        false: "overflow-hidden text-ellipsis whitespace-nowrap [&>span]:truncate",
      },
    },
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
  children,
  ...props
}: NeoButtonProps) {
  return (
    <Button
      asChild={asChild}
      variant={null}
      size={null}
      className={cn(neoButtonVariants({ variant, size, wrap }), className)}
      {...props}
    >
      {asChild || wrap ? children : Children.map(children, (child) => (
        typeof child === "string" || typeof child === "number" ? <span>{child}</span> : child
      ))}
    </Button>
  );
}
