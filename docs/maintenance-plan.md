# Maintenance plan: shrink and straighten

Goal: one person can understand, change, and operate Ghostpost without help.
How the system works today is explained in [`architecture.md`](architecture.md).

## Diagnosis

The **design is sound**. The upload is direct-to-storage and create-once, the
job queue uses fenced leases, imports are streamed with bounded memory,
model output is validated, deletion survives database restores, and the
deploys are immutable. Each of these solves a real failure mode, and most are
covered by tests. Rewriting any of them would remove protection you would then
have to rediscover.

What makes the code hard to own is **volume and density, not architecture**:

1. **Dense, unreadable formatting.** `import/commit.rs` is one transaction
   written in 6 lines; one line is 1,975 characters. `api/archive_imports.rs`
   averages 160 characters per line. Many app files put whole components on one
   line.
2. **Two of everything.** Two validators (backend and evals copies that
   already disagree). Two idempotency mechanisms. Two persistence layers
   (`repository/*` and `auth/store.rs` plus inline SQL). Two copies of
   problem-response helpers, plus a third (`AuthProblem`). Two `/scan` routes in
   the app. Five places define the scan policy categories.
3. **Dead code that looks alive.** Unused repository functions, an unused
   `content_source_aliases` table, lease columns on
   `archive_imports` that no code sets, unused app components, hooks, and
   dependencies, and `APP_SESSION_KEYS` secrets that are parsed but never used.
4. **No safety net on the backend.** No CI job builds or tests the Rust code.
   The app's `npm run lint` fails today (`oxlint` reports hundreds of errors from
   the vendored "anti-slop" style plugin), so lint is not a real gate.
5. **Silent operational failure.** If the daily backup fails, nothing alerts
   you.

So the plan is **not a rewrite**. It deletes, merges, formats, and reorganizes
in small steps, each verified by the existing tests.

## Principles

- **One way to do each thing.** When two mechanisms exist, keep the one
  production uses and delete the other.
- **Organize by feature, not by layer.** When you change "scans", you open one
  folder.
- **Formatter-enforced layout.** `cargo fmt` and Prettier decide formatting;
  no hand-compressed code.
- **SQL lives in one place per feature** (`db.rs`), never inline in handlers or
  workers.
- **The tests are the spec.** Never delete a test because it is inconvenient;
  delete it only together with the feature it covers.
- **Every phase ends green**: `cargo test`, `npm test`, `npm run typecheck`,
  and `npm run lint` all pass, and a local upload-and-scan works end to end.

## Keep as is

Do not "simplify" these. They are correct, tested, and each guards against a
real incident:

- The `work_items` queue: `SKIP LOCKED` claims, lease fencing, the attempt
  ledger, the sweeper (`jobs/queue.rs`, `sweeper.rs`, `cancel.rs`).
- Create-once presigned uploads plus the ETag pin (`blob/signed_put.rs`,
  `spool_pinned`).
- `SafeArchive` ZIP preflight and the bounded streaming pipeline.
- The model-output validator (`scan/validate.rs`).
- Opaque hashed session tokens, sealed WorkOS tokens, single-flight refresh,
  and the web mutation guard.
- The deletion ledger, restore guard, and deletion replay. This is the most
  unusual code in the repo, but it is what stops a backup restore from
  un-deleting users.
- Migration discipline: separate DDL and DML roles, advisory lock.
- `deploy-vps.sh` and `restore-production.sh` behavior (but see Phase 5 for
  readability).
- App: `deriveLifecycleGate` and its table test, identity-scoped query keys,
  `apiRequest`, and the direct upload.

## Target backend layout

```
backend/src/
  main.rs            CLI + startup only
  platform/          shared infrastructure, no product logic
    config.rs  db.rs  error.rs (AppError + Problem, the only error type)
    queue.rs  runner.rs  blob/  idempotency.rs  shutdown.rs  telemetry.rs
  auth/              routes.rs  login.rs  sessions.rs  csrf.rs  webhooks.rs  db.rs  crypto.rs  workos.rs
  onboarding/        routes.rs  catalog.rs  db.rs
  archives/          routes.rs  worker.rs (normalize, purge_raw)  zip.rs  x.rs  reddit.rs  staging.rs  db.rs
  scans/             routes.rs  worker.rs  classify/ (jev.rs, stub.rs)  validate.rs  policy.rs  db.rs
  review/            routes.rs (flags, dashboard)  db.rs
  account/           deletion.rs (schedule + purge worker)  replay.rs  db.rs
  entitlements/      service.rs  db.rs
```

