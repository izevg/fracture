#!/usr/bin/env bash
# A release becomes visible only after all packages and the signed update manifest are present.
set -euo pipefail

dist=${1:?package directory required}
notes=${2:?release notes file required}
version=${3:?stable version required}
sha=${4:?CI commit required}
tag=v$version
repo=${GITHUB_REPOSITORY:?GitHub repository required}

[[ "$version" =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]]
[[ "$sha" =~ ^[0-9a-f]{40}$ ]]

release_assets=(
  "$dist/fracture-$version-macos-arm64.dmg"
  "$dist/fracture-$version-windows-x64.exe"
  "$dist/fracture-$version-windows-x64.msi"
  "$dist/fracture-$version-linux-amd64.deb"
  "$dist/fracture-$version-linux-amd64.rpm"
  "$dist/fracture-$version-linux-amd64.AppImage"
  "$dist/fracture-$version-android-arm64.apk"
  "$dist/fracture-$version-android-armv7.apk"
  "$dist/fracture-$version-android-universal.aab"
  "$dist/fracture-artifacts-manifest.json"
  "$dist/fracture-updates.json"
  "$dist/fracture-updates.json.sig"
  "$dist/CHANGELOG.md"
  "$dist/SHA256SUMS"
)
for asset in "${release_assets[@]}" "$notes"; do test -s "$asset"; done

tip() { gh api "repos/$repo/git/ref/heads/main" --jq .object.sha; }
if [[ "$(tip)" != "$sha" ]]; then
  echo 'main advanced before publication'
  exit 0
fi

listing="$(gh api "repos/$repo/git/matching-refs/tags/$tag")"
existing="$(jq -r --arg ref "refs/tags/$tag" '.[] | select(.ref == $ref) | .object.sha' <<<"$listing")"
if [[ -n "$existing" && "$existing" != "$sha" ]]; then
  echo "Tag $tag already refers to a different object" >&2
  exit 1
fi

release="$(gh release list --repo "$repo" --limit 30 --json tagName,isDraft |
  jq -r --arg tag "$tag" '.[] | select(.tagName == $tag) | .isDraft')"
if [[ "$release" == false ]]; then
  echo "Release $tag is already published"
  exit 0
fi
# GitHub creates a missing tag when it publishes the draft. A failed upload can
# therefore be retried without the tag advancing semantic-release's baseline.
if [[ -z "$release" ]]; then
  gh release create "$tag" --repo "$repo" --draft --target "$sha" \
    --title "Fracture $tag" --notes-file "$notes"
else
  gh release edit "$tag" --repo "$repo" --target "$sha" --notes-file "$notes"
fi
gh release upload "$tag" "${release_assets[@]}" --repo "$repo" --clobber
gh release edit "$tag" --repo "$repo" --draft=false --latest
