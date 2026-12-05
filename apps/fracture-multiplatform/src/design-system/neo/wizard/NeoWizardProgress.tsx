import * as React from "react";

import { cn } from "@/shared/ui/utils";

export type NeoWizardProgressStepState = "complete" | "active" | "pending";

export interface NeoWizardProgressStep {
  label: string;
  state: NeoWizardProgressStepState;
  /** Step number shown when not complete. Ignored when `icon` is set. */
  stepNumber?: number;
  /** Custom node content (e.g. check icon for complete steps). */
  icon?: React.ReactNode;
}

export interface NeoWizardProgressProps extends React.HTMLAttributes<HTMLDivElement> {
  steps: NeoWizardProgressStep[];
  /** Fill percent (0–100) for the first connector segment. */
  progress?: number;
}

function StepNode({ step }: { step: NeoWizardProgressStep }) {
  const isComplete = step.state === "complete";
  const isActive = step.state === "active";

  return (
    <div className="relative z-10 flex min-w-0 flex-col items-center gap-2">
      <div
        className={cn(
          "relative flex size-8 items-center justify-center rounded-full font-code-sm text-code-sm",
          isComplete &&
            "bg-primary-fixed text-on-primary-fixed neo-connected-glow-reduced",
          isActive &&
            "border border-primary-fixed bg-surface text-primary-fixed neo-connected-glow-reduced",
          !isComplete &&
            !isActive &&
            "border border-outline-variant bg-surface text-on-surface-variant",
        )}
      >
        {step.icon ??
          (isComplete ? (
            <span className="font-code-sm text-code-sm">✓</span>
          ) : (
            <span>{step.stepNumber ?? "·"}</span>
          ))}
      </div>
      <span
        className={cn(
          "max-w-full text-center font-label-caps text-label-caps wrap-break-word",
          isComplete || isActive ? "text-primary-fixed" : "text-on-surface-variant",
        )}
      >
        {step.label}
      </span>
    </div>
  );
}

function Connector({
  filled,
  progress,
}: {
  filled: boolean;
  progress: number;
}) {
  return (
    <div
      className={cn(
        "relative mx-1.5 h-px flex-1 md:mx-4",
        filled ? "bg-primary-fixed/30" : "bg-outline-variant/50",
      )}
    >
      {filled ? (
        <div
          className="neo-wizard-progress-fill absolute inset-y-0 left-0"
          style={{ width: `${Math.min(100, Math.max(0, progress))}%` }}
        />
      ) : null}
    </div>
  );
}

export function NeoWizardProgress({
  steps,
  progress = 0,
  className,
  ...props
}: NeoWizardProgressProps) {
  return (
    <div
      className={cn(
        "flex w-full min-w-0 items-center justify-between border-b border-outline-variant/30 bg-surface-container/50 px-3 py-4 md:px-8",
        className,
      )}
      {...props}
    >
      {steps.map((step, index) => {
        const previous = index > 0 ? steps[index - 1] : null;
        const connectorFilled = previous?.state === "complete";
        const connectorProgress =
          previous?.state === "complete"
            ? 100
            : previous?.state === "active"
              ? progress
              : 0;
        return (
          <React.Fragment key={`${step.label}-${index}`}>
            {index > 0 ? (
              <Connector
                filled={connectorFilled || previous?.state === "active"}
                progress={connectorProgress}
              />
            ) : null}
            <StepNode step={step} />
          </React.Fragment>
        );
      })}
    </div>
  );
}
