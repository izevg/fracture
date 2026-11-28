// Semantic-release computes the next version and notes from commits that passed CI.
// Its push check is redirected to a temporary local repository in this process.
import { execFileSync } from "node:child_process";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import semanticRelease from "semantic-release";

const [output, branch = "main"] = process.argv.slice(2);
if (!output || !/^[A-Za-z0-9][A-Za-z0-9_/-]*$/.test(branch)) {
  throw new Error("usage: node plan.mjs <output.json> [branch]");
}
const notes = fileURLToPath(new URL("./notes.mjs", import.meta.url));
const scratch = await mkdtemp(join(tmpdir(), "fracture-semantic-"));
try {
  const remote = join(scratch, "repository.git");
  execFileSync("git", ["clone", "--quiet", "--bare", "--local", ".", remote], {
    stdio: "inherit",
  });
  const result = await semanticRelease({
    repositoryUrl: pathToFileURL(remote).href,
    branches: [branch],
    ci: false,
    dryRun: true,
    plugins: [
      ["@semantic-release/commit-analyzer", { preset: "angular" }],
      [notes, { preset: "angular" }],
    ],
  });
  const plan = result ? {
    version: result.nextRelease.version,
    sha: result.nextRelease.gitHead,
    notes: result.nextRelease.notes,
  } : null;
  await writeFile(resolve(output), JSON.stringify(plan) + "\n", "utf8");
} finally {
  await rm(scratch, { recursive: true, force: true });
}
