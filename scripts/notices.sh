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
# Words that only the full text of a license holds, whatever the file is called.
phrase() {
  case $1 in
    MIT) echo "to deal in the Software without restriction" ;;
    Apache-2.0) echo "TERMS AND CONDITIONS FOR USE, REPRODUCTION, AND DISTRIBUTION" ;;
    BSL-1.0) echo "Boost Software License - Version 1.0" ;;
    BSD-2-Clause | BSD-3-Clause) echo "Redistribution and use in source and binary forms" ;;
    Zlib) echo "without any express or implied warranty. In no event" ;;
    ISC | 0BSD) echo "Permission to use, copy, modify, and" ;;
    Unlicense) echo "This is free and unencumbered software released into the public domain" ;;
    CC0-1.0) echo "CC0 1.0 Universal" ;;
    Unicode-3.0) echo "UNICODE LICENSE V3" ;;
    OFL-1.1) echo "SIL OPEN FONT LICENSE Version 1.1" ;;
    Ubuntu-font-1.0) echo "UBUNTU FONT LICENCE Version 1.0" ;;
    *) return 1 ;;
  esac
}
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
  found=
  while IFS= read -r file; do
    [ -n "$file" ] || continue
    test -s "$file"
    printf '\n--- %s\n' "${file#"$dir"/}" >> "$out"
    tr -d '\r' < "$file" >> "$out"
    found+=" $(tr -s '[:space:]' ' ' < "$file")"
  done <<< "$files"
  # Every part joined by AND needs the text of one license it allows. Some authors
  # leave the text out of the published crate, so print the standard one.
  parts=$(tr -s ' ' <<< "${license//\// OR }")
  parts=${parts// AND /$'\n'}
  if [[ $license == *AND* && $(tr -d '()' <<< "$parts") == *OR* && $license != *\(* ]]; then
    echo "Cannot read the license of $name $version: $license" >&2
    exit 1
  fi
  while IFS= read -r part; do
    ids=$(tr -d '()' <<< "$part")
    ids=${ids// OR /$'\n'}
    covered=no
    while IFS= read -r id; do
      if phrase=$(phrase "$id") && grep -qiF -- "$phrase" <<< "$found"; then covered=yes; fi
    done <<< "$ids"
    [ "$covered" = no ] || continue
    printf '\nThis crate is published without the full text of its license. ' >> "$out"
    if grep -qxF Apache-2.0 <<< "$ids"; then
      printf 'Used under the Apache License 2.0, printed at the end.\n' >> "$out"
    elif grep -qxF MIT <<< "$ids"; then
      printf 'Used under the MIT License.\n\nCopyright (c) %s\n\n' "$authors" >> "$out"
      cat "$texts/MIT.txt" >> "$out"
    elif grep -qxF BSL-1.0 <<< "$ids"; then
      printf 'Used under the Boost Software License 1.0.\n\nCopyright (c) %s\n\n' "$authors" >> "$out"
      cat "$texts/BSL-1.0.txt" >> "$out"
    else
      echo "No license text for $name $version, declared as $license" >&2
      exit 1
    fi
  done <<< "$parts"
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
