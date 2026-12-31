# Ghostpost architecture guide

This guide explains how the whole system works, why it works that way, and where
to look when something breaks. Read it top to bottom once, then use sections 11
and 12 as a reference.

Companion document: [`maintenance-plan.md`](maintenance-plan.md) describes how to
shrink and straighten the codebase so one person can own it.

---

## 0. Reading order

Study the code in this order. Each step builds on the previous one.

1. **This document**, sections 1–4.
2. **The schema.** Read `backend/migrations/*.sql` in filename order. The database
   is the real contract between every part of the system, and the later
   migrations show how the product changed.
3. **Process entry.** Read `backend/src/main.rs` and then `backend/src/api/router.rs`.
   The router file lists every HTTP endpoint on one screen.
4. **One full request.** Follow `POST /v1/scans` from `api/scans.rs::create_scan`
   into `jobs/runner.rs::process_item`, then `jobs/scan_posts.rs::handle`.
5. **The job queue.** Read `jobs/queue.rs`, `jobs/sweeper.rs`, `jobs/cancel.rs`,
   and `jobs/runner.rs`.
6. **Archive import.** Read `api/archive_imports.rs`, then `jobs/archive_import.rs::normalize`,
   then `import/archive.rs`, `import/x.rs`, `import/reddit.rs`, and `import/commit.rs`.
7. **Auth.** Read `auth/routes.rs`, then `auth/service.rs`, then `auth/store.rs`.
8. **The app.** Read `app/src/domain/lifecycle.ts`, then `app/src/app/_layout.tsx`,
   `app/src/providers/*`, and `app/src/services/api/client.ts`.
9. **Operations.** Read `docs/operations.md` next to `scripts/deploy-vps.sh`.

The fastest way to learn the system is to run it locally and watch the tables
change (section 12).

---

## 1. The product

A user signs in with an emailed 6-digit code. They answer three onboarding
questions: what is coming up (job interviews, college applications…), which
kinds of post worry them, and which networks they use. Then they upload their
X and/or Reddit data-export ZIPs. The backend parses every post, sends the posts
in batches to an LLM classifier, and stores a **flag** for each risky post. The
user reviews the flags and marks each one resolved, archived, kept, or deleted
from Ghostpost.

Ghostpost never connects to the social networks. It only reads the archive files
that the user uploads.

---

## 2. System map

```mermaid
flowchart LR
  subgraph Client
    App["Expo app<br/>(iOS / Android / web)"]
  end
  subgraph Cloudflare
    Web["app.getghostpost.com<br/>static Expo web + tiny Worker"]
    Landing["getghostpost.com<br/>Astro static + /api/waitlist Worker"]
    D1[("D1<br/>waitlist")]
    R2A[("R2 ghostpost-archives<br/>raw ZIPs + deletion ledger")]
    R2B[("R2 ghostpost-backups<br/>encrypted pg_dump")]
  end
  subgraph VPS["OVH VPS (docker compose)"]
    Caddy["Caddy :443<br/>TLS"]
    API["ghostpost-backend<br/>serve --role all<br/>(HTTP API + worker)"]
    PG[("Postgres 17")]
    Backup["backup container<br/>pg_dump | age"]
  end
  WorkOS["WorkOS<br/>identity + email codes"]
  Jev["TypeSafe / Jev<br/>LLM classifier"]

  App -->|HTTPS JSON| Caddy --> API
  App -->|presigned PUT| R2A
  Web -.serves.-> App
  Landing --> D1
  API --> PG
  API --> R2A
  API --> WorkOS
  API --> Jev
  Backup --> PG
  Backup --> R2B
```

One Rust binary does everything on the server. `serve --role all` runs the HTTP
API and the background worker in the same process. Both share one Postgres
database. The worker gets its jobs from the `work_items` table, so the system
needs no Redis and no message broker.

---

## 3. Repository layout

| Path | What it is | Size (approx.) |
|---|---|---|
| `backend/` | Rust (Axum + SQLx) API and worker, one binary | 14k lines src, 9.5k lines tests |
| `backend/crates/scan-text` | Pure library: clean post text, split it into batches, merge per-post results | 1k lines |
| `backend/crates/scan-jev` | Pure library: the production classifier's question set and answer interpretation | 1k lines |
| `backend/migrations/` | SQLx migrations, applied by `ghostpost-backend migrate` | 20 files |
| `evals/` | Separate Cargo project that scores the classifier against gold data (offline stub or live Jev) | |
| `app/` | Expo SDK 57 app (React Native + web) | 4.8k lines |
| `landing/` | Astro marketing site + waitlist Worker on Cloudflare | |
| `docker-compose.yml` | Local stack: Postgres, MinIO (local S3), migrate, backend | |
| `docker-compose.prod.yml` | Production stack: Postgres, migrate, api, Caddy, backup | |
| `docker/` | Caddyfile, backup image, Postgres/MinIO init scripts | |
| `scripts/` | Deploy, restore, VPS bootstrap, secrets generation, smoke tests | |
| `docs/` | `operations.md` (production operations runbook), this guide | |

---

## 4. Data model

All tables live in Postgres. Every row carries a `tenant_id`, and primary and
foreign keys are composite `(tenant_id, id)`. Each user gets exactly one tenant
at signup. The tenant is only an isolation key: no organizations exist, and no
membership table exists.

