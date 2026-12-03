#!/usr/bin/env bash
# Record releases in the repository's GitHub Deployments section for deploys
# that run outside Actions (the VPS API and the Cloudflare web app).
#
#   scripts/github-deployment.sh start <environment> <ref> [--url URL]
#                                      [--description TEXT] [--dirty]
#   scripts/github-deployment.sh status <deployment-id> <state> [--url URL]
#                                       [--description TEXT]
#
# `start` prints the new deployment id, or nothing when recording is skipped.
# `status` records the outcome. Set `success` only once the release is actually
# live: a success status is what fires deployment_status workflows
# (.github/workflows/app-e2e.yml listens for the `app` environment), and it
# makes previous deployments in the same environment inactive.
#
# Runs `gh` as the operator, from the repository. A deployment created by the
# Actions token (GITHUB_TOKEN) does not emit deployment_status events, which is
# why these deploys record themselves instead of relying on Actions.
#
# Recording is advisory. Missing `gh`, a signed-out token, or a network failure
# prints a warning on stderr and leaves the deploy's own exit status untouched;
# `GHOSTPOST_DEPLOY_RECORD=0` skips recording entirely.
set -euo pipefail

usage() {
  printf 'usage: %s start <environment> <ref> [--url URL] [--description TEXT] [--dirty]\n' "${0##*/}" >&2
  printf '       %s status <deployment-id> <state> [--url URL] [--description TEXT]\n' "${0##*/}" >&2
  exit 2
}

note() { printf 'github-deployment: %s\n' "$*" >&2; }
skip() { note "$* (release not recorded)"; exit 0; }

cmd="${1:-}"
shift || true
env="" ref="" id="" state=""
case "$cmd" in
  start)
    (($# >= 2)) || usage
    env="$1" ref="$2"
    shift 2
    ;;
  status)
    (($# >= 2)) || usage
    id="$1" state="$2"
    shift 2
    ;;
  *) usage ;;
esac

url=""
description=""
dirty=0
while (($# > 0)); do
  case "$1" in
    --url)
      # Only a status carries the environment URL the release is served from.
      [[ "$cmd" == status ]] || usage
      (($# >= 2)) || usage
      url="$2"
      shift 2
      ;;
    --description)
      (($# >= 2)) || usage
      description="$2"
      shift 2
      ;;
    --dirty)
      [[ "$cmd" == start ]] || usage
      dirty=1
      shift
      ;;
    *) usage ;;
  esac
done

if [[ "$cmd" == status ]]; then
  [[ "$id" =~ ^[0-9]+$ ]] || usage
  case "$state" in
    error | failure | inactive | in_progress | pending | queued | success) ;;
    *) usage ;;
  esac
else
  [[ -n "$env" && -n "$ref" ]] || usage
fi

# Deployment status descriptions are limited to 140 characters.
description="${description:0:140}"

[[ "${GHOSTPOST_DEPLOY_RECORD:-1}" != 0 ]] || exit 0
command -v gh >/dev/null 2>&1 || skip "gh is not installed"
root="$(git rev-parse --show-toplevel 2>/dev/null)" || skip "not inside a git repository"
cd "$root"

if [[ "$cmd" == start ]]; then
  fields=(
    --method POST "repos/{owner}/{repo}/deployments"
    -f "ref=$ref"
    -f "environment=$env"
    -F auto_merge=false
    -F transient_environment=false
    -F production_environment=true
    # Empty array: never gate a recorded deploy on commit statuses.
    -F "required_contexts[]"
  )
  [[ -z "$description" ]] || fields+=(-f "description=$description")
  ((dirty == 0)) || fields+=(-F "payload[dirty]=true")
  if ! dep_id="$(gh api "${fields[@]}" --jq .id)"; then
    skip "gh could not create the deployment"
  fi
  [[ "$dep_id" =~ ^[0-9]+$ ]] || skip "gh returned no deployment id"
  printf '%s\n' "$dep_id"
  exit 0
fi

fields=(
  --method POST "repos/{owner}/{repo}/deployments/$id/statuses"
  -f "state=$state"
)
[[ -z "$url" ]] || fields+=(-f "environment_url=$url")
[[ -z "$description" ]] || fields+=(-f "description=$description")
if ! gh api "${fields[@]}" --jq .state >/dev/null; then
  skip "gh could not record the $state status for deployment $id"
fi
