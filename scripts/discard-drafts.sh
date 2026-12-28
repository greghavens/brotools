#!/usr/bin/env bash
# Delete unfinished drafts this workflow left for a tag. Published releases, drafts
# about to be published and any other draft stay.
# Usage: scripts/discard-drafts.sh TAG. Needs GH_TOKEN and GH_REPO.
set -euo pipefail
tag=$1
unfinished=".draft and .tag_name == \"$tag\" and .body == \"<!-- release workflow: uploading -->\""
for attempt in 1 2 3 4 5; do
  if ids=$(gh api --paginate "repos/$GH_REPO/releases" --jq ".[] | select($unfinished) | .id"); then
    failed=
    for id in $ids; do
      if gh api -X DELETE "repos/$GH_REPO/releases/$id"; then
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
