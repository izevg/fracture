import { createHash } from "node:crypto";
import { posix } from "node:path";
import { parseArgs } from "node:util";

const { values } = parseArgs({
  options: { mutate: { type: "string", short: "m" } },
  strict: false,
});
const patterns = values.mutate?.split(",").filter(Boolean) ?? [];
// Hookah passes plain file paths. Preserve the spelling and order of manual patterns.
const targets = patterns.some((pattern) => /[!*?[\]{}():\\]/.test(pattern))
  ? patterns
  : [...new Set(patterns.map((pattern) => posix.normalize(pattern)))].sort();
const targetKey = createHash("sha256").update(JSON.stringify(targets)).digest("hex");

export default {
  testRunner: "vitest",
  plugins: ["@stryker-mutator/vitest-runner"],
  vitest: { configFile: "./vite.config.ts" },
  ignorePatterns: ["/reports"],
  // Stryker carries out-of-scope mutants from its previous incremental report.
  ...(targets.length > 0 && {
    incrementalFile: `reports/stryker-incremental/${targetKey}.json`,
  }),
};
