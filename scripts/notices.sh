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
# Print a file's copyright lines that still name someone once the prefix and dates go.
# After <mail@host> and <https://site> go, any other bracket marks a blank to fill in,
# so such a line names nobody.
names_holder() {
  tr -d '\r' < "$1" | LC_ALL=C awk '{
      line = tolower($0)
      gsub(/<[^ <>]+@[^ <>]+\.[^ <>]+>|<https?:\/\/[^ <>]+>/, "", line)
    }
    line ~ /^[^a-z]*(\(c\) *)?copyright/ && line ~ /[0-9][0-9][0-9][0-9]|\(c\)|\302\251/ &&
      line !~ /[][<>{}]/ {
      gsub(/\(c\)|copyright|all rights reserved|present|[^a-z]/, "", line)
      if (length(line) > 2) print
    }'
}
rule=$(printf '=%.0s' {1..72})
used=$(cargo tree --locked -p brotools --features "${FEATURES:-}" -e normal "${trees[@]}" --prefix none -f '{p}' |
  tr -d '\r' | awk 'NF {print $1, substr($2, 2)}' | sort -u)
crates=$(cargo metadata --locked --format-version 1 --all-features "${platforms[@]}" |
  jq -r '.packages[] | select(.source) | [.name, .version, .license // "none declared", .manifest_path,
    (.authors | join(", "))] | join("\u001f")' |
  tr -d '\r' | sort)
printf 'Bro Tools includes the following open-source software and fonts.\n' > "$out"
needed=
while IFS=$'\x1f' read -r name version license manifest authors; do
  grep -qxF "$name $version" <<< "$used" || continue
  dir=$(dirname "${manifest//\\//}")
  printf '\n%s\n%s %s\nLicense: %s\nAuthors: %s\n' "$rule" "$name" "$version" "$license" "${authors:-not stated}" >> "$out"
  # The fonts file Hack's license under the font's own name.
  files=$(find "$dir" -type f \( -iname '*license*' -o -iname '*licence*' -o -iname 'copying*' -o -iname 'copyright*' \
    -o -iname 'notice*' -o -iname 'ofl*' -o -iname 'ufl*' -o -name 'Hack-Regular.txt' \) ! -name '*.rs' | sort)
  holder=
  while IFS= read -r file; do
    [ -n "$file" ] || continue
    test -s "$file"
    [ -z "$(names_holder "$file")" ] || holder=yes
    printf '\n--- %s\n' "${file#"$dir"/}" >> "$out"
    tr -d '\r' < "$file" >> "$out"
  done <<< "$files"
  # Authors sometimes leave out some or all of the text. So whatever the crate holds,
  # the complete standard text for each part joined by AND is printed at the end.
  parts=$(tr -s ' ' <<< "${license//\// OR }")
  parts=${parts// AND /$'\n'}
  # Only plain lists and groups of alternatives joined by AND are understood.
  while IFS= read -r part; do
    if [[ $part == \(*\) ]]; then part=${part#\(}; part=${part%\)}
    elif [[ $license == *AND* && $part == *" OR "* ]]; then part="("; fi
    if [[ $part == *[\(\)]* ]]; then
      echo "Cannot read the license of $name $version: $license" >&2
      exit 1
    fi
  done <<< "$parts"
  needs_holder=
  while IFS= read -r part; do
    ids=$(tr -d '()' <<< "$part")
    ids=${ids// OR /$'\n'}
    chosen=
    # Apache-2.0 first: it asks only for notices the crate really has.
    if grep -qxF Apache-2.0 <<< "$ids" && [ -s "$texts/Apache-2.0.txt" ]; then chosen=Apache-2.0; else needs_holder=yes; fi
    while IFS= read -r id; do
      if [ -z "$chosen" ] && [ -s "$texts/$id.txt" ]; then chosen=$id; fi
    done <<< "$ids"
    [ -n "$chosen" ] || { echo "No license text for $name $version, declared as $license" >&2; exit 1; }
    printf 'Used under %s, printed in full at the end.\n' "$chosen" >> "$out"
    needed+="$chosen"$'\n'
  done <<< "$parts"
  # Every other license needs a copyright holder. Take the crate's own notice, then its stated
  # authors, then the reviewed list for crates that state neither.
  [ -n "$holder" ] || holder=${authors:+Copyright (c) $authors}
  [ -n "$holder" ] || holder=$(sed -n "s/^$name $version: //p" "$texts/holders.txt")
  [ -n "$holder" ] || [ -z "$needs_holder" ] || { echo "No copyright holder for $name $version" >&2; exit 1; }
  [ -z "$holder" ] || [ "$holder" = yes ] || printf '%s\n' "$holder" >> "$out"
done <<< "$crates"
while IFS= read -r id; do
  { printf '\n%s\nFull text of %s\n\n' "$rule" "$id"; cat "$texts/$id.txt"; } >> "$out"
done <<< "$(sort -u <<< "${needed%$'\n'}")"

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