Each feature folder owns its routes, its job handler, and its SQL. `platform/`
contains no product logic. The router registers each feature's routes, and the
runner dispatches each job kind to its feature's `worker.rs`.

## Phases

The phases are ordered by payoff divided by risk. Phases 0–2 are mechanical and
safe; Phases 3–4 change structure and are where you learn the code (see
"Learning by doing" below).

### Phase 0 — Safety net (do first)

- [x] **Backend CI.** Add `.github/workflows/backend.yml` with a `postgres:17`
      service that runs `cargo fmt --check`, `cargo clippy -- -D warnings`, and
      `cargo test --locked` (including `--ignored`) with `SQLX_OFFLINE=true`.
      (Done: PRs targeting master with backend changes, gated on ready-for-review
      so draft pushes stay silent. The opt-in S3 store contract test stays out of
      CI — it self-gates on `ARCHIVE_S3_INTEGRATION=1` and runs against Compose
      MinIO or R2.)
- [x] **Make app lint a real gate.** The anti-slop oxlint plugin is kept, but
      `npm run lint` fails on its style rules (`require-readable-spacing` and
      others). Either fix the findings or switch off the rules you don't want
      in `app/.oxlintrc.json`, until `npm run lint` exits 0. Add Prettier with
      `--check` in CI.
      (Done: all findings fixed, no rules disabled; oxfmt replaced Prettier,
      `npm run format:check` is the gate to wire into CI.)
- [x] **App CI.** Run `npm ci && npm run typecheck && npm test && npm run lint`
      on PRs that touch `app/**`.
      (Done: `.github/workflows/app.yml`, same trigger discipline as backend CI,
      plus `format:check`.)
- [ ] **Backup alert.** After a successful upload, `docker/backup/backup.sh`
      pings a dead-man's-switch URL (for example healthchecks.io, free tier).
      If no ping arrives within 26 hours, you get an email.
      (Code shipped in `f2c557b` — remaining: create the healthchecks.io check
      and set `BACKUP_HEALTHCHECK_URL` in the VPS env before the next deploy,
      or the backup container will refuse to start.)
      (Done: healthchecks.io check `ghostpost-backup`, 1 day period and 2 hour
      grace, configured through `BACKUP_HEALTHCHECK_URL`.)
- [ ] **Restore rehearsal.** Restore last night's backup into a throwaway VM
      once, following `docs/operations.md`. Write down anything the doc missed.
      (Skipped on purpose; revisit if the backup or restore path changes.)

### Phase 1 — Format and delete (mechanical, low risk)

- [x] `cargo fmt` the whole backend; Prettier the whole app. Commit this alone
      so later diffs stay readable.
      (Done: committed alone as `ec9862d`; oxfmt with `app/.oxfmtrc.json`
      instead of Prettier.)
- [x] Rewrite `import/commit.rs` as a readable function: one SQL statement per
      `const`, typed staging rows instead of `v["platform"].unwrap_or(...)`.
      (Done in `d80c7e3`. Staged records decode into a typed row and a
      malformed one now aborts the commit instead of publishing defaults.
      Values still reach Postgres verbatim, so its CHECK constraints remain the
      validator and the rollback contract test still fails mid-transaction.
      `import_staging_records.record_json` is `NOT NULL`, so a conflicting
      re-stage fails at stage time and never reaches commit.)
