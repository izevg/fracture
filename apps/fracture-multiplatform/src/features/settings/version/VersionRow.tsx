import { formatBuild } from "@/shared/platform/selectBuildMismatch";
import type { BuildInfo } from "@/types";

export interface VersionRowProps {
  appBuild: BuildInfo | null;
  serviceBuild: BuildInfo | null;
}

/** Read-only «App X · Service Y» line; service part degrades to «unavailable». */
export function VersionRow({ appBuild, serviceBuild }: VersionRowProps) {
  const app = appBuild ? formatBuild(appBuild) : "unavailable";
  const service = serviceBuild ? formatBuild(serviceBuild) : "unavailable";
  return (
    <div data-testid="version-row">
      <dt className="text-on-surface-variant">Версия</dt>
      <dd>
        <code className="text-xs text-on-surface">
          {`App ${app} · Service ${service}`}
        </code>
      </dd>
    </div>
  );
}
