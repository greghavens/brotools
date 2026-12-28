#!/usr/bin/env bash
# Print yes when every named variable is set and no when none is.
# Some but not all is a mistake, so it fails and names the missing ones.
set -euo pipefail
found=0 missing=
for name in "$@"; do
  if [ -n "${!name:-}" ]; then found=1; else missing="$missing $name"; fi
done
if [ "$found" = 0 ]; then
  echo no
elif [ -z "$missing" ]; then
  echo yes
else
  echo "Signing needs every secret. Missing:$missing" >&2
  exit 1
fi