- [x] Delete dead backend code (each item verified by grep; re-check before
      deleting):
  - Done (`da96b4b`): `repository/auth.rs`, `Repositories` and
    `try_begin_idempotency`, the unused `ScanStatus`/`ScanPhase`/`ImportStatus`/
    `WorkItemStatus` enums, `create_batch*`, `record_model_attempt`,
    `insert_flag`, `insert_review_action`, `telemetry::init_or_config_err`,
    `extract::auth_service`, `session_row_client`, and `ProviderError::NotFound`.
  - Done (`b288d91`), test-only helpers: `create_tenant`, `create_user`,
    `create_import`, `insert_content_item`, `create_scan`,
    `work_items::enqueue`/`get`, `onboarding::upsert` and
    `entitlements::grant_free_beta` now live in `tests/common/fixtures.rs`.
    `repository/users.rs` and `repository/archive_imports.rs` are gone. Four
    uncalled functions were deleted instead of moved: `users::get_user`,
    both `request_cancel`s and `onboarding::get_by_id`.
  - Done (`b288d91`): `DeterministicBlobStore` moved to `tests/common/blob.rs`,
    `router::build` deleted, and `UnavailableBlobStore` deleted (the runner
    unit test uses a private local fake).
  - Done (`d000d6c`): `AppState.worker_ready`.
  - Done (`467d1ec`): the six unused non-`_tx` functions in `auth/store.rs`
    and `SealedWorkosPayload.access_token`. Webhook events are still recorded
    through `insert_webhook_event_tx` in the same transaction as the handler.
    Rollback caveat: sessions the new binary rewrites (on their next refresh)
    have no `access_token` in `workos_sessions.sealed_session`. The old binary
    requires it, so after a rollback those sessions fail to refresh with a 500
    ("sealed session decode failed") and `reseal` aborts on them.
  - Correction: `runner.rs::handle_kind` is not dead. It is the fallback for
    unknown work kinds in the production runner, so leave it.
  - Still open, found along the way: `ProviderAuthSession.access_token`
    (`auth/provider.rs`) is written but never read, the same as the sealed
    field was. And `tests/deletion_replay_contracts.rs:123-133` overwrites
    `DATABASE_URL`/`DATABASE_URL_APP` with port 5432, so it ignores any other
    local database port.
  - Done: the `content_source_aliases` table, the unused `archive_imports`
    lease columns, and the dead import-resume branch in `jobs/cancel.rs` are gone.
  - Done: `auth/local_fixture.rs` (deleted in `6728c1e`).
- [x] Delete dead app code: `useProfileQuery`, `features/lifecycle-hooks.ts`,
      `features/auth-hooks.ts`, `domain/index.ts`, `OptionPill`,
      `SocialAppRow`, `Checkbox`, `StepProgress`, `HelpStepRow`,
      `getArchiveImport`. (Done: the AsyncStorage cleanup and dependency,
      `scripts/reset-project.js`, `bun.lock`, and the Expo template assets.)
      Before removing the unused Expo packages (`@expo/ui`, `expo-blur`,
      `expo-glass-effect`, `expo-symbols`, `expo-device`, …), check each one with
      `npx expo install --check` and an export build.
      (Done in `3d78a93`, including the direct `@expo/ui`, `expo-blur`,
      `expo-device`, `expo-glass-effect` and `expo-symbols` dependencies.
      `expo-router` still installs `@expo/ui`, `expo-glass-effect` and
      `expo-symbols` transitively. `expo-constants`, `expo-linking` and
      `expo-system-ui` have no imports but were left alone: `expo-router` and
      `app.json` likely need them.)
- [x] Delete `scripts/htpc/` instead of moving it to `docs/legacy/htpc/`
      (done in `c55180d`; the runbook appendix points at git history).
      (Done: the dead SST block in `.env.example`.)
- [x] Fix doc drift: the backup time (docs say "nightly"; it runs at 10:00 UTC).
      (Done: `docs/operations.md` in `f2c557b`, the backup Dockerfile header
      comment in `c55180d`.)

### Phase 2 — Pick one of each (needs your decisions, below)

- [x] **One login flow: email code.** Done: the hosted AuthKit (PKCE) flow,
      its routes, config, `auth_flows` columns, app callback route, and
      `expo-web-browser` are gone.
- [x] **One classifier: Jev.** Done: the DeepSeek provider, the replay
      provider, `prompts/scan-v1.md`, and the DeepSeek evals data are gone.
      `stub.rs` stays for local development and tests.
- [x] **One policy table.** Define categories, reason codes, and the allowed
      category→reason mapping once, in `scans/policy.rs` or in `scan-jev`.
      `validate.rs`, `scan-jev`, evals, and the migration CHECK constraints all
      derive from it. Today they live in five places.
      (Done. The table is the leaf crate `backend/crates/scan-policy`, in
      judgment tie-break order. `scan-jev` keeps prompt text and looks up
      codes, summaries, and `max_risk`. The validator and the evals copy both
      reject a flag above that ceiling (`SCAN_RISK_ABOVE_CEILING`).
      `sort_concerns` keeps its old order, pinned by a test, because the table
      order is different. Display labels stay in `catalog.rs`. There was no
      live category CHECK to derive; `flagged_posts.category` is still
      unconstrained text. JSON schema enums are tested against the table,
      not generated.)