**Tenant isolation is enforced by the application, not by row-level security.**
Every query must filter on `tenant_id`, and handlers also check `user_id`. The
composite foreign keys stop a row in one tenant from referencing a row in
another tenant.

| Group | Tables | Purpose |
|---|---|---|
| Identity | `tenants`, `users` | One tenant per user. `users.workos_user_id` links to WorkOS. `users.deleted_at` marks a tombstoned (deleted) user. |
| Sessions | `auth_flows`, `auth_sessions`, `workos_sessions` | `auth_flows`: one row per login attempt (single use). `auth_sessions`: Ghostpost sessions, stored only as SHA-256 hashes. `workos_sessions`: the WorkOS refresh token, encrypted with AES-GCM. |
| Onboarding | `onboarding_profiles` | The three onboarding answers, the disclosure consent, and `revision` for optimistic concurrency. |
| Archives | `archive_imports`, `import_staging_records`, `import_index_entries`, `archive_import_content_items` | One row per uploaded ZIP, including `coverage_gaps` (known missing content sections; `NULL` means never computed for pre-CRO-31 rows). The staging and index tables are scratch space during parsing. The link table maps imports to content. |
| Content | `content_items`, `deleted_content_keys` | One row per normalized post or comment, deduplicated on `(tenant_id, source_logical_id)`. `content_created_at` is the post's date from the archive (nullable; never guessed). `deleted_content_keys` keeps only keyed identifiers for locally deleted posts. |
| Scans | `scans`, `scan_archive_imports`, `scan_batches`, `model_attempts` | A scan run, the imports it covers, each LLM batch, and each LLM HTTP call. Attempts store only hashes, token counts, cost, and latency, never text. |
| Review | `flagged_posts`, `review_actions` | One flag per risky post per scan, plus an audit row for each user action. |
| Billing | `entitlement_grants`, `entitlement_usages` | Server-side entitlements. `free_beta` grants review access, unlimited rescans, 2 platforms, and the 100 most recent posts; paid product keys are unbounded (the service treats them as unlimited platforms and posts). Active paid grants take precedence over `free_beta`; expired and revoked grants are excluded, and scan-exhausted or review-denied grants fall through to the next active grant. |
| Infrastructure | `work_items`, `work_item_attempts`, `idempotency_keys`, `webhook_events`, `ghostpost_restore_guard` | The job queue, an audit row per job attempt, HTTP idempotency, WorkOS webhook deduplication, and a guard used only during database restores. |

Two database roles exist. `ghostpost_migrator` owns the schema and runs
migrations. `ghostpost_app` can only read and write rows (DML), so a SQL
injection cannot alter the schema. `db/migrate.rs` refreshes the grants after
each migration run.

---

## 5. The core flows

### 5.1 Sign-in (email code)

```mermaid
sequenceDiagram
  participant A as App
  participant B as Backend
  participant W as WorkOS
  A->>B: POST /v1/auth/send-code {client, email}
  B->>B: insert auth_flows(state, hash(exchange_secret), email, expiry)
  B->>W: send magic code
  B-->>A: {state} + web: gp_auth_init cookie / native: exchangeSecret in body
  A->>B: POST /v1/auth/verify-code {state, email, code[, exchangeSecret]}
  B->>B: flow unused, unexpired, same client, proof matches (constant time)
  B->>W: authenticate code
  W-->>B: user + access/refresh tokens
  B->>B: one tx: find or create tenant+user (+free_beta grant),<br/>consume flow, seal WorkOS tokens, create auth_session
  B-->>A: web: gp_session HttpOnly cookie / native: bearer token
```

The code lives in `auth/routes.rs::{send_code,verify_code}` and
`auth/service.rs::{send_magic_code, verify_magic_code, complete_login, mint_session_in_tx}`.

Key points:

- `state` can appear in URLs, so it is not treated as proof. The
  **exchange secret** is the proof. On web it travels only in an HttpOnly
  cookie scoped to `/v1/auth`. On native it lives in SecureStore.
- The backend generates the session token randomly and stores only its SHA-256
  hash. The system uses no JWTs and no app-level signing key.
- WorkOS tokens never reach the app. The backend keeps the refresh token
  encrypted in `workos_sessions`.

**Each request then authenticates as follows.** The `AuthSession` extractor
(`auth/extract.rs`) reads `Authorization: Bearer` first and the `gp_session`
cookie second. It hashes the token, looks it up in `auth_sessions`, and rejects
the token if it is expired, revoked, issued under a retired key id, or owned by
a tombstoned user.

**Web mutations get extra checks** in `enforce_web_mutation_guards`: `Origin`
must be allowed, the `Sec-Fetch-Site` and `Sec-Fetch-Mode` headers must be
same-site, and an `X-CSRF-Token` header must be present. The app fetches the
CSRF token from `GET /v1/auth/csrf`. Every fetch rotates the token. On a 403,
the app fetches a new token and retries once (`app/src/services/api/client.ts`).

**Refresh** (`POST /v1/auth/refresh`) locks the session row with `FOR UPDATE`
and calls WorkOS while holding the lock. That way, two concurrent refreshes
cannot both spend the same rotating refresh token. Refresh also issues a new
app token and revokes the old one. In the app, `refreshSession` is
single-flight: concurrent 401 responses share one refresh call.

