#!/usr/bin/env bash
# Delete unfinished drafts this workflow left for a tag. Published releases and
# drafts made by hand stay. Usage: scripts/discard-drafts.sh TAG. Needs GH_TOKEN and GH_REPO.
set -euo pipefail
tag=$1
marked=".draft and .tag_name == \"$tag\" and ((.body // \"\") | contains(\"<!-- release workflow draft -->\"))"
for attempt in 1 2 3 4 5; do
  if ids=$(gh api --paginate "repos/$GH_REPO/releases" --jq ".[] | select($marked) | .id"); then
    failed=
    for id in $ids; do
      # Look again right before deleting, in case it has just been published.
      if ! still=$(gh api "repos/$GH_REPO/releases/$id" --jq "$marked"); then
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
