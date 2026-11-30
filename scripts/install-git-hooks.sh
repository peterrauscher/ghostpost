#!/usr/bin/env bash
set -euo pipefail

root=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)

git -C "$root" config core.hooksPath .githooks
echo "Git hooks enabled from $root/.githooks"
