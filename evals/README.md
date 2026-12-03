# ghostpost-evals

Eval harness for the `scan-v1` gold suite.

## Commands

Run from `evals/`:

```bash
cargo run --locked -- manifest verify
cargo run --locked -- run --suite all --provider stub-deterministic --report reports/ci.json
cargo run --locked -- compare --baseline reports/ci.json --candidate reports/ci.json
```

`--suite` accepts `core`, `edge`, or `all` (default). `--provider` defaults to `stub-deterministic`, so the run above is the offline CI run. `compare` prints the promotion decision as JSON.

Exit codes: `0` pass, `10` threshold, `11` hash/mirror mismatch, `12` privacy, `20` user error.

## Providers

- `stub-deterministic` (offline, default): synthesizes each case's output from its gold `expect` block and costs 0.
- `jev` (live): TypeSafe Jev through `backend/crates/scan-jev`; requires `TYPESAFE_API_KEY`. Jev pads each gold case with neighbor gold posts up to `SCAN_JEV_MAX_POSTS` (default 8) so grading sees production batch effects, and honors the `SCAN_JEV_*` thresholds. Cost is computed by `scan-jev` from reported usage.

Reports record the classifier identity: `jev` uses `scan_jev::QUESTIONS_VERSION` and the question-set hash, the stub uses `stub-v1`. `compare` uses that identity hash as its final tie-break.

## Layout

`manifests/schemas/*.json` must byte-match `backend/src/scan/schema/*.json`; `manifest verify` checks the mirrors and that every case in `manifests/gold/` parses.

`reports/jev.json` and `reports/onboarding-jev.json` are historical live Jev runs. `reports/ci.json` is the offline stub run.
