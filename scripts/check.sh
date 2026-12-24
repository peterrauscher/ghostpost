#!/usr/bin/env bash
# Shared static gates. Tests, Clippy and browser journeys stay out of commit time.
set -euo pipefail

# Resolve the root from this file, not from git: inside a linked worktree git
# exports GIT_DIR to hooks, which makes `git rev-parse` answer with the wrong
# directory.
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"

case "${1:-}" in
  backend|evals)
    echo "Checking $1 formatting"
    (cd "$1" && cargo fmt --all -- --check)
    ;;
  app)
    echo "Checking app formatting, lint and types"
    (cd app && npm run format:check && npm run lint && npm run typecheck)
    ;;
  landing)
    echo "Checking landing and Worker types"
    (cd landing && PUBLIC_SITE_URL=https://getghostpost.com bun run check)
    ;;
  *)
    echo "usage: scripts/check.sh app|backend|evals|landing" >&2
    exit 2
    ;;
esac
