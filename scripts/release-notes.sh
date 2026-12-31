#!/bin/sh
# Prints what CHANGELOG.md says about a version. Fails if a file still has another version.
set -eu
cd "$(dirname "$0")/.."
version=$1
has() { grep -qxF -- "$2" "$1" || { echo "$1 does not say: $2" >&2; exit 1; }; }
has Cargo.toml "version = \"$version\""
has web/package.json "  \"version\": \"$version\","
has docker-compose.yml "    image: ghcr.io/sambathselvaraj/niral:$version"
notes=$(awk -v start="## $version" '/^## /{on = ($0 == start); next} on' CHANGELOG.md)
[ -n "$notes" ] || { echo "CHANGELOG.md has no section: ## $version" >&2; exit 1; }
echo "$notes"
