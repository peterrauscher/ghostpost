#!/usr/bin/env bash
# The single source for the fast checks: the pre-commit hook and CI both run
# these, so the two gates cannot drift. CI additionally runs the slow checks
# (backend clippy + tests, app jest) that stay out of commit time.
set -euo pipefail

# Resolve the root from this file, not from git: inside a linked worktree git
# exports GIT_DIR to hooks, which makes `git rev-parse` answer with the wrong
# directory.
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"

case "${1:-}" in
  backend)
    (cd backend && cargo fmt --all -- --check)
    ;;
  app)
    (cd app && npm run format:check && npm run lint && npm run typecheck)
    ;;
  *)
    echo "usage: scripts/check.sh backend|app" >&2
    exit 2
    ;;
esac
