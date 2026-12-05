"""Exercise the release asset contract and the upload-before-publication boundary."""

import hashlib
import json
import os
import shlex
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from updates import ASSETS, XRAY_PIN, write_manifest

HERE = Path(__file__).resolve().parent
VERSION = "1.2.3"
SOURCE = "a" * 40
MOCK_GH = """import json, os, sys
from pathlib import Path
args = sys.argv[1:]
with Path(os.environ["COMMAND_LOG"]).open("a") as log:
    log.write(json.dumps(args) + "\\n")
if args[0] == "api":
    print(os.environ["MAIN_TIP"] if "heads/main" in args[1] else "[]")
elif args[:2] == ["release", "list"]:
    print("[]")
elif args[:2] == ["release", "upload"]:
    sys.exit(int(os.environ["UPLOAD_STATUS"]))
"""


class ReleaseTest(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        for suffix in ASSETS.values():
            self.asset(suffix).write_bytes(suffix.encode())
        self.notes = self.root / "notes.md"
        self.notes.write_text("Release notes\n")

    def asset(self, suffix):
        return self.root / f"fracture-{VERSION}-{suffix}"

    def test_manifest_contains_exact_version_size_and_digest(self):
        write_manifest(self.root, VERSION)

        manifest = json.loads((self.root / "fracture-updates.json").read_text())
        self.assertEqual(manifest["version"], VERSION)
        self.assertEqual(manifest["xray_version"], XRAY_PIN.read_text().strip().removeprefix("v"))
        self.assertEqual(
            manifest["assets"],
            {
                target: {
                    "name": self.asset(suffix).name,
                    "size": len(suffix),
                    "sha256": hashlib.sha256(suffix.encode()).hexdigest(),
                }
                for target, suffix in ASSETS.items()
            },
        )

    def test_manifest_rejects_missing_installer(self):
        self.asset("windows-x64.exe").unlink()

        with self.assertRaises(FileNotFoundError):
            write_manifest(self.root, VERSION)

        self.assertFalse((self.root / "fracture-updates.json").exists())

    def test_manifest_authenticates_both_sideload_apks(self):
        apks = {
            "android-arm64-apk": self.asset("android-arm64.apk"),
            "android-armv7-apk": self.asset("android-armv7.apk"),
        }
        for apk in apks.values():
            apk.write_bytes(f"signed {apk.name}".encode())
        bundle = self.asset("android-universal.aab")
        bundle.write_bytes(b"app bundle fixture")

        write_manifest(self.root, VERSION)

        manifest = json.loads((self.root / "fracture-updates.json").read_text())
        for target, apk in apks.items():
            with self.subTest(target=target):
                self.assertEqual(
                    manifest["assets"][target],
                    {
                        "name": apk.name,
                        "size": apk.stat().st_size,
                        "sha256": hashlib.sha256(apk.read_bytes()).hexdigest(),
                    },
                )
        self.assertNotIn(
            bundle.name,
            {entry["name"] for entry in manifest["assets"].values()},
        )

    def publish(self, tip=SOURCE, upload_status=0):
        write_manifest(self.root, VERSION)
        for extra in [
            self.asset("windows-x64.msi").name,
            self.asset("android-universal.aab").name,
            "fracture-artifacts-manifest.json",
            "fracture-updates.json.sig",
            "CHANGELOG.md",
            "SHA256SUMS",
        ]:
            (self.root / extra).write_bytes(b"fixture")
        mock = self.root / "mock_gh.py"
        mock.write_text(MOCK_GH)
        gh = self.root / "gh"
        gh.write_text(
            '#!/bin/sh\n'
            f'exec {shlex.quote(sys.executable)} {shlex.quote(str(mock))} "$@"\n'
        )
        gh.chmod(0o700)
        log = self.root / "commands"
        log.touch()
        env = {
            **os.environ,
            "PATH": f"{self.root}{os.pathsep}{os.environ['PATH']}",
            "GITHUB_REPOSITORY": "example/fracture-test",
            "COMMAND_LOG": str(log),
            "MAIN_TIP": tip,
            "UPLOAD_STATUS": str(upload_status),
        }

        result = subprocess.run(
            [HERE / "github.sh", self.root, self.notes, VERSION, SOURCE],
            env=env,
            capture_output=True,
        )
        return result, [json.loads(line) for line in log.read_text().splitlines()]

    def test_publishes_only_after_creating_draft_and_uploading(self):
        result, commands = self.publish()

        self.assertEqual(result.returncode, 0, result.stderr.decode())
        draft, upload, publish = commands[-3:]
        self.assertEqual(draft[:3], ["release", "create", f"v{VERSION}"])
        self.assertIn("--draft", draft)
        self.assertEqual(draft[draft.index("--target") + 1], SOURCE)
        self.assertEqual(upload[:3], ["release", "upload", f"v{VERSION}"])
        self.assertIn(str(self.asset("android-arm64.apk")), upload)
        self.assertIn(str(self.asset("android-armv7.apk")), upload)
        self.assertIn(str(self.asset("android-universal.aab")), upload)
        self.assertEqual(publish[:3], ["release", "edit", f"v{VERSION}"])
        self.assertIn("--draft=false", publish)

    def test_failed_upload_leaves_release_draft(self):
        result, commands = self.publish(upload_status=7)

        self.assertEqual(result.returncode, 7)
        self.assertEqual(commands[-1][:3], ["release", "upload", f"v{VERSION}"])

    def test_stale_candidate_skips_release_writes(self):
        result, commands = self.publish(tip="b" * 40)

        self.assertEqual(result.returncode, 0)
        self.assertEqual(commands, [["api", "repos/example/fracture-test/git/ref/heads/main", "--jq", ".object.sha"]])


if __name__ == "__main__":
    unittest.main()