### 5.2 Onboarding

`GET/PUT /v1/me/onboarding` reads and writes `onboarding_profiles`. Each `PUT`
carries the `revision` the client last saw (compare-and-swap). The allowed
answer values live in `auth/catalog.rs`. In the app, `domain/onboarding.ts::mergeOnboarding`
ensures that `currentStep` only ever moves forward.

### 5.3 Archive upload and import

```mermaid
sequenceDiagram
  participant A as App
  participant B as Backend API
  participant S as R2 / MinIO
  participant Q as work_items
  participant W as Worker
  A->>B: POST /v1/archive-imports {platform, contentLength, contentType}
  B->>B: insert archive_imports(status=awaiting_upload)
  B-->>A: presigned PUT bound to length, type, If-None-Match:*
  A->>S: PUT bytes directly (never through the API)
  A->>B: POST /v1/archive-imports/{id}/complete
  B->>S: HEAD → check length/type, pin ETag
  B->>Q: same tx: status=queued, enqueue import.normalize
  W->>Q: claim (lease)
  W->>S: GET with If-Match: ETag → temp file + sha256
  W->>W: fingerprint = HMAC(tenant,user,sha256) → duplicate?
  W->>W: SafeArchive::index → parse X / Reddit → stage rows
  W->>B: fenced commit: staging → content_items, status=ready
  W->>S: delete raw ZIP
```

The API never handles ZIP bytes. The presigned URL is bound to exact
`Content-Length`, `Content-Type`, and `If-None-Match: *`. Storage therefore
accepts only the reserved bytes, and only once. `blob/signed_put.rs` builds the
signature by hand.

**The ETag pin.** `complete` records the object's ETag. Every later read sends
`If-Match: <etag>`. If anyone replaces the object, the read fails with 412, and
the import is rejected instead of parsing different bytes.

**Duplicate detection.** The fingerprint is
`HMAC(key, tenant_id || user_id || sha256(bytes))`, unique per
`(tenant, platform)`. The same file uploaded by two different users never
deduplicates and never reveals that the files are equal. If the same user
uploads the same file twice, the second import links to the first import's
content (`finish_duplicate`) and copies its format metadata and
`coverage_gaps`. A legacy ready holder whose readable items have no stored post
date or whose `coverage_gaps` is `NULL` is reparsed once instead: the
fingerprint moves to the new import, which fills dates and computes gaps. The
new import records the holder in `reparse_of_import_id`, which makes the commit
merge-only: it refreshes existing rows and never inserts a missing logical ID
(posts purged before identifiers existed stay gone). The link persists after a
successful commit; rejection, failure, cancellation or deletion returns the
fingerprint to the still-ready holder so the next identical upload stays
merge-only.

**Coverage gaps.** At parse time the worker records which allowlisted content
sections were actually absent in `archive_imports.coverage_gaps`: Reddit
`posts.csv`/`comments.csv` and X tweets/`note-tweet.js`/`deleted-tweets.js`.
The small finite vocabulary lives in `import/gaps.rs`; gaps are never inferred
from date holes. Exact-duplicate imports copy the holder's gaps.

**Safe ZIP parsing** (`import/archive.rs::SafeArchive`). Before reading any
content, the parser scans the ZIP's central directory and rejects path
traversal, symlinks, nested ZIPs, encryption, unknown compression, duplicate
names, and compression bombs. All limits live in `import/limits.rs`.

**Streaming.** A blocking thread (`import/pipeline.rs::produce`) parses entries
and sends records through a bounded channel to an async consumer, which writes
them to `import_staging_records`. Memory stays flat regardless of archive size.
The test `import_pipeline_e2e::large_archives_import_with_bounded_peak_memory`
asserts this.

**Platform parsers.**
- **X** (`import/x.rs`): X exports are JavaScript files (`window.YTD... = [...]`).
  `read_js_array` is a hand-written streaming reader for them. `XResolver`
  links note tweets, edit chains, retweets, and quotes. For edited tweets, only
  the newest revision is kept.
- **Reddit** (`import/reddit.rs`): GDPR CSV files. `[deleted]` and `[removed]`
  rows become tombstones.

Both parsers retain a strictly validated canonical HTTPS live-post link when
the archive provides one: X derives `https://x.com/i/web/status/<tweet_id>` from
the numeric tweet id, and Reddit builds
`https://www.reddit.com/r/<sub>/comments/<post>/` (adding `comment/<id>/` for
comments) from the archive permalink. The flag API returns it as `sourceUrl`,
or `null` when missing; existing X rows can still derive it from their numeric
`source_revision_id`, while old Reddit rows without a retained permalink stay
`null`. The app only opens allowlisted canonical URLs and says Ghostpost did
not change the live post. Purge paths clear `source_url` with the content body.

**Fenced commit** (`import/commit.rs::commit_staged`). Inside one transaction,
the commit first checks that this worker still owns the lease on the
`import.normalize` job. Only then does it copy staged rows into
`content_items`. A worker whose lease expired cannot publish stale data.

