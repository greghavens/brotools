#!/usr/bin/env bash
# Publish the three packages as one GitHub release. The release stays an invisible
# draft until all three files are complete. Any failure deletes that draft.
# Usage: scripts/publish-release.sh TAG COMMIT FOLDER. Needs GH_TOKEN and GH_REPO.
set -euo pipefail
tag=$1 commit=$2 folder=$3
version=$(scripts/version.sh "$tag")
files=("Bro-Tools-$version-Linux.AppImage" "Bro-Tools-$version-macOS.dmg" "Bro-Tools-$version-Windows-Setup.exe")
for file in "${files[@]}"; do test -s "$folder/$file"; done

# A tag can move or vanish while the packages build.
test "$(gh api "repos/$GH_REPO/commits/$tag" --jq .sha)" = "$commit" ||
  { echo "Tag $tag no longer points at $commit" >&2; exit 1; }
existing=$(gh api --paginate "repos/$GH_REPO/releases" --jq ".[] | select(.tag_name == \"$tag\") | .html_url")
test -z "$existing" || { echo "$tag already has a release: $existing" >&2; exit 1; }

options=()
case $version in *-*) options=(-F prerelease=true) ;; esac
notes="Download the file for your computer, install it and open Bro Tools.

- Linux: the AppImage
- macOS: the DMG
- Windows: the Setup program

[Installation help](https://greghavens.github.io/brotools/getting-started.html#install)"
# Creating by id keeps every later step on this draft and no other release.
id=
clean() {
  status=$?
  trap - EXIT INT TERM
  if [ -n "$id" ] && [ "$(gh api "repos/$GH_REPO/releases/$id" --jq .draft)" = true ]; then
    gh api -X DELETE "repos/$GH_REPO/releases/$id"
    echo "Deleted the unfinished draft. Nothing was published." >&2
  fi
  exit "$status"
}
trap clean EXIT
trap 'exit 130' INT TERM
id=$(gh api "repos/$GH_REPO/releases" -f tag_name="$tag" -f target_commitish="$commit" \
  -f name="Bro Tools $version" -f body="$notes" -F draft=true ${options[@]+"${options[@]}"} --jq .id)
for file in "${files[@]}"; do
  gh api -X POST "https://uploads.github.com/repos/$GH_REPO/releases/$id/assets?name=$file" \
    -H "Content-Type: application/octet-stream" --input "$folder/$file" --silent
done

expected=$(cd "$folder" && for file in "${files[@]}"; do
  echo "$file uploaded $(wc -c < "$file") sha256:$(sha256sum "$file" | cut -d' ' -f1)"
done | sort)
actual=$(gh api "repos/$GH_REPO/releases/$id" \
  --jq '.assets[] | "\(.name) \(.state) \(.size) \(.digest)"' | sort)
test "$actual" = "$expected" || { printf 'Expected:\n%s\nUploaded:\n%s\n' "$expected" "$actual" >&2; exit 1; }
gh api -X PATCH "repos/$GH_REPO/releases/$id" -F draft=false --jq .html_url
