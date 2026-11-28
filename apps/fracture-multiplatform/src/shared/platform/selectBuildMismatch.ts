import type { BuildInfo } from "@/types";

export type BuildMismatch =
  | { kind: "match" }
  | { kind: "mismatch"; app: BuildInfo; service: BuildInfo }
  | { kind: "unknown" };

/** Pure comparison of typed builds; any missing side means we cannot tell. */
export function selectBuildMismatch(
  appBuild: BuildInfo | null | undefined,
  serviceBuild: BuildInfo | null | undefined,
): BuildMismatch {
  if (!appBuild || !serviceBuild) {
    return { kind: "unknown" };
  }
  if (
    appBuild.version === serviceBuild.version &&
    appBuild.git_sha === serviceBuild.git_sha
  ) {
    return { kind: "match" };
  }
  return { kind: "mismatch", app: appBuild, service: serviceBuild };
}

/** `1.0.6 (b6eaed8)`; sha shortened to 7 chars. */
export function formatBuild(build: BuildInfo): string {
  return `${build.version} (${build.git_sha.slice(0, 7)})`;
}
