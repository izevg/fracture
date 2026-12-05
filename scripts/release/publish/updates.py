"""Generate the exact UTF-8 release manifest verified by Fracture clients."""

import argparse
import hashlib
import json
import re
from pathlib import Path

XRAY_PIN = Path(__file__).resolve().parents[3] / "build" / "xray" / "pins" / "xray.txt"

ASSETS = {
    "android-arm64-apk": "android-arm64.apk",
    "android-armv7-apk": "android-armv7.apk",
    "macos-arm64-dmg": "macos-arm64.dmg",
    "windows-x64-exe": "windows-x64.exe",
    "linux-x64-deb": "linux-amd64.deb",
    "linux-x64-rpm": "linux-amd64.rpm",
    "linux-x64-appimage": "linux-amd64.AppImage",
}


def write_manifest(dist: Path, version: str) -> None:
    if not re.fullmatch(r"(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)", version):
        raise ValueError("the update feed accepts stable versions only")
    assets = {}
    for platform, suffix in ASSETS.items():
        name = f"fracture-{version}-{suffix}"
        path = dist / name
        with path.open("rb") as file:
            digest = hashlib.sha256()
            for chunk in iter(lambda: file.read(1024 * 1024), b""):
                digest.update(chunk)
        size = path.stat().st_size
        if not size:
            raise ValueError(f"empty release payload: {name}")
        assets[platform] = {"name": name, "size": size, "sha256": digest.hexdigest()}
    manifest = {
        "version": version,
        "assets": assets,
        "xray_version": XRAY_PIN.read_text(encoding="utf-8").strip().removeprefix("v"),
    }
    (dist / "fracture-updates.json").write_text(
        json.dumps(manifest, indent=2, sort_keys=True) + "\n",
        encoding="utf-8",
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("dist", type=Path)
    parser.add_argument("version")
    args = parser.parse_args()
    write_manifest(args.dist, args.version)
