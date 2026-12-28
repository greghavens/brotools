#!/usr/bin/env bash
# Delete unfinished drafts this workflow left for a tag. Published releases and any
# other draft stay. Usage: scripts/discard-drafts.sh TAG [all]. Needs GH_TOKEN and GH_REPO.
# A draft whose publishing request may still be on its way is left alone. With "all",
# waits for such a request to settle and then deletes the draft if it is still one.
set -euo pipefail
tag=$1
stale='.body == "<!-- release workflow: uploading -->"'
if [ "${2:-}" = all ]; then
  stale="($stale or .body == \"<!-- release workflow: publishing -->\")"
  sleep "${SETTLE_DELAY:-60}"
fi
stale=".draft and .tag_name == \"$tag\" and $stale"
for attempt in 1 2 3 4 5; do
  if ids=$(gh api --paginate "repos/$GH_REPO/releases" --jq ".[] | select($stale) | .id"); then
    failed=
    for id in $ids; do
      # Look again right before deleting.
      if ! still=$(gh api "repos/$GH_REPO/releases/$id" --jq "$stale"); then
        failed=yes
      elif [ "$still" != true ]; then
        continue
      elif gh api -X DELETE "repos/$GH_REPO/releases/$id"; then
        echo "Deleted unfinished draft $id" >&2
      else
        failed=yes
      fi
    done
    [ -n "$failed" ] || exit 0
  fi
  [ "$attempt" = 5 ] || sleep "${RETRY_DELAY:-10}"
done
echo "Could not clear the drafts for $tag" >&2
exit 1
