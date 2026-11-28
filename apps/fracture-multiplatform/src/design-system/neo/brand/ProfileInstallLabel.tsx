import { cn } from "@/shared/ui/utils";

export interface ProfileInstallLabelProps {
  /** Profile display name; when omitted, shows the generic save label. */
  profileName?: string | null;
  className?: string;
}

/** Install CTA label with truncated profile name + full title for a11y/tooltip. */
export function ProfileInstallLabel({
  profileName,
  className,
}: ProfileInstallLabelProps) {
  if (!profileName) {
    return <>Сохранить подписку и профиль</>;
  }

  const fullLabel = `Сохранить профиль «${profileName}»`;

  return (
    <span
      title={fullLabel}
      className={cn(
        "inline-flex max-w-full min-w-0 items-baseline justify-center",
        className,
      )}
    >
      <span className="shrink-0">Сохранить профиль «</span>
      <span className="min-w-0 truncate">{profileName}</span>
      <span className="shrink-0">»</span>
    </span>
  );
}
