#!/usr/bin/env bash
# A passing status alone does not prove the bot reviewed this PR revision.
set -euo pipefail

pr=${1:?usage: review.sh PR_NUMBER PUSHED_SHA}
sha=${2:?usage: review.sh PR_NUMBER PUSHED_SHA}
[[ $pr =~ ^[0-9]+$ && $sha =~ ^[0-9a-f]{40}$ ]] || { echo 'Expected PR number and full commit SHA' >&2; exit 2; }

repo='repos/{owner}/{repo}'
statuses=$(gh api --paginate "$repo/commits/$sha/statuses?per_page=100" --jq '
  .[] | select(.context == "Heimdall" and .creator.login == "github-actions[bot]") | .state')
status=${statuses%%$'\n'*} # Newest first, including failed reruns.
reviews=$(gh api --paginate "$repo/pulls/$pr/reviews?per_page=100" --jq "
  .[] | select(.commit_id == \"$sha\" and .user.login == \"github-actions[bot]\" and .state == \"COMMENTED\"
    and (.body | startswith(\"<!-- heimdall -->\"))) | .html_url")
head=$(gh pr view "$pr" --json state,isDraft,headRefOid --jq 'select(.state == "OPEN" and (.isDraft | not)) | .headRefOid')
if [[ $head != "$sha" ]]; then
  echo "PR #$pr is not open and ready at $sha" >&2
  exit 1
fi
printf 'Heimdall on %s: %s, %s\n' "$sha" "${status:-no status}" "${reviews:-no completed review}"
[[ $status == success && -n $reviews ]]
