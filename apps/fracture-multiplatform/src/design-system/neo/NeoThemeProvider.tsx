import { useEffect, type ReactNode } from "react";

import { cn } from "@/shared/ui/utils";

const NEO_VORTEX_ROOT_CLASS = "neo-vortex";

export type NeoThemeProviderProps = {
  children: ReactNode;
  className?: string;
};

/**
 * App-layer Neo-Vortex theme root: forces dark visual mode on `html`,
 * applies the `neo-vortex` scoping class, and provides the semantic font stack.
 */
export function NeoThemeProvider({ children, className }: NeoThemeProviderProps) {
  useEffect(() => {
    const root = document.documentElement;
    root.classList.add("dark");
    root.style.colorScheme = "dark";

    return () => {
      root.classList.remove("dark");
      root.style.colorScheme = "";
    };
  }, []);

  return (
    <div
      className={cn(
        NEO_VORTEX_ROOT_CLASS,
        "h-full min-h-0 w-full bg-transparent font-neo-body text-on-surface antialiased",
        className,
      )}
    >
      {children}
    </div>
  );
}
