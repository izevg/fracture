"""Rehearse version and notes generation using local Git data and no credentials."""

import json
import os
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory

PLANNER = Path(__file__).resolve().parents[1] / "plan.mjs"


def rehearse(root):
    repo = root / "source"
    repo.mkdir()

    def git(*args):
        return subprocess.check_output(["git", *args], cwd=repo, text=True).strip()

    def plan(name, env=None):
        out = root / name
        subprocess.run(["node", PLANNER, out], cwd=repo, env=env, check=True)
        return json.loads(out.read_text())

    # Arrange a clean main branch with a stable tag and a fix that passed CI.
    git("init", "-q", "-b", "main")
    git("config", "user.name", "Test")
    git("config", "user.email", "test@example.invalid")
    git("commit", "-q", "--allow-empty", "-m", "feat: baseline")
    git("tag", "v1.2.3")
    git("commit", "-q", "--allow-empty", "-m", "fix: preserve release settings")
    revision = git("rev-parse", "HEAD")
    event = root / "event.json"
    event.write_text("{}\n")

    patch = plan("patch.json", {
        **os.environ,
        "GITHUB_ACTIONS": "true",
        "GITHUB_EVENT_NAME": "workflow_run",
        "GITHUB_REF": "refs/heads/main",
        "GITHUB_SHA": revision,
        "GITHUB_EVENT_PATH": str(event),
    })

    assert patch["version"] == "1.2.4", patch
    assert patch["sha"] == revision
    assert "preserve release settings" in patch["notes"]
    assert "https://github.com/izevg/fracture/compare/v1.2.3...v1.2.4" in patch["notes"]
    assert git("tag", "--list") == "v1.2.3"

    git("tag", "v1.2.4")
    git("commit", "-q", "--allow-empty", "-m", "docs: documentation only")

    assert plan("docs.json") is None

    git("commit", "-q", "--allow-empty", "-m", "feat: change settings format",
        "-m", "BREAKING CHANGE: replace the obsolete settings format")

    breaking = plan("breaking.json")

    assert breaking["version"] == "2.0.0"
    assert "BREAKING CHANGES" in breaking["notes"]


if __name__ == "__main__":
    with TemporaryDirectory(prefix="fracture-semrel-test-") as scratch:
        rehearse(Path(scratch))
    print("semantic-release patch, docs-only and breaking fixtures passed")