- [ ] **One validator.** Add `evals` to the backend workspace and have it call
      the backend's `scan::validate` instead of `evals/src/validate.rs`. Replace
      the `curl` subprocess in `evals/src/providers/jev.rs` with the backend's
      Jev provider.
- [ ] **One idempotency mechanism.** Archive reservation uses the
      `idempotency_keys` table like scans and reviews do. This also fixes the
      reserve race: two concurrent reserves with one key currently make the
      loser return a 500. Schedule `idempotency::purge_expired`, which is
      currently never called.
- [ ] **One error type.** `AppError` becomes the only error type, and its
      `IntoResponse` produces the Problem JSON. Delete `AuthProblem` and the
      three hand-written `problem()`/`db_problem()` helpers in `api/scans.rs`,
      `api/flags.rs`, and `api/profile.rs`.
- [ ] **One persistence style.** All SQL moves into per-feature `db.rs` files
      (Phase 3 moves them into folders).
- [ ] **One source of deterministic import errors.** Derive
      `reject_if_deterministic` from a method on `ImportErrorCode` instead of
      keeping a parallel string list.
- [ ] **`APP_SESSION_KEYS`.** Either use the secret (store
      `HMAC(secret, token)` instead of `SHA-256(token)`) or reduce the variable
      to a plain list of accepted key ids. Today operators generate 32-byte
      secrets that do nothing.

### Phase 3 — Reorganize into feature folders

Move files into the target layout above, one feature per commit, in this
order: `review`, `onboarding`, `entitlements`, `scans`, `archives`, `account`,
`auth`. Each move should compile and pass tests without changing behavior.
While moving:

- [ ] Split `auth/service.rs` (1,227 lines) into `login.rs`, `sessions.rs`,
      `csrf.rs`, and `webhooks.rs`. `refresh` should reuse `mint_session_in_tx`
      instead of copying it. `routes::verify_code` and `exchange` (if kept)
      share one `set_session_response` helper.
- [ ] Split `scan_posts::handle` (about 350 lines) into
      `load_inputs → pack → classify_batches → aggregate → persist_flags`, so
      the middle steps can be unit tested without Postgres.
- [ ] Move `aggregate_source_results` out of `scan-text` into `scans/`. It is
      flag policy, not text processing.
- [ ] Build the blob store once in `main.rs` (it is built twice for
      `--role all`).
- [ ] Put `WORKOS_COOKIE_PASSWORD_PREVIOUS` in `AuthConfig`, not read ad hoc in
      `crypto.rs`.

### Phase 4 — Fix known bugs

Each item needs a regression test first.

- [x] **Flag pagination.** `GET /v1/flags` sorts by risk, then `created_at`,
      then `id`, but pages with `f.id > cursor`. With random UUIDs, pages skip
      or repeat rows. Use a composite cursor `(risk_rank, created_at, id)`.
      (Done in `a13505b`. The cursor is an opaque string, not a UUID. A
      malformed cursor, including an old UUID cursor, is 422 `INVALID_CURSOR`.
      The regression test paged five rows whose UUID order disagrees with the
      sort and, before the fix, got only the first row back.)
- [x] **Stale presigned URL replay.** Replaying a reserve after 15 minutes
      returns an expired URL. Re-sign on replay, or return 409.
      (Done in `f063aac`. An open `awaiting_upload` replay re-signs the same
      key and writes the new expiry into both `upload_reservation` and
      `upload_expires_at`. A replay after the import has left
      `awaiting_upload` is 409 `UPLOAD_RESERVATION_CLOSED`, and it does not
      presign. Same import id either way.)
- [x] **`validate_csrf` lock.** It takes `FOR UPDATE`, commits, then compares,
      so the lock protects nothing. Use a plain `SELECT`.
      (Done in `d1b4207`. `refresh` and `logout` still take the row lock.
      The regression test holds that lock from another transaction and requires
      `validate_csrf` to return without waiting.)
- [x] **App logs out on network errors.** `refreshProfile` treats any error as
      unauthenticated. Only 401 should log the user out.
      (Done in `3a7065d`. Only an `ApiError` 401 clears the session. Any other
      failure sets `error` and leaves `status` and `user` alone. Follow-up:
      the shell returns null while `status === 'loading'` and nothing renders
      `auth.error`, so a network failure on cold start stays on the splash
      instead of logging the user out.)
