#!/usr/bin/env bash
# Collect the license texts of everything compiled into the app. Fails when any is missing.
# Usage: scripts/notices.sh FOLDER [TARGET...]
# Lists this computer's target when none is given. Set FEATURES as in the build.
set -euo pipefail
folder=$1
shift
out="$folder/Third-party licenses.txt"
texts=packaging/licenses
[ $# -gt 0 ] || set -- "$(rustc -vV | tr -d '\r' | sed -n 's/^host: //p')"
trees=() platforms=()
for target in "$@"; do
  trees+=(--target "$target")
  platforms+=(--filter-platform "$target")
done
rule=$(printf '=%.0s' {1..72})
used=$(cargo tree --locked -p brotools --features "${FEATURES:-}" -e normal "${trees[@]}" --prefix none -f '{p}' |
  tr -d '\r' | awk 'NF {print $1, substr($2, 2)}' | sort -u)
crates=$(cargo metadata --locked --format-version 1 --all-features "${platforms[@]}" |
  jq -r '.packages[] | select(.source) | [.name, .version, .license // "none declared", .manifest_path,
    (if .authors == [] then "the \(.name) authors" else .authors | join(", ") end)] | join("\u001f")' |
  tr -d '\r' | sort)
printf 'Bro Tools includes the following open-source software and fonts.\n' > "$out"
while IFS=$'\x1f' read -r name version license manifest authors; do
  grep -qxF "$name $version" <<< "$used" || continue
  dir=$(dirname "${manifest//\\//}")
  printf '\n%s\n%s %s\nLicense: %s\nAuthors: %s\n' "$rule" "$name" "$version" "$license" "$authors" >> "$out"
  # The fonts file Hack's license under the font's own name.
  files=$(find "$dir" -type f \( -iname '*license*' -o -iname '*licence*' -o -iname 'copying*' -o -iname 'copyright*' \
    -o -iname 'notice*' -o -iname 'ofl*' -o -iname 'ufl*' -o -name 'Hack-Regular.txt' \) ! -name '*.rs' | sort)
  top=no
  while IFS= read -r file; do
    [ -n "$file" ] || continue
    test -s "$file"
    [ "$(dirname "$file")" != "$dir" ] || top=yes
    printf '\n--- %s\n' "${file#"$dir"/}" >> "$out"
    tr -d '\r' < "$file" >> "$out"
  done <<< "$files"
  [ "$top" = no ] || continue
  # Some authors leave the text out of the published crate. Print the standard
  # text of a license they declare. One text cannot answer for several joined by AND.
  if [[ $license == *AND* && -z $files ]]; then license="$license, which needs several texts"; fi
  printf '\nThis crate is published without a license file for its code. ' >> "$out"
  case $license in
    *"several texts") echo "No license text for $name $version, declared as $license" >&2; exit 1 ;;
    *Apache-2.0*) printf 'Used under the Apache License 2.0, printed at the end.\n' >> "$out" ;;
    MIT | "MIT OR "* | *" OR MIT")
      printf 'Used under the MIT License.\n\nCopyright (c) %s\n\n' "$authors" >> "$out"
      cat "$texts/MIT.txt" >> "$out" ;;
    BSL-1.0)
      printf 'Used under the Boost Software License 1.0.\n\nCopyright (c) %s\n\n' "$authors" >> "$out"
      cat "$texts/BSL-1.0.txt" >> "$out" ;;
    *) echo "No license text for $name $version, declared as $license" >&2; exit 1 ;;
  esac
done <<< "$crates"
{ printf '\n%s\nApache License 2.0\n\n' "$rule"; cat "$texts/Apache-2.0.txt"; } >> "$out"

# Every crate in the build must have its entry.
while read -r name version; do
  if grep -qF "$name"$'\x1f'"$version"$'\x1f' <<< "$crates"; then
    grep -qxF "$name $version" "$out" || { echo "$name $version is not listed" >&2; exit 1; }
  elif [ ! -f "crates/${name#brotools-}/Cargo.toml" ] && [ "$name" != brotools ]; then
    echo "$name $version has no package data" >&2
    exit 1
  fi
done <<< "$used"
# Rust publishes the notices of its standard library as one page.
cp "$(rustc --print sysroot | tr -d '\r')/share/doc/rust/COPYRIGHT-library.html" "$folder/Rust library licenses.html"
