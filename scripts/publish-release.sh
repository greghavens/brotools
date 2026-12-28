#!/usr/bin/env bash
# Publish the three packages as one GitHub release. The release stays an invisible
# draft until all three files are complete. A failure before then deletes the draft.
# After that point a failure leaves it private, and the next run publishes it.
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
scripts/discard-drafts.sh "$tag"

prerelease=false
case $version in *-*) prerelease=true ;; esac
notes="Download the file for your computer, install it and open Bro Tools.

- Linux: the AppImage
- macOS: the DMG
- Windows: the Setup program

[Installation help](https://greghavens.github.io/brotools/getting-started.html#install)"
uploading="<!-- release workflow: uploading -->"

# List every asset of release $1 as GitHub holds it.
assets() {
  gh api "repos/$GH_REPO/releases/$1" --jq '.assets[] | "\(.name) \(.state) \(.size) \(.digest)"' | sort
}
# The body of a complete draft: its commit and its checked files, in $1.
publishing() {
  echo "<!-- release workflow: publishing $commit: $(tr '\n' ';' <<< "$1") -->"
}

# Make a complete draft public. Everything is looked at again before each request,
# because a reply can get lost and people can edit a draft.
publish() {
  local files_now state checked file
  checked=$(assets "$1")
  # The body can be edited, so it never decides which files a release holds.
  test "$(wc -l <<< "$checked")" = "${#files[@]}" || { echo "Draft $1 does not hold three files" >&2; exit 1; }
  for file in "${files[@]}"; do
    grep -qE "^${file//./\\.} uploaded [1-9][0-9]* sha256:[0-9a-f]{64}$" <<< "$checked" ||
      { echo "Draft $1 lacks a complete $file" >&2; exit 1; }
  done
  # The fourth look only learns how the third request ended.
  for attempt in 1 2 3 4; do
    if state=$(gh api "repos/$GH_REPO/releases/$1" --jq '"\(.draft) \(.tag_name) \(.body)"') &&
      files_now=$(assets "$1"); then
      if [ "$files_now" = "$checked" ] && [[ $state == "false $tag "* ]]; then
        echo "The release is public"
        return
      fi
      [ "$files_now" = "$checked" ] && [ "$state" = "true $tag $(publishing "$files_now")" ] ||
        { echo "Draft $1 has changed. Delete it by hand." >&2; exit 1; }
      [ "$attempt" != 4 ] || break
      check_tag
      if gh api -X PATCH "repos/$GH_REPO/releases/$1" -f body="$notes" -F draft=false --jq .html_url; then return; fi
    fi
    sleep "${RETRY_DELAY:-10}"
  done
  echo "Could not publish. The complete draft stays private. Run this job again to publish it." >&2
  exit 1
}

# An earlier run may have stopped while publishing. Its draft for this commit had all
# three files checked and listed, so finish that one if they are unchanged.
ready=$(gh api --paginate "repos/$GH_REPO/releases" \
  --jq ".[] | select(.draft and .tag_name == \"$tag\" and (.body // \"\" |
    startswith(\"<!-- release workflow: publishing $commit: \"))) | .id")
if [ -n "$ready" ]; then
  publish "$ready"
  exit
fi
existing=$(gh api --paginate "repos/$GH_REPO/releases" --jq ".[] | select(.tag_name == \"$tag\") | .html_url")
test -z "$existing" || { echo "$tag already has a release: $existing" >&2; exit 1; }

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
  -f name="Bro Tools $version" -f body="$uploading" \
  -F draft=true -F prerelease="$prerelease" --jq .id)
for file in "${files[@]}"; do
  gh api -X POST "https://uploads.github.com/repos/$GH_REPO/releases/$id/assets?name=$file" \
    -H "Content-Type: application/octet-stream" --input "$folder/$file" --silent
done

expected=$(cd "$folder" && for file in "${files[@]}"; do
  echo "$file uploaded $(wc -c < "$file") sha256:$(sha256sum "$file" | cut -d' ' -f1)"
done | sort)
actual=$(assets "$id")
test "$actual" = "$expected" || { printf 'Expected:\n%s\nUploaded:\n%s\n' "$expected" "$actual" >&2; exit 1; }
check_tag
# From here on the draft is complete, and no cleanup deletes it.
gh api -X PATCH "repos/$GH_REPO/releases/$id" -f body="$(publishing "$expected")" --silent
publish "$id"