- [x] **App status types.** `ArchiveImport.status` in
      `app/src/services/api/types.ts` lists `reserved` (the server never sends
      it) and is missing `awaiting_upload`, `parsing`, `rejected`, and
      `deleting`.
      (Done in `5426103`. The union is derived from the server CHECK list.
      Nothing in the app assigned `reserved`.)
- [x] **Unbounded tables.** Add `auth_flows` and `webhook_events` to the
      retention sweep.
      (Done in `1eaefd0`. Expired `auth_flows` are deleted whether or not they
      were consumed; unexpired rows stay. `webhook_events` older than 30 days
      are deleted. That window is a safety bound: the row is the only replay
      guard, and replaying `user.deleted` would tombstone the user again.
      The periodic sweeper now calls `purge_retention::sweep_once`; the
      `purge_retention_metadata` work item was never enqueued. Index:
      `webhook_events(processed_at)`.)

### Phase 5 — App and ops structure

- [ ] **One `/scan` route.** Rename the progress screen `app/src/app/scan.tsx`
      to `app/src/app/scanning.tsx`, so it no longer collides with
      `(tabs)/scan.tsx`.
- [ ] **One scan poller.** Drop `useScanStatusQuery` polling and read
      `scanCurrent` from `LifecycleProvider`. Wrap the provider value in
      `useMemo` (the progress screen's effect currently re-fires on every
      provider render).
- [ ] **Split `(tabs)/scan.tsx`** (568 lines) into a `useArchiveUpload(platform)`
      hook, a `PlatformUploadCard` component, and a thin screen. Reuse
      `deriveLifecycleGate`'s readiness logic instead of re-deriving it.
- [ ] **One platform catalog.** The app renders `GET /v1/platforms`. Delete
      `PLATFORM_OPTIONS`, the hardcoded `supported`/`upcoming` lists, and
      `DISPLAY_LABELS`. Keep only an icon map keyed by platform id.
- [ ] **Local login without WorkOS.** Add a `FixtureIdentityProvider`
      implementing `WorkosIdentityProvider`, selected only when
      `GHOSTPOST_ENV=development`, that accepts code `000000`. Startup refuses
      it in any other environment. Then the whole stack runs offline.
- [ ] **Deploy scripts.** Keep their behavior. Factor the shared env-allowlist
      and lock code from `deploy-vps.sh` and `restore-production.sh` into
      `scripts/lib.sh`, and use GNU `date -d` instead of the hand-written
      RFC 3339 parser in `restore-production.sh`.

## Decisions you need to make

| Decision | Recommendation | Why |
|---|---|---|
| Keep the evals project at all? | Yes, and share the backend validator | It is the only way to tell whether a question-set change made classification worse. |
| Keep the deletion ledger and replay? | Yes | Without it, restoring a backup can bring back deleted accounts, which is a privacy and legal problem. |
| Replace aws-sdk-s3 with a small hand-written client? | No | Large dependency, but boring and correct. Only revisit if the pinned versions block a Rust upgrade. |
| Keep Rust for the backend? | Yes | The code is well typed and well tested. Rewriting is the riskiest thing you could do. |

## Learning by doing

The refactor is the onboarding. Let AI do the mechanical parts (Phases 0–1)
while you still have it, and **do Phases 2–3 yourself**. Moving a feature
into its folder forces you to read every line of it, and the tests tell you
when you got it wrong.

Suggested six-week schedule:

| Week | Work | What you learn |
|---|---|---|
| 1 | Phase 0 + Phase 1 (AI-assisted); read `architecture.md` and every migration | The schema and the safety net |
| 2 | Run the stack locally; do the exercises in `architecture.md` §12; trace email-code sign-in from `auth/routes.rs` to `auth/service.rs` | Auth, the queue, sessions |
| 3 | Move `review`, `onboarding`, `entitlements` into feature folders; unify error type | HTTP layer, Problem JSON, SQLx |
| 4 | Move `scans`; split `scan_posts::handle`; unify policy table and validator | Scan pipeline, Jev, validation |
| 5 | Move `archives` and `account`; fix flag pagination with a test | Import pipeline, deletion, fenced commits |
| 6 | App Phase 5; do one full deploy and one restore rehearsal yourself | App state, release and recovery |

By the end you will have changed every part of the system at least once,
deployed it, and restored it.
