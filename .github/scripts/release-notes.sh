#!/usr/bin/env bash
# Prints the notes of a release tag, e.g. `release-notes.sh v0.1.0`: its CHANGELOG.md section,
# a remark if one is given as second argument, and a last line on how they were made.
# Fails if the tag does not match the version in every manifest, or if the
# section is missing, empty or unfinished. build.yml runs it for tags before building.
set -euo pipefail
cd "$(dirname "$0")/../.."

tag=${1:?usage: release-notes.sh vX.Y.Z[-rc.N] [remark]}
if [[ ! $tag =~ ^v[0-9]+\.[0-9]+\.[0-9]+(-rc\.[1-9][0-9]?)?$ ]]; then
  echo "$tag is not a version tag (vX.Y.Z or vX.Y.Z-rc.N)" >&2
  exit 1
fi
version=${tag#v}
bad=0

expect() { # file, version found there
  if [ "$2" != "$version" ]; then
    echo "$1 says '$2', the tag says '$version'" >&2
    bad=1
  fi
}

for f in crates/*/Cargo.toml apps/desktop/src-tauri/Cargo.toml; do
  # The version of [package], not of a dependency.
  expect "$f" "$(awk -F'"' '/^\[/ { p = ($0 == "[package]") } p && /^version *=/ { print $2; exit }' "$f")"
  name=$(awk -F'"' '/^\[/ { p = ($0 == "[package]") } p && /^name *=/ { print $2; exit }' "$f")
  expect "Cargo.lock ($name)" "$(awk -F'"' -v n="$name" '/^name = / { p = ($2 == n) } p && /^version = / { print $2; exit }' Cargo.lock)"
done
for f in apps/desktop/src-tauri/tauri.conf.json apps/desktop/package.json apps/desktop/package-lock.json; do
  expect "$f" "$(node -p 'require(require("path").resolve(process.argv[1])).version' "$f")"
done

# From the version's heading to the next one (or the link list at the end).
notes=$(awk -v h="## [$version]" '
  index($0, "## ") == 1 || /^\[[^]]+\]: / { p = (index($0, h) == 1); next }
  p' CHANGELOG.md)
if [ -z "${notes//[[:space:]]/}" ]; then
  echo "CHANGELOG.md has no section '## [$version]'" >&2
  bad=1
fi
# Nothing half finished is published: a real date, and no open points.
if ! grep -qE "^## \[${version//./\\.}\] - [0-9]{4}-[0-9]{2}-[0-9]{2}\$" CHANGELOG.md; then
  echo "CHANGELOG.md: the heading of $version does not end in a date (YYYY-MM-DD)" >&2
  bad=1
fi
if grep -n 'PENDING' <<<"$notes" >&2; then
  echo "CHANGELOG.md: the section of $version still has open points (PENDING)" >&2
  bad=1
fi
# Entries still in files of their own would be missing in the notes.
if left=$(ls changelog.d 2>/dev/null | grep -v '^README\.md$'); then
  echo "changelog.d/ still has entries: $left (see changelog.mjs release)" >&2
  bad=1
fi
[ "$bad" -eq 0 ] || exit 1
printf '%s\n' "$notes"
[ -z "${2:-}" ] || printf '\n%s\n' "$2"
printf '\nGenerated-with: Open AgentHub (https://open-agenthub.github.io)\n'