**Backfill, ordering and dates.** Re-importing a larger export inserts older
logical IDs and links overlapping ones to the same canonical `content_items`
row, so there are no duplicates and no automatic scan is started. On conflict
the commit syncs `content_state`, `record_type`, `text_format`, `authorship`,
`kind`, body, title, HMAC and source link. X edit revisions are ordered by
their numeric revision ID, so an older archive uploaded later cannot replace a
newer revision. When ordering cannot be known (non-numeric IDs or a conflicting
same-revision payload), the existing row wins; the older import still links
the canonical item. Source-deleted/removed records are terminal and hide any
flags that reference the content (`hidden_at`), matching `delete_local`.
`content_created_at` is written from the archive record; existing rows stay
`NULL` until a re-import fills them, and coverage reports them as undated
instead of guessing a date.

**Deleted content identity.** `delete_local` sets `deletion_pending_at`, hides
flags and enqueues `purge_content`. Before purging, the worker stores an
HMAC-SHA256 of `tenant_id + platform + source_logical_id` in
`deleted_content_keys` using the current `ARCHIVE_FINGERPRINT_KEYS` version;
no text, URL or raw ID is retained. Lookup tries every configured key version,
so rotation does not forget older identifiers. The retention sweeper uses the
same purge path. Import commit and purge serialize on an advisory lock for the
account's content, skip records matching a retained identifier or an existing
pending/purged row (recording the identifier when pending), and therefore
never resurrect a post deleted from Ghostpost. Posts purged before this
feature shipped have no identifier and cannot be recognized. Account deletion
removes the identifiers with the user's other local data.

Import statuses: `awaiting_upload → queued → parsing → normalizing → ready`, or
`failed`, `rejected`, `cancelled`, `deleting`, or `deleted`. The raw ZIP is
deleted right after a successful import, and in any case within 24 hours
(`sweep_due`).

### 5.4 Scan

1. **Create** (`api/scans.rs::create_scan`). One transaction does all of the
   following: claim the idempotency key, check the entitlement, check the
   platform limit when the entitlement has one, lock the imports (all must be
   `ready`), check that no other scan is active, insert `scans` with a snapshot
   of the entitlement's `post_limit`, snapshot the canonical onboarding
   concerns and coming-up choices onto the scan, link the imports, and enqueue
   a `scan_posts` work item. If two requests race past the active-scan check,
   the partial unique index `scans_one_active_per_user_idx` stops the second
   one. A NULL `post_limit` on the scan means unlimited; legacy scans also have
   NULL counts and are never described as partial.
2. **Load** (`jobs/scan_posts.rs::handle`). The worker loads the user's
   `content_items` for those imports, ordered by `content_created_at`
   descending (unknown dates last) with a stable tie-break, and applies the
   scan's `post_limit` snapshot. It stores the number of selected posts
   (`scanned_post_count`) and the total eligible count before the limit
   (`total_eligible_post_count`) on the scan; the dashboard, review list, and
   notifications use those counts to describe a partial scan. It then uses the
   scan's snapshot as the scan policy (legacy scans without a snapshot fall
   back to onboarding and save one). The same snapshot is kept for the scan's
   lifetime, so editing onboarding later does not change an existing scan's
   classification or order.
3. **Pack** (`scan-text::pack_batches`). The worker cleans the text (HTML
   entities, URLs, whitespace) and splits long posts at paragraph, then
   sentence, then word, then grapheme boundaries. Then it packs the pieces
   greedily into token-budgeted batches. Each batch ID is an HMAC over its
   contents and the classifier's question-set hash, so the same input always produces the same ID.
4. **Classify** (`run_batch_with_budget`). The worker calls the provider
   (`scan/llm/*`, chosen by `SCAN_LLM_PROVIDER`; production uses `jev`). Each
   batch gets at most 5 HTTP calls and 2 valid responses (one retry after a
   validation failure), and exponential backoff on transport errors.
5. **Validate** (`scan/validate.rs::parse_and_validate`). This is the trust
   boundary: the model's output is untrusted input. It must be exactly one JSON
   value with the right item indexes, an allowed category, and reason codes that
   match that category. Every evidence quote must be an exact substring of the
   post. For reposts ("amplified" content), the output must not say "you wrote".
6. **Aggregate** (`scan-text::aggregate_source_results`). This merges the
   results for a post's segments into one result per post. The highest risk
   wins, then the highest confidence. At most 3 reasons and 3 evidence quotes
   are kept.
7. **Persist** (`scan/persist.rs`). The worker writes one `flagged_posts` row
   per flagged post and sets the scan to `succeeded`. Each flag also stores a
   context-weighted `rank_score` computed from the scan-time snapshot. The
   review list and dashboard preview sort by risk level first, then
   `rank_score` descending, then `created_at` descending, then `id`; legacy
   flags have `rank_score = 0` and keep the old order without a ranking note.
   It updates `progress` (0–100) and `phase` as it goes, and the app polls
   those fields.

**The Jev provider** (`crates/scan-jev`) does not ask the model for free-form
JSON. It asks TypeSafe's "System One" API structured questions: first a screen,
then confirm, risk, reason, and evidence questions. It assembles the
`scan-output.v1` JSON itself, caps risk in code, and then the same validator
runs on the result.

### 5.5 Review

- `GET /v1/flags`, `GET /v1/flags/{id}`, and `GET /v1/dashboard` are read-only.
  Each one first checks `entitlement.review_access`. The list response includes
  the scan's stored `ranking` snapshot (or `null` for legacy scans), and flag
  payloads include `sourceUrl` (or `null`) and `date` from
  `content_items.content_created_at` (or `null` for rows without a stored post
  date; the import timestamp is never presented as the post date).
