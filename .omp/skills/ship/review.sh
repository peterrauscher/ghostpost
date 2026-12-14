#!/usr/bin/env bash
# gh pr checks can pass on skips and rate limits. Require an actual review of the pushed SHA.
set -euo pipefail

pr=${1:?usage: review.sh PR_NUMBER PUSHED_SHA}
sha=${2:?usage: review.sh PR_NUMBER PUSHED_SHA}
[[ $pr =~ ^[0-9]+$ && $sha =~ ^[0-9a-f]{40}$ ]] || { echo 'Expected PR number and full commit SHA' >&2; exit 2; }

commit="repos/{owner}/{repo}/commits/$sha"
run=$(gh api "$commit/check-runs?check_name=CodeRabbit&filter=latest" --jq '
  .check_runs[] | select(.app.slug == "coderabbitai") | [.status, .conclusion, .output.title] | @tsv')
if [[ -z $run ]]; then
  # GitHub App installations without Checks write access fall back to a commit status.
  run=$(gh api --paginate "$commit/statuses?per_page=100" --jq '
    .[] | select(.context == "CodeRabbit" and .creator.login == "coderabbitai[bot]")
    | [.state, .description] | @tsv')
  run=${run%%$'\n'*} # GitHub returns newest first.
fi

head=$(gh pr view "$pr" --json state,isDraft,headRefOid --jq 'select(.state == "OPEN" and (.isDraft | not)) | .headRefOid')
if [[ $head != "$sha" ]]; then
  echo "PR #$pr is not open and ready at $sha" >&2
  exit 1
fi
printf 'CodeRabbit on %s: %s\n' "$sha" "${run:-no report}"
case "$run" in
  $'completed\tsuccess\tFinished'|$'success\tReview completed'|$'success\tReview approved') ;;
  *) exit 1 ;;
esac
