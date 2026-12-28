#!/usr/bin/env bash
# Publish the three packages as one GitHub release. The release stays an invisible
# draft until all three files are complete. Any failure deletes that draft, and the
# next run for the tag clears one that a lost connection left behind.
# Usage: scripts/publish-release.sh TAG COMMIT FOLDER. Needs GH_TOKEN and GH_REPO.
set -euo pipefail
tag=$1 commit=$2 folder=$3
version=$(scripts/version.sh "$tag")
files=("Bro-Tools-$version-Linux.AppImage" "Bro-Tools-$version-macOS.dmg" "Bro-Tools-$version-Windows-Setup.exe")
for file in "${files[@]}"; do test -s "$folder/$file"; done

# A tag can move or vanish while the packages build and upload.
check_tag() {
  test "$(gh api "repos/$GH_REPO/commits/tags/$tag" --jq .sha)" = "$commit" ||
    { echo "Tag $tag no longer points at $commit" >&2; exit 1; }
}
check_tag
scripts/discard-drafts.sh "$tag" all
existing=$(gh api --paginate "repos/$GH_REPO/releases" --jq ".[] | select(.tag_name == \"$tag\") | .html_url")
test -z "$existing" || { echo "$tag already has a release: $existing" >&2; exit 1; }

prerelease=false
case $version in *-*) prerelease=true ;; esac
notes="Download the file for your computer, install it and open Bro Tools.

- Linux: the AppImage
- macOS: the DMG
- Windows: the Setup program

[Installation help](https://greghavens.github.io/brotools/getting-started.html#install)"
clean() {
  status=$?
  trap - EXIT INT TERM
  [ "$status" = 0 ] || scripts/discard-drafts.sh "$tag" || true
  exit "$status"
}
trap clean EXIT
trap 'exit 130' INT TERM
# The body lets discard-drafts.sh tell this draft from any other. Working by id
# keeps every later step on this release.
id=$(gh api "repos/$GH_REPO/releases" -f tag_name="$tag" -f target_commitish="$commit" \
  -f name="Bro Tools $version" -f body="<!-- release workflow: uploading -->" \
  -F draft=true -F prerelease="$prerelease" --jq .id)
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
check_tag
# From here on, cleanup leaves the draft alone until the publishing request has settled.
gh api -X PATCH "repos/$GH_REPO/releases/$id" -f body="<!-- release workflow: publishing -->" --silent
gh api -X PATCH "repos/$GH_REPO/releases/$id" -f body="$notes" -F draft=false --jq .html_url || {
  # A lost reply does not mean a failed request.
  scripts/discard-drafts.sh "$tag" all
  test "$(gh api "repos/$GH_REPO/releases/$id" --jq .draft)" = false
  echo "The release is published. Only the reply was lost."
}