- `GET /v1/coverage` returns per imported platform the count of distinct
  readable, non-purged items linked to at least one ready import (excluding
  deleted/removed tombstones and items linked only to deleted/cancelled
  imports), the post-date range, the undated count and the gaps still present
  across all ready imports whose gaps are known (a complete re-import clears an
  earlier partial import's gap). `itemCount` is the imported-items figure;
  `eligibleCount` applies the shared scan eligibility predicate (non-empty
  text after Unicode trim, accepted authorship, readable state) so the Scan
  screen's pre-start total matches the scan's `totalEligiblePostCount`.
- `POST /v1/flags/{id}/review-actions` accepts one of `resolve`, `archive`,
  `keep`, or `delete_local`. It locks the flag, checks that `expectedStatus`
  equals the current status (optimistic concurrency), and writes a
  `review_actions` audit row.
- `delete_local` marks the post `deletion_pending_at`, hides its flags, and
  enqueues `purge_content`, which deletes the stored text. It **never** calls
  the social network.

### 5.6 Account deletion

1. `DELETE /v1/me` immediately tombstones the user (`deleted_at`), revokes all
   sessions, cancels the user's other jobs, and enqueues `account.purge`.
2. The worker runs `auth/purge.rs::handle_account_purge` in checkpointed stages:
   - It writes a **deletion marker** to R2 (`deletion-ledger/v1/...`, a
     create-once object).
   - **Local stage:** it deletes the raw archives in R2, then the user's scans,
     content, imports, deleted-content identifiers, sessions, and onboarding
     profile, and nulls the user's personal data. Then it records
     `local_purged_at` in the job payload.
   - **Provider stage:** it deletes the user in WorkOS (a 404 counts as
     success), writes a receipt to R2, and records `provider_purged_at`.
3. Each stage's checkpoint is saved before the next stage starts. A retry
   therefore resumes where the last attempt failed and never recreates
   personal data.

**Why an R2 ledger exists at all.** Suppose you restore last Tuesday's database
backup. Every account deleted since Tuesday would come back. The ledger in R2
survives database restores. `ghostpost-backend deletion replay --restore-point …`
re-applies every deletion recorded after the restore point, before the API is
allowed to serve traffic. `ghostpost_restore_guard` is an UNLOGGED table, so a
restored database starts with it empty, and replay fails until the restore
script deliberately seeds a token. This guarantees that a deletion cannot be
skipped by accident. Restore replay removes the account's retained
deleted-content identifiers along with its local data. Per-post `delete_local`
is not in the R2 ledger: restoring a backup taken before that deletion can
still bring the post back, unchanged from the prior guarantee.

---

## 6. Backend internals

### 6.1 Startup (`main.rs`, `cli.rs`)

| Command | What it does |
|---|---|
| `ghostpost-backend migrate [--dry-run]` | Applies migrations as `ghostpost_migrator` under a Postgres advisory lock, then refreshes grants. |
| `ghostpost-backend serve --role api\|worker\|all` | Starts the HTTP server and/or the worker loop. Production runs `all`. |
| `ghostpost-backend deletion replay --restore-point T` | Used only by `scripts/restore-production.sh`. |
| `ghostpost-backend auth reseal-workos-sessions` | Re-encrypts WorkOS refresh tokens after `WORKOS_COOKIE_PASSWORD` is rotated. |

`run_serve` creates one cancellation token and starts the API task and the
worker task. When it receives SIGTERM, or when either task dies, it cancels the
token and waits up to `SHUTDOWN_DEADLINE_SECS` before aborting the tasks.

The Postgres pool connects lazily. `/health/live` returns 200 whenever the
process is up. `/health/ready` runs `SELECT 1`, and it reports not-ready while
`RESTORE_REPLAY_PENDING=true`.

### 6.2 HTTP layer (`api/`)

- `router.rs` lists every route and configures CORS (credentials allowed,
  origins from `AUTH_WEB_ORIGINS`).
- Errors are returned as RFC 7807 `application/problem+json` (`api/problem.rs`,
  `error/mod.rs`). The app parses them in `app/src/services/api/problem.ts`.
- Every mutation requires an `Idempotency-Key` header. Scan creation and review
  actions store the response in `idempotency_keys` and return the stored
  response on replay (`api/idempotency.rs`). Archive reservation instead stores
  its response on the `archive_imports` row (`reserve_idempotency_key`).
- `product_dto.rs` converts database rows into the JSON shapes the app
  expects: labels, dates, gauge values.

### 6.3 Job queue (`jobs/`)

The queue is Postgres. A job is a row in `work_items`.

```mermaid
stateDiagram-v2
  [*] --> pending
  pending --> running: claim (FOR UPDATE SKIP LOCKED,<br/>attempt_count+1, lease)
  running --> succeeded: commit_success (fenced)
  running --> pending: commit_failure (backoff 2^(n-1)s ≤300s)<br/>or defer (refunds attempt)<br/>or sweeper: lease expired
  running --> failed: attempt_count ≥ max_attempts
  running --> cancelled: cancel_requested_at set
  pending --> cancelled
  pending --> failed: sweeper: exhausted
```

- **Claim** (`queue.rs::claim_one_tx`). Picks the highest-priority due job with
  `FOR UPDATE SKIP LOCKED`, so several workers never take the same row. It sets
  `lease_owner = INSTANCE_ID` and `lease_expires_at = now + WORKER_LEASE_SECS`,
  and inserts a `work_item_attempts` row.
- **Heartbeat** (`runner.rs`). A background task extends leases this worker
  owns every `WORKER_HEARTBEAT_SECS`.
- **Fencing.** Every state change includes
  `WHERE lease_owner = $me AND status = 'running'`. If the worker lost its
  lease (it was paused too long and another worker took the job), its update
  matches zero rows. It then marks only its own attempt as `lost_lease` and
  leaves the job alone.
- **Sweeper** (`sweeper.rs`, `cancel.rs`, every `WORKER_SWEEPER_SECS`). It
  returns jobs with expired leases to `pending`, fails jobs that ran out of
  attempts, and applies cancellation requests.
- **Dispatch** (`runner.rs::process_item`). An if-chain on `kind`:

| `kind` | Handler | Enqueued by |
|---|---|---|
| `import.normalize` | `archive_import::normalize` | `POST /v1/archive-imports/{id}/complete` |
| `import.purge_raw` | `archive_import::purge_job` | `DELETE /v1/archive-imports/{id}` |
| `scan_posts` | `scan_posts::handle` | `POST /v1/scans` |
| `purge_content` | `purge_content::handle` | review action `delete_local` |
| `purge_retention_metadata` | `purge_retention::handle` | retention sweep |
| `account.purge` | `auth::purge::handle_account_purge` | `DELETE /v1/me`, WorkOS `user.deleted` webhook |

`(tenant_id, kind, dedupe_key)` is unique, so a job cannot be enqueued twice.

### 6.4 Blob storage (`blob/`)

The `BlobStore` trait covers presigned PUTs, HEAD, ranged GET with `If-Match`,
delete, and the deletion ledger. Production uses `S3BlobStore` (aws-sdk-s3)
against Cloudflare R2. Local development uses MinIO. The AWS crates are pinned
to exact versions in `Cargo.toml`; upgrade them together or not at all.

### 6.5 Configuration

All configuration comes from environment variables. `config/mod.rs` and
`auth/config.rs` validate them at startup, so a missing or malformed value
stops the process before it serves traffic. `.env.production.example` is
the authoritative list: the deploy script refuses to deploy if any key in that
file has no value. Each key is tagged `[USER]` (you provide it), `[GENERATED]`
(`scripts/generate-production-secrets.sh` creates it), or `[FIXED]`.

Key rings (`APP_SESSION_KEYS`, `ARCHIVE_FINGERPRINT_KEYS`, `SCAN_BATCH_HMAC_KEYS`)
are JSON arrays of `{id, secret}`. New values always use the **last** key.
**These must stay the same across restores and migrations**: changing them
breaks fingerprints, batch IDs, sessions, or deleted-content identifiers.
`ARCHIVE_FINGERPRINT_KEYS` entries use `{version, secret}`; keep previous
versions configured so older deleted-content identifiers remain matchable.

---

## 7. The app (`app/`)

**Navigation is driven by one pure function.** `domain/lifecycle.ts::deriveLifecycleGate`
turns server state into one of five values:

| Gate | Condition | Screens mounted |
|---|---|---|
| `welcome` | not signed in | `/welcome`, `/login` |
| `onboarding` | onboarding not completed | `/onboarding/*` |
| `awaiting_import` | some selected platform has no `ready` import, or no successful scan yet, or no review access | `(tabs)` (archive upload) |
| `scanning` | the latest scan is queued or running | `/scan` (progress) |
| `app` | scan succeeded and review access granted | `(tabs)`, `/review/*` |

`app/_layout.tsx` wraps each group in `Stack.Protected`, so a screen exists
only when its gate allows it. Test new routing rules by adding rows to
`lifecycle.test.ts`.

**State.**
- `AuthProvider` holds the user and `sessionGeneration`.
- `LifecycleProvider` runs four queries (onboarding, imports, current scan,
  entitlement) and polls imports and scans while they are in progress.
- Everything else uses TanStack Query hooks in `features/hooks.ts`.
- Query keys start with `['ghostpost', sessionGeneration, userId]`
  (`features/query-keys.ts`). After logout or login, no cached data from the
  previous user can show.

**Transport.** `services/api/client.ts::apiRequest` is the only way the app
talks to the API. It attaches the bearer token (native) or sends the cookie
(web), manages CSRF, refreshes the session once on a 401, and converts problem
JSON into `ProblemError`. `services/api/http.ts` maps each endpoint to a
function.

**Uploads.** `services/api/archive-upload.ts`: on web, `fetch(PUT)` with the
picked `File`; on native, `expo-file-system`'s `File.upload` streams the file
from disk. The JS thread never holds the ZIP in memory.

**Web deploy.** `npm run deploy:web` runs `app/scripts/deploy-web.sh`, which
exports a static site, renames the dynamic routes (`prepare-web-dist.mjs`),
runs `wrangler deploy`, and records the release in GitHub Deployments (the
`app` environment, which triggers the app E2E workflow). Cloudflare cannot
serve a path containing `[id]`, so `worker/index.ts` rewrites `/review/<id>` to
a hidden `_dynamic/review-id.html` shell. **If you add a dynamic route, update
both of those files.**

**Native.** `npm run ios` / `npm run android` (Expo prebuild). The repo has no
EAS config and no store release pipeline.

---

## 8. Landing site (`landing/`)

Astro builds a static site, which Cloudflare Workers serves as static assets.
Only `/api/*` runs the Worker (`worker/index.ts`, about 57 lines), which accepts
`POST /api/waitlist`. Each request passes through a rate limit (5 per 60 s per
IP) and a honeypot field, then goes into D1 with
`INSERT … ON CONFLICT DO NOTHING`. Duplicate signups are silent, so the
response never reveals whether an address is already listed. GitHub Actions
deploys the site on every push to `master` (`.github/workflows/landing.yml`).
`bun run waitlist` exports the signups.

---

## 9. Production and operations

`docs/operations.md` is the full runbook (setup, deploy, restore, verification,
moving hosts). In brief:

- **Host:** one OVH VPS running `docker-compose.prod.yml`. Only Caddy publishes
  ports (80/443). Postgres is reachable only on the internal network.
- **Deploy** (`scripts/deploy-vps.sh <sha>`, run from your laptop):
  1. `git archive` the commit and copy it over SSH.
  2. Copy the env file.
  3. Pull the commit's backend and backup images from GHCR. The deploy stops
     here, before touching anything running, if they are not published.
  4. Stop the API and run migrations.
  5. Start the API and wait for readiness.
  6. Run the health smoke against the public URL, confirming that the
     responding IP is this VPS.
  7. Only then switch the `current` symlink and record the release in GitHub
     Deployments (`api` environment).

  The script keeps the last 5 releases. `--rollback <sha>` switches back, but
  it refuses if that release would need a schema downgrade. Releases older than
  migrations 19 and 20 (which dropped columns) cannot be rolled back to; see the
  runbook's release notes.
- **Backups:** the `backup` container runs `pg_dump | age` once a day at 10:00 UTC
  (`BACKUP_HOUR_UTC`) and uploads the result to R2 `ghostpost-backups`. The R2
  lifecycle keeps 14 days. The decryption key exists **only on your laptop**
  (`~/.config/ghostpost/backup-age.key`), so also keep a copy in your password
  manager.
- **Restore** (`scripts/restore-production.sh`): decrypts locally, streams the
  dump into an empty database in one transaction, runs migrations and deletion
  replay, and writes `.database-restored`. Then you run a normal deploy.
- **Secrets:** they live in `~/.config/ghostpost/production.env` (laptop,
  mode 600), `/opt/ghostpost/.env.production` (VPS), GitHub secrets
  (`CLOUDFLARE_API_TOKEN`, `WORKOS_E2E_API_KEY`), and the WorkOS and
  Cloudflare dashboards.
- **CI** (`.github/workflows/`): backend, app and landing checks run on ready PRs
  and on pushes to `master`. Each push to `master` also publishes the production
  images to GHCR (`images.yml`), and landing changes deploy. The app E2E suite
  runs against production. Jobs use GitHub-hosted `ubuntu-latest` runners
  (switching to Luxor Agent Cloud is tracked as CRO-46); see "Images and CI" in
  the runbook.

---

## 10. Invariants you must not break

| Rule | Where it is enforced | What breaks if you violate it |
|---|---|---|
| Every query filters on `tenant_id` (and handlers check `user_id`) | All SQL; composite FKs | One user sees another user's posts |
| Queue state changes include `lease_owner = $me AND status = 'running'` | `jobs/queue.rs`, `import/commit.rs` | Two workers both finish a job; stale data overwrites fresh data |
| The app role cannot run DDL | `db/migrate.rs` grants, `docker/postgres-prod-init.sh` | SQL injection could drop tables |
| Key rings keep old keys; new values use the last key | `auth/keys.rs`, `jobs/archive_import.rs::fingerprint_key`, `scan_posts::load_batch_keys` | Sessions, dedup fingerprints, or batch IDs stop matching |
| Model output passes through `parse_and_validate` before persistence | `jobs/scan_posts.rs::run_batch_with_budget` | Hallucinated quotes or categories reach users |
| `model_attempts` stores hashes, not text | `scan/persist.rs`; test `scan_worker_e2e` | Post text leaks into logs and tables kept beyond deletion |
| Deletion writes the R2 marker before deleting anything | `auth/purge.rs` | A database restore brings deleted accounts back |
| Raw ZIPs are read only with `If-Match` on the pinned ETag | `jobs/archive_import.rs::spool_pinned` | Parsing a file that someone replaced after upload |
| Deploy stops the API before migrating | `scripts/deploy-vps.sh` | Old code writes through a half-migrated schema |
| Migrations are append-only; never edit an applied migration | SQLx checksums | `migrate` refuses to run in production |

---

## 11. Tests

| Suite | Command | Needs |
|---|---|---|
| Backend unit + contract | `cd backend && cargo test --locked` | Postgres from `docker compose -f docker-compose.postgres.yml up -d` plus `DATABASE_URL*`; several non-`#[ignore]` tests use the database |
| Backend Postgres-only | `cargo test --locked -- --ignored --test-threads=1` | Same |
| S3 contract | `ARCHIVE_S3_INTEGRATION=1 cargo test --locked --test archive_store_s3_contract -- --ignored` | MinIO from root `docker-compose.yml` |
| Local upload smoke | `GP_TEST_SESSION=… bash scripts/local-upload-smoke.sh` | Full local stack + a real session |
| App unit | `cd app && npm test` | none |
| App typecheck | `cd app && npm run typecheck` | none |
| App lint | `cd app && npm run lint` (oxlint with the vendored anti-slop plugin, then `expo lint`) | none; oxlint currently reports style errors, so this does not pass yet |
| App auth E2E | `cd app && E2E_BASE_URL=… E2E_WORKOS_API_KEY=… npm run test:e2e` | Deployed app + WorkOS key |
| Landing | `cd landing && bun run check && bun run test:e2e` | none |
| Evals | `cd evals && cargo run -- run --report reports/ci.json` (see `evals/README.md`) | none for the default stub provider; `TYPESAFE_API_KEY` for `--provider jev` |

The backend test files are the most precise spec of intended behavior. When
you are unsure what code should do, search `backend/tests/` for the symbol.

---

## 12. Running it and watching it work

```bash
cp .env.example .env            # fill WorkOS test keys + generated keys
bash scripts/local-up.sh        # postgres, minio, migrate, backend
EXPO_PUBLIC_API_URL=http://localhost:8080 npm --prefix app run web -- --localhost
```

`SCAN_LLM_PROVIDER` defaults to `stub-deterministic`, which classifies posts
locally by hash, at no cost and with no network access. Set it to `jev` with
`TYPESAFE_API_KEY` to use the real classifier.

Watch the system with `psql` (`docker compose exec postgres psql -U postgres ghostpost`):

```sql
-- job queue right now
SELECT kind, status, attempt_count, max_attempts, lease_owner,
       lease_expires_at, run_after, last_error
FROM work_items ORDER BY created_at DESC LIMIT 20;

-- why did a job fail? one row per attempt
SELECT attempt_number, lease_owner, outcome, error_text, started_at, finished_at
FROM work_item_attempts WHERE work_item_id = '<id>' ORDER BY attempt_number;

-- imports and scans
SELECT id, platform, status, item_count, created_at FROM archive_imports ORDER BY created_at DESC;
SELECT id, status, phase, progress, error_code FROM scans ORDER BY created_at DESC;

-- what the classifier did (cost, latency, failures)
SELECT * FROM model_attempts ORDER BY created_at DESC LIMIT 20;
```

Exercises that teach the important mechanisms:

1. Upload a fixture from `backend/tests/fixtures/x/` and watch the `archive_imports.status` column change.
2. Upload the same file again and confirm that `duplicate_of_import_id` is set.
3. Kill the backend while it is parsing (`docker compose kill backend`), start
   it again, and watch the sweeper reclaim the expired lease and retry the job.
4. Start a scan and watch `scan_batches` and `model_attempts` fill.
5. Delete the account from the profile screen and watch `account.purge` run its
   two stages.

### Where to look when…

| Symptom | First place to look |
|---|---|
| Import stuck in `queued` or `parsing` | `work_items` for `import.normalize`; backend logs; `last_error` |
| Import `rejected` | `archive_imports.error_code`; `import/mod.rs::ImportErrorCode` |
| Scan `failed` | `scans.error_code`; `model_attempts` rows for that scan; `scan/llm/mod.rs::ScanLlmError::code` |
| Users logged out unexpectedly | `auth_sessions.revoked_at`; refresh errors in logs; `APP_SESSION_KEYS` changed? |
| 403 on every web mutation | CSRF: `Origin` not in `AUTH_WEB_ORIGINS`, or cookie and API on different hostnames |
| API not ready after deploy | `/health/ready`; `RESTORE_REPLAY_PENDING`; Postgres container health |
| Backup missing | `docker compose -f docker-compose.prod.yml logs backup` on the VPS |

---

## 13. Glossary

| Term | Meaning |
|---|---|
| **Tenant** | Isolation key; exactly one per user. |
| **Flow** | One login attempt (`auth_flows`), single use, expires in 10 minutes. |
| **Exchange secret** | Proof that the client finishing a login also started it. |
| **Seal / unseal** | AES-256-GCM encrypt / decrypt with a key derived from `WORKOS_COOKIE_PASSWORD`. |
| **Lease** | Time-limited ownership of a job by one worker (`lease_owner`, `lease_expires_at`). |
| **Fence** | The `lease_owner = $me` condition that makes a stale worker's writes match nothing. |
| **Defer** | Put a job back without counting an attempt (used while a duplicate import is still in progress). |
| **Staging** | Scratch rows written while parsing, copied to `content_items` in the fenced commit. |
| **Fingerprint** | Keyed HMAC of an archive, used to detect a user uploading the same file twice. |
| **ETag pin** | Recorded object version; all reads require it to match. |
| **Batch** | A group of post segments sent to the LLM in one request. |
| **Segment** | Part of a long post that was split to fit a batch. |
| **Amplified** | Content the user reposted or quoted rather than wrote. |
| **Tombstone** | A user row with `deleted_at` set, kept until purge finishes. |
| **Deletion ledger / marker** | Create-once objects in R2 that record deletions, so they can be replayed after a database restore. |
| **Restore guard** | UNLOGGED table holding a token hash; deletion replay refuses to run without it. |
| **Gate** | The app's lifecycle state (`welcome`… `app`) that decides which screens exist. |
