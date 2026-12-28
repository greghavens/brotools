#!/usr/bin/env bash
# Print the app version from Cargo. With a tag, fail unless it is v plus that version.
# Usage: scripts/version.sh [TAG]
set -euo pipefail
version=$(cargo metadata --locked --no-deps --format-version 1 |
  jq -r '.packages[] | select(.name == "brotools") | .version' | tr -d '\r')
test -n "$version"
if [ $# -gt 0 ] && [ "$1" != "v$version" ]; then
  echo "Tag $1 does not match version $version in crates/app/Cargo.toml. Expected v$version." >&2
  exit 1
fi
echo "$version"
