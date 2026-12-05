import type { ReactNode } from "react";
import * as React from "react";

import { ScrollArea } from "@/shared/ui/surface/scroll-area";
import { cn } from "@/shared/ui/utils";

export type NeoScreenFrameLayout = "stack" | "split";
export type NeoScreenFrameNavPlacement = "bottom" | "rail" | "none";

export interface NeoScreenFrameProps
  extends Omit<React.HTMLAttributes<HTMLDivElement>, "title"> {
  /** Sticky app-bar title. Ignored when `header` is provided. */
  title?: ReactNode;
  /** Trailing header controls (profile, menu, etc.). */
  actions?: ReactNode;
  /** Fully custom header; replaces the built-in sticky app bar. */
  header?: ReactNode;
  /** Bottom slot — typically `<NeoBottomNav />`. */
  bottom?: ReactNode;
  /** Footer beneath the canvas and any rail, such as a TV D-pad hint bar. */
  footer?: ReactNode;
  /** Left rail — typically `<NeoNavRail />`. Used when `navPlacement` is `rail`. */
  rail?: ReactNode;
  /**
   * Chrome placement. Defaults: `rail` if `rail` is set, else `bottom` if
   * `bottom` is set, else `none` (desktop screens).
   */
  navPlacement?: NeoScreenFrameNavPlacement;
  /** `stack`: vertical column; `split`: `md:flex-row` content canvas from design refs. */
  layout?: NeoScreenFrameLayout;
  mainClassName?: string;
  mainRef?: React.Ref<HTMLElement>;
  /** React keydown on `<main>` (bubbled from content controls). */
  onMainKeyDown?: React.KeyboardEventHandler<HTMLElement>;
  children: ReactNode;
}

function DefaultHeader({ title, actions }: { title?: ReactNode; actions?: ReactNode }) {
  return (
    <header className="sticky top-0 z-50 w-full border-b border-outline-variant/35 bg-surface/85 backdrop-blur-md">
      <div className="flex h-16 w-full items-center justify-between px-container-padding py-unit">
        <div className="flex min-w-0 flex-1 items-center gap-2">
          {title !== undefined &&
            (typeof title === "string" ? (
              <h1
                tabIndex={-1}
                data-screen-heading=""
                className="truncate font-headline text-headline-lg-mobile text-on-surface md:text-headline-lg"
              >
                {title}
              </h1>
            ) : (
              title
            ))}
        </div>
        {actions !== undefined ? (
          <div className="flex shrink-0 items-center gap-2">{actions}</div>
        ) : null}
      </div>
    </header>
  );
}

export const NeoScreenFrame = React.forwardRef<HTMLDivElement, NeoScreenFrameProps>(
  (
    {
      title,
      actions,
      header,
      bottom,
      footer,
      rail,
      navPlacement,
      layout = "stack",
      className,
      mainClassName,
      mainRef,
      onMainKeyDown,
      children,
      ...props
    },
    ref,
  ) => {
    const showDefaultHeader = header === undefined && (title !== undefined || actions !== undefined);
    const placement: NeoScreenFrameNavPlacement =
      navPlacement ?? (rail ? "rail" : bottom ? "bottom" : "none");

    const canvas = (
      <>
        {header}
        {showDefaultHeader ? <DefaultHeader title={title} actions={actions} /> : null}

        <ScrollArea className="min-h-0 min-w-0 flex-1">
          <main
            ref={mainRef}
            onKeyDown={onMainKeyDown}
            data-tv-content=""
            className={cn(
              "relative z-10 mx-auto flex min-h-full w-full min-w-0 max-w-full flex-col gap-grid-gutter",
              "px-4 md:px-container-padding",
              "pt-4 md:pt-stack-gap",
              placement === "none" ? "pb-6 md:pb-stack-gap" : "pb-4",
              layout === "split" && "md:flex-row md:gap-6",
              mainClassName,
            )}
          >
            {children}
          </main>
        </ScrollArea>

        {placement === "bottom" ? bottom : null}
      </>
    );

    return (
      <div
        ref={ref}
        className={cn(
          "flex min-h-0 flex-1 flex-col overflow-hidden",
          className,
        )}
        {...props}
      >
        {placement === "rail" ? (
          <div className="neo-screen-rail-layout flex min-h-0 flex-1 overflow-hidden">
            {rail}
            <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
              {canvas}
            </div>
          </div>
        ) : (
          canvas
        )}
        {footer}
      </div>
    );
  },
);

NeoScreenFrame.displayName = "NeoScreenFrame";
