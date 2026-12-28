#!/usr/bin/env bash
# Collect the license texts of everything compiled into the app.
# Usage: scripts/notices.sh OUTPUT [FEATURES]
set -euo pipefail
out=$1
features=${2:-}
apache=$(mktemp)
host=$(rustc -vV | tr -d '\r' | sed -n 's/^host: //p')
used=$(cargo tree --locked -p brotools -e normal --target "$host" --features "$features" --prefix none -f '{p}' |
  tr -d '\r' | awk '{print $1, substr($2, 2)}' | sort -u)
printf 'Bro Tools includes the following open-source software and fonts.\n' > "$out"
cargo metadata --locked --format-version 1 --filter-platform "$host" --features "$features" |
  jq -r '.packages[] | select(.source) | [.name, .version, .license // "see below", .manifest_path] | @tsv' |
  tr -d '\r' | sort | while IFS=$'\t' read -r name version license manifest; do
  grep -qxF "$name $version" <<< "$used" || continue
  dir=$(dirname "$(sed 's#\\\\#/#g' <<< "$manifest")")
  printf '\n%s\n%s %s\nLicense: %s\n' "$(printf '=%.0s' {1..72})" "$name" "$version" "$license" >> "$out"
  files=$(find "$dir" -type f \( -iname 'license*' -o -iname 'licence*' -o -iname 'copying*' -o -iname 'notice*' \
    -o -iname 'ofl*' -o -iname 'ufl*' -o -iname 'unlicense*' \) ! -name '*.rs' | sort)
  if [ -z "$files" ]; then
    # Some authors leave the text out of the published crate.
    [[ $license == *Apache-2.0* ]] || { echo "No license text for $name" >&2; exit 1; }
    printf 'Used under the Apache License 2.0, printed at the end.\n' >> "$out"
    continue
  fi
  while IFS= read -r file; do
    printf '\n--- %s\n' "${file#"$dir"/}" >> "$out"
    tr -d '\r' < "$file" >> "$out"
    # Keep one clean copy of the Apache text for the crates without one.
    if [ "$name" = serde ] && [[ $file == *APACHE* ]]; then tr -d '\r' < "$file" > "$apache"; fi
  done <<< "$files"
done
test -s "$apache"
{ printf '\n%s\nApache License 2.0\n\n' "$(printf '=%.0s' {1..72})"; cat "$apache"; } >> "$out"
rm "$apache"
