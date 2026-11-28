// The planner's bare repository is temporary. Release notes link to GitHub.
import { generateNotes as writeNotes } from "@semantic-release/release-notes-generator";

export function generateNotes(config, context) {
  return writeNotes(config, {
    ...context,
    options: {
      ...context.options,
      repositoryUrl: "https://github.com/izevg/fracture.git",
    },
  });
}
