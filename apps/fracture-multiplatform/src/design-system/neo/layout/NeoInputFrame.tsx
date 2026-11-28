import * as React from "react";

import { Input } from "@/shared/ui/form/input";
import { Label } from "@/shared/ui/form/label";
import { cn } from "@/shared/ui/utils";

export interface NeoInputFrameProps
  extends React.ComponentProps<typeof Input> {
  label?: string;
  frameClassName?: string;
}

export const NeoInputFrame = React.forwardRef<
  HTMLInputElement,
  NeoInputFrameProps
>(({ className, frameClassName, label, id, ...props }, ref) => {
  const generatedId = React.useId();
  const inputId = id ?? (label ? generatedId : undefined);

  return (
    <div className={cn("min-w-0 space-y-1.5", className)}>
      {label ? (
        <Label
          htmlFor={inputId}
          className="font-label-caps text-label-caps uppercase tracking-widest text-on-surface-variant"
        >
          {label}
        </Label>
      ) : null}
      <div
        className={cn(
          "neo-focus-neon min-w-0 rounded-lg border border-outline-variant/30 bg-surface-container-low p-px",
          frameClassName,
        )}
      >
        <Input
          ref={ref}
          id={inputId}
          className={cn(
            "h-9 min-w-0 border-0 bg-surface-container text-on-surface shadow-none",
            "font-code-sm text-code-sm placeholder:text-on-surface-variant/40",
            "focus-visible:border-primary-fixed/50 focus-visible:ring-1 focus-visible:ring-primary-fixed/50 focus-visible:ring-offset-0",
            props.type === "url" && "break-all",
          )}
          {...props}
        />
      </div>
    </div>
  );
});

NeoInputFrame.displayName = "NeoInputFrame";
