import { NeoBadge } from "@/design-system/neo";
import { cn } from "@/shared/ui/utils";

export type CapabilityBadgeVariant = "transport" | "security" | "flow" | "protocol";

export interface CapabilityBadgeProps {
  variant: CapabilityBadgeVariant;
  value: string;
  className?: string;
}

export function CapabilityBadge({ variant, value, className }: CapabilityBadgeProps) {
  const neoVariant =
    variant === "protocol" || variant === "transport" || variant === "flow"
      ? "protocol"
      : variant === "security"
        ? "default"
        : "default";

  return (
    <NeoBadge variant={neoVariant} className={cn(className)}>
      {value}
    </NeoBadge>
  );
}
