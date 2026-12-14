#!/usr/bin/env bash
set -euo pipefail

root=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)

# Read all scopes so a local override cannot silently disable a global manager.
if current=$(git -C "$root" config --get core.hooksPath); then
  if [[ $current != .githooks && $current != "$root/.githooks" ]]; then
    printf 'Refusing to replace core.hooksPath=%s. Run scripts/check.sh directly instead.\n' "${current:-<empty>}" >&2
    exit 1
  fi
else
  status=$?
  [[ $status == 1 ]] || exit "$status" # Only a missing key is safe to set.
  git -C "$root" config --local core.hooksPath .githooks
fi

echo "Git hooks enabled from $root/.githooks"
