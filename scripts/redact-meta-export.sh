#!/usr/bin/env bash
# Run the local Meta export redaction tool (no network access).
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
exec cargo run --quiet --offline --locked --manifest-path "$root/tools/meta-redact/Cargo.toml" \
  --bin redact-meta-export -- "$@"
