# Production operations runbook

How production is built, deployed, verified, backed up, restored, and moved.

Production is split across four places:

- **OVH VPS** (Debian, Docker Compose): the backend (`serve --role all`, API and
  worker), PostgreSQL, Caddy for TLS, and the backup job. SSH target:
  `GHOSTPOST_HOST` (no default; set it to `user@host`). The concrete IPv4, IPv6
  and provider hostname are kept in the operator's private notes, not in this
  repository.
- **Cloudflare**: the Expo web app at `app.getghostpost.com` and the landing site
  at `getghostpost.com` (Workers static assets), the landing D1 waitlist, DNS,
  and two R2 buckets.
- **GitHub**: Actions builds the backend and backup images and publishes them to
  the GitHub Container Registry (GHCR). See [Images and CI](#images-and-ci).
- **External services**: WorkOS (sign-in) and the scan classifier (Jev).

Every piece is a Docker image or an S3-compatible bucket. The only thing a
client sees change when the VPS moves is where `api.getghostpost.com` resolves.

Initial provisioning was verified on 2026-11-13: Debian 13.4 amd64, 2 vCPU,
3.8 GiB RAM, a 40 GiB root filesystem and 2 GiB swap. Re-measure with `nproc`,
`free -h` and `df -h /var/lib/docker` before resizing or adding services.

## Topology

```mermaid
flowchart LR
  U[Browser / Expo app] -->|HTTPS| WEB[Cloudflare Workers static assets<br/>app.getghostpost.com]
  U -->|HTTPS API, DNS-only A record| CADDY
  U -->|presigned PUT, direct| R2[(R2 bucket ghostpost-archives)]
  subgraph VPS [OVH VPS: Debian, Docker Compose]
    CADDY[Caddy :80/:443] --> API[backend serve --role all<br/>api:8080, internal]
    API --> PG[(Postgres 17)]
    BK[daily pg_dump] --> PG
  end
  API -->|S3 API| R2
  BK -->|encrypted dump| R2B[(R2 bucket ghostpost-backups)]
  API --> WorkOS
  API --> LLM[scan classifier]
```

| Piece | Where | Notes |
|---|---|---|
| Expo web | Cloudflare Workers static assets | `EXPO_PUBLIC_API_URL=https://api.getghostpost.com` at build time |
| API + worker | OVH VPS, Docker Compose | Internal `api:8080`; reached only through Caddy |
| TLS | Caddy on the VPS, ACME certificates in the persistent `caddy-data` volume | The only service publishing ports: TCP 80 and 443 |
| Postgres 17 | OVH VPS, its own container and volume | Separate migrator (DDL) and `ghostpost_app` (DML) logins; port not published |
| Archive uploads | R2 `ghostpost-archives`, prefix `archive-imports/` | Uploads go straight to R2, so archive bodies never pass through the API host |
| Deletion ledger | Same bucket, prefix `deletion-ledger/v1/` | Protected by an R2 bucket lock retention rule |
| Backups | R2 `ghostpost-backups` | Daily `pg_dump`, encrypted with `age` before upload |

Everything in R2 stays within the 10 GB free tier, because raw archives expire
after a day.

## Stack and ports

Compose project `ghostpost`, file `docker-compose.prod.yml`. It differs from the
local `docker-compose.yml`: there is no MinIO (storage is R2), Postgres has no
published port, the backend and backup images are pulled from GHCR instead of
built, and `restart: unless-stopped` applies everywhere except `migrate`. JSON
logs go to the local Docker driver with rotation.

| Service | Role | Exposure |
|---|---|---|
| `postgres` | PostgreSQL 17, volume `postgres-data` | none |
| `migrate` | One-shot `migrate` with migrator credentials and only the DDL env | none |
| `api` | `serve --role all` (HTTP API and worker), listens on `api:8080`; waits for `migrate` to complete successfully | internal network only |
| `caddy` | TLS terminator, `docker/Caddyfile`, volumes `caddy-data` (`/data`) and `caddy-config` (`/config`); proxies `api.getghostpost.com` to `api:8080` | TCP 80 and 443 |
| `backup` | Daily `pg_dump | age -r <pubkey>`, uploaded to `s3://ghostpost-backups/...` | none |

Only Caddy publishes host ports, and only TCP 80 and 443; HTTP/3 (UDP) is
disabled in the Caddyfile. PostgreSQL 5432 and the API's 8080 must never be
published.

Keep a host firewall that allows inbound TCP 22, 80 and 443 and drops the rest.
Docker publishes ports through its own netfilter rules, which bypass simple
`ufw allow` ordering, so the firewall is a second line, not the control that
keeps 5432 and 8080 closed. The control is the compose file: do not add
`ports:` to any service except `caddy`.

## Images and CI

### Production images

`.github/workflows/images.yml` builds both images for `linux/amd64`. The VPS
only pulls them; no deploy path builds anything there.

| Image | Source |
|---|---|
| `ghcr.io/peterrauscher/ghostpost-backend` | `backend/Dockerfile`, target `runtime-ci` |
| `ghcr.io/peterrauscher/ghostpost-backup` | `docker/backup/Dockerfile` |

- **Tags.** The first 12 characters of the commit SHA, which is the release name
  `deploy-vps.sh` uses and exports as `GHOSTPOST_RELEASE`, plus the full SHA.
  There is no `latest`.
- **When it publishes.** On every push to `master`, whatever files changed, and
  on a manual run on `master`. GitHub runs it once per push, for the pushed head:
  in a push of several commits, only the last one gets images. Pull requests that
  touch the images and manual runs on other refs build without pushing.
- **What can be deployed.** Only a commit with published images. Push it to
  `master` and wait for the `images` run to pass, then deploy:
  `gh run list --workflow images.yml --commit <full-sha>`. To retry a failed run,
  use `gh run rerun <run-id>`.
- **Provenance.** Each image carries its commit in the
  `org.opencontainers.image.revision` label. The deploy refuses a pulled image
  whose label is not the commit being released.
- **Secrets.** None are passed to the build. Runtime configuration comes only
  from `/opt/ghostpost/.env.production`.
- **Build cache.** Local Docker and Compose builds use `runtime` by default.
  They reuse Cargo's registry and compiled crates on the same builder, even
  across dependency updates. Actions uses `runtime-ci` because cache mounts
  don't travel between runners. Only `master` writes the layer cache. Source
  and migration changes reuse the dependency layer when the builder base,
  toolchain, manifests and lockfile are unchanged. When adding a workspace
  crate, include its manifest and package name in the `dependencies` stage.
- **Retention.** Do not delete GHCR tags for releases you may roll back to.

**Package visibility.** GHCR creates a package as private even when the
repository is public. After the first `images` run on `master`, set both packages
to public (GitHub profile → Packages → the package → Package settings → Change
visibility). The VPS then pulls anonymously and holds no registry credential.
Check from any machine that is not logged in to GHCR:

```bash
docker manifest inspect ghcr.io/peterrauscher/ghostpost-backend:<short-sha>
docker manifest inspect ghcr.io/peterrauscher/ghostpost-backup:<short-sha>
```

**If the packages become private**, log the deploy user in once on the VPS with
a classic personal access token that has only `read:packages`. Docker stores it
in that user's `~/.docker/config.json`, and the deploy script needs no change:

```bash
read -rs GHCR_TOKEN   # paste the token; it stays out of shell history
printf '%s' "$GHCR_TOKEN" | ssh "$GHOSTPOST_HOST" 'docker login ghcr.io -u peterrauscher --password-stdin'
unset GHCR_TOKEN
```

### CI runners

Every workflow runs on GitHub-hosted `ubuntu-latest` runners. Standard runner
minutes are free for this public repository. Moving CI to Luxor Agent Cloud is
deferred and tracked as CRO-46 (it requires the repository to live under a
GitHub organization).

| Workflow | Runs on |
|---|---|
| `images` | push to `master`, ready PRs, manual |
| `backend` | push to `master`, ready PRs, merge queue, manual |
| `app` | push to `master`, ready PRs, merge queue, manual |
| `landing` | push to `master`, PRs, manual |
| `app-auth-e2e` | daily, web app release, manual |
| `Heimdall` | ready same-repository PRs |

All except the `images` push, the end-to-end suite and Heimdall are limited to
the paths they check. Push triggers cover `master` only. A push to a branch with
a ready PR already runs CI through the PR, so a trigger on all branches would run
every job twice; pushes to drafts and to branches without a PR run nothing.

## One-time setup

Order for a new environment: SSH key, bootstrap, R2, DNS, WorkOS, secrets,
[published images](#production-images), then
[`--prepare`](#bash-scriptsdeploy-vpssh---prepare-sha).

### SSH key access (verified, private)

Never put a password in chat, a commit, a script or a shell history file shared
with others. Password authentication is used once, privately, to install a key.

1. Trust the host key deliberately. Compare the fingerprint that `ssh` shows on
   first connect with the one in the OVH panel or console. Do not accept it
   blindly.
2. Install the existing public key yourself, in your own terminal:
   `ssh-copy-id -i ~/.ssh/<key>.pub "$GHOSTPOST_HOST"`.
3. In a **new** terminal, verify key-only login actually works:
   `ssh -o PasswordAuthentication=no -o PreferredAuthentications=publickey "$GHOSTPOST_HOST" true`.
4. Only after step 3 succeeds, run the [bootstrap script](#debian-bootstrap)
   with the verified session still open. It disables SSH password
   authentication itself (only when key access and sudo are confirmed) and
   reloads `sshd`; re-run step 3 afterwards.

Every script below uses plain `ssh` with `GHOSTPOST_HOST`; export it before
running them.

### Debian bootstrap

Run once on a fresh host, after the SSH key session above is verified. Use the
script; the list after it only explains what it does.

```bash
ssh "$GHOSTPOST_HOST" 'sudo bash -s' < scripts/bootstrap-vps.sh
```

Argument 1 is optional: it names the deploy user that will own
`/opt/ghostpost` and run the deploy scripts, and defaults to the sudo-invoking
user (the SSH login). It must already exist, hold an authorized SSH key and
have sudo rights. The script is idempotent and safe to re-run: it checks state
first, never resets the firewall, never rewrites `authorized_keys`, and only
hardens `sshd` after validating key access and `sshd -t` (it reloads `sshd`,
it does not restart it, so the open session survives). It does not print
secrets.

What it does, for Debian bullseye, bookworm or trixie on amd64 or arm64 only:

1. Installs base packages (`ca-certificates`, `curl`, `gnupg`, `jq`, `rsync`,
   `ufw`, `unattended-upgrades`) and enables automatic security updates, with
   no automatic reboot.
2. Adds a 2 GiB swapfile only if the host has no swap and more than 12 GiB of
   disk is free.
3. Configures `ufw`: allow SSH (22 and the configured `sshd` ports), 80 and
   443, default deny incoming, IPv4 and IPv6. Rules are added before enabling,
   so the current session is never cut off.
4. Installs Docker Engine and the Compose plugin from Docker's official Debian
   apt repository, after checking the repository key fingerprint, with bounded
   `json-file` logging (20 MB, 5 files) merged into `daemon.json`. No
   convenience script is used.
5. Adds the deploy user to the `docker` group (log out and back in for it to
   apply).
6. Creates `/opt/ghostpost`, `releases` and `backups` owned by the deploy
   user with mode **0750** (not 755). The `chmod` is non-recursive, so existing
   releases and volumes are not re-owned.
7. Disables SSH password, keyboard-interactive and root login through
   `/etc/ssh/sshd_config.d/00-ghostpost-hardening.conf`, but only if the deploy
   user has an authorized key and full sudo; otherwise it warns and skips.

Afterwards, confirm from a new session that `docker compose version` and
`docker info` work for the deploy user without `sudo`, and that
`sudo ufw status` shows 22, 80 and 443 only.

### R2 and Cloudflare

Already in place for current production; listed for rebuilds.

- Bucket `ghostpost-archives`:
  - Lifecycle: delete `archive-imports/` objects after 1 day, and abort
    incomplete multipart uploads after 1 day.
  - Bucket lock on `deletion-ledger/v1/` with retention of 21 days.
  - CORS: origin `https://app.getghostpost.com`, method `PUT`, allowed headers
    `content-type` and `if-none-match`.
- Bucket `ghostpost-backups`: lifecycle deletes objects after 14 days.
- Two R2 API tokens, each scoped to one bucket with Object Read & Write: one for
  the backend, one for backups.
- Worker for the Expo web export on `app.getghostpost.com`. The static export's
  dynamic routes (`review/[id]`) must resolve; see `app/worker/index.ts` and
  `app/scripts/prepare-web-dist.mjs`.

### DNS

- `api.getghostpost.com` is a DNS-only **A** record to the VPS public IPv4
  address, so Caddy answers directly and ACME validation reaches the VPS.
  Manage it in Cloudflare DNS.
- Add an **AAAA** record for the VPS public IPv6 address only after you have
  verified from outside the VPS that IPv6 reaches Caddy on 80 and 443 and the
  certificate is served. An AAAA that does not answer breaks clients that
  prefer IPv6.
- Leave all `app.` and `getghostpost.com` records alone.
- The old HTPC tunnel `CNAME` was replaced at the 2026-11-13 cutover.

### Certificates

Caddy gets and renews the `api.getghostpost.com` certificate through ACME. It
needs:

- the A record resolving to this VPS before the first request,
- inbound TCP 80 and 443 reachable from the internet,
- the `caddy-data` volume (`/data`) persisted. It holds the account and
  certificates; do not delete it during redeploys (`docker compose down -v` is
  forbidden here). Recreating it reissues and can hit CA rate limits,
- outbound access to the CA.

`/config` (`caddy-config`) holds Caddy's autosaved configuration.

### WorkOS

- Authentication → Methods: enable **Magic Auth** for six-digit email-code
  sign-in. Enterprise SSO alone cannot authenticate personal email accounts.
- Authentication → Features: keep **Sign-up** enabled so first-time users can
  create an account.
- Branding → Display name: **Ghostpost**. Without this override, authentication
  emails use the WorkOS team name. WorkOS currently sends them from
  `no-reply@workos-mail.com`.
- Webhook: `https://api.getghostpost.com/v1/webhooks/workos`.
- No redirect URIs are needed: sign-in is email-code only.

### Secrets

The source of truth is `~/.config/ghostpost/production.env` on your laptop
(mode 600). The deploy scripts ship only the keys listed in
`.env.production.example` to `/opt/ghostpost/.env.production` (mode 600,
gitignored). Only `SENTRY_DSN` is optional. `scripts/generate-production-secrets.sh`
fills the generated ones. Keep an `age`-encrypted copy in your password manager.

- Database: `POSTGRES_SUPERUSER_PASSWORD`, `POSTGRES_MIGRATOR_PASSWORD`,
  `POSTGRES_APP_PASSWORD`. PostgreSQL's init script creates the migrator and
  `ghostpost_app` logins when `--prepare` first starts an empty database.
- WorkOS: `WORKOS_*`, `APP_SESSION_KEYS`.
- Scan classifier: `SCAN_LLM_PROVIDER=jev`, `TYPESAFE_API_KEY`.
- Keys: `ARCHIVE_FINGERPRINT_KEYS`, `SCAN_BATCH_HMAC_KEYS`.
- Storage: the R2 account id and tokens (`R2_*`), consumed by the compose file
  as `ARCHIVE_BUCKET=ghostpost-archives`, `ARCHIVE_S3_REGION=auto`, the
  account's `r2.cloudflarestorage.com` endpoint and path-style addressing.
  Uploads are signed for the same endpoint, so browsers PUT straight to R2.
- **Keep every encryption, session, fingerprint and HMAC key and the database
  role passwords identical across restores and host moves.** See
  [Same keys and single writer](#same-keys-and-single-writer).
- `CLOUDFLARE_TUNNEL_TOKEN` is no longer an allowed key.
- The backup private key `~/.config/ghostpost/backup-age.key` stays on your
  laptop and is never shipped.

## Sentry error reporting

Use separate Sentry projects. A public DSN routes events to one project. Omit
it and rebuild or redeploy that surface to turn reporting off.

| Project | Where to set its DSN |
|---|---|
| `ghostpost-backend` (Rust) | `SENTRY_DSN` in the private production env file above, for the API and background worker |
| `ghostpost-app` (React Native) | Export `EXPO_PUBLIC_SENTRY_DSN` in the app build environment |
| `ghostpost-landing` (browser and Cloudflare Worker) | GitHub Actions variable `LANDING_SENTRY_DSN` in the `landing` environment |

Enable **Prevent Storing of IP Addresses** in Sentry. Keep replay, request
capture and user identification off. For external uptime, monitor
`https://api.getghostpost.com/health/ready` for a 200 response. It checks
Postgres, not worker progress. The backup already pings Healthchecks.io.

`npm run deploy:web` tags errors with the first 12 characters of the commit,
as does the API. For source maps, set `EXPO_PUBLIC_SENTRY_DSN`, `SENTRY_ORG`
(organization slug) and `SENTRY_AUTH_TOKEN` (Sentry organization token with
`org:ci`) in `app/.env.production.local` (mode 600, gitignored) or export
them in the build shell. Web deploys upload maps to `ghostpost-app` and
remove them before publishing. For native builds, provide the variables
before Expo prebuild and during the release build. Never put the token in
a public variable, the VPS env file or source control.
Expo reports JavaScript exceptions on web, Android and iOS. Native OS crash
reports bypass the JavaScript filter and are disabled.

## Scripts and interfaces

All scripts run from a laptop checkout. Inputs:

| Variable | Value |
|---|---|
| `GHOSTPOST_HOST` | required: SSH target, `user@host` |
| `GHOSTPOST_ENV_FILE` | `~/.config/ghostpost/production.env` (must already exist, mode 600) |
| `GHOSTPOST_DEPLOY_RECORD` | `0` skips recording the release in GitHub Deployments; default records it in the `api` environment with the operator's authenticated `gh` |
| Remote root | `/opt/ghostpost` |

Scripts deploy a selected immutable Git SHA (`git archive`), never the working
tree, and pull the [images](#production-images) published for that SHA. Release
directories live in `/opt/ghostpost/releases/<short-sha>`. The
release commit must contain the tested feature and all its callers, while
leaving unrelated unfinished work out.

| Command | Does | Never does |
|---|---|---|
| `bash scripts/deploy-vps.sh --prepare <sha>` | Ships the release and allowlisted secrets, pulls the backend and backup images, starts PostgreSQL until healthy | Application migrations, API, workers, Caddy, backups, DNS, any claim of being live |
| `bash scripts/restore-production.sh --release <sha> --backup <age dump> --restore-point <RFC3339> [--identity <age key>]` | Decrypts locally, streams into the fresh database, runs the release's migrations, seeds the restore guard, runs `deletion replay`, then atomically writes `/opt/ghostpost/.database-restored` | Copies the key or plaintext to the server, restores into a non-empty database or while the API, worker or Caddy runs, has reset/drop/force flags |
| `bash scripts/deploy-vps.sh <sha>` | Takes the deploy lock, pulls the images, migrates, starts `api` (waits for internal readiness), then `caddy` and `backup`; smokes the public API; only after the smoke passes, updates `/opt/ghostpost/current` and `deploys.jsonl` | Runs on a fresh target before `.database-restored` exists; silently skips public verification; marks a release current before the smoke passes; rolls back automatically |
| `bash scripts/deploy-vps.sh --rollback <sha>` | Restarts a retained release that was deployed successfully before, pulling its images if they are no longer local, if the database has every migration it contains; same public smoke before marking it current | Runs migrations, downgrades the database, overwrites secrets or data, switches back to a stale host, or proves an older binary works on the newer schema |

### `bash scripts/deploy-vps.sh --prepare <sha>`

Stages a host without going live. It ships the release and secrets, pulls the
backend and backup images, and starts PostgreSQL until healthy. That is all.

It does **not** run application migrations, start the API or worker, start
Caddy or the backup service, change DNS, or declare the release live.
PostgreSQL's one-time initialisation (roles and extensions from
`docker/postgres-prod-init.sh`) does happen, because it is part of starting a
fresh database.

### `bash scripts/restore-production.sh`

```bash
bash scripts/restore-production.sh \
  --release <sha> \
  --backup <local age-encrypted dump> \
  --restore-point <RFC3339> \
  [--identity <local age key>]
```

`--identity` defaults to `~/.config/ghostpost/backup-age.key`. Run it after
`--prepare` of the same release. Behaviour:

- Decrypts **locally** and streams the plaintext to the target over SSH. The age
  private key and the plaintext dump never reach the server's disk.
- Checks that the staged release directory matches the selected commit (full
  tree and env hashes), and refuses otherwise. `--release` is a Git SHA; the
  marker and release directory use its first 12 hex characters.
- Refuses to restore into a database that already holds application objects,
  or if the API, worker, Caddy or backup service is running.
- Restores with `pg_restore --single-transaction --exit-on-error` as the
  migrator role, so the restore commits entirely or not at all, then refreshes
  the `ghostpost_app` grants.
- Runs the selected release's migrations.
- Seeds the restore guard (`backend/migrations/20260727000015_restore_guard.sql`)
  and runs the backend's `deletion replay` (`RESTORE_DATABASE_URL`,
  `RESTORE_GUARD_TOKEN`, `RESTORE_POINT`, with `RESTORE_REPLAY_PENDING=true`)
  against the preserved R2 deletion ledger for markers newer than
  `--restore-point`, **before** any API or worker starts.
- Only after replay and sanity checks succeed does it atomically write
  `/opt/ghostpost/.database-restored`, JSON
  `{"release","restorePoint","restoredAt"}` (dates in UTC, `Z`) with no secrets.

There are no reset, drop or force-overwrite flags. Once the restore transaction
has committed, the script records `/opt/ghostpost/.restore-state` (release,
restore point, SHA-256 of the backup file and stage). If migration or replay
then fails, no marker is written and nothing is started. Fix the cause and
re-run the **identical** command (same release, same backup bytes, same
restore point): it resumes at migrate and replay without restoring again. Do
not delete the partially promoted database to retry. A different or replaced
backup, release or restore point, or a populated database without matching
state, is refused; that case needs a deliberate human decision about the
database, not a flag. A failed transfer that never committed leaves the
database empty and can simply be re-run. Do not hand-edit the marker or the
state file.

### `bash scripts/deploy-vps.sh <sha>`

Normal deployment. On a fresh target it **refuses** unless
`/opt/ghostpost/.database-restored` exists. It also refuses a commit older than
the GHCR images. Otherwise it ships the release, then:

1. takes `/opt/ghostpost/.deploy.lock` and pulls the release's backend and
   backup images from GHCR. If either is missing or was built from another
   commit, it stops here: the installed env file and all running services are
   untouched,
2. starts PostgreSQL, stops the API/worker, and runs `migrate` with
   `--interactive=false`; pulls finish before this short maintenance window.
   A migration failure leaves the old writer stopped rather than letting it
   write against a partially changed schema,
3. starts `api`, waits for its internal `/health/ready`, then starts `caddy`
   and `backup`,
4. smokes the actual requested public API (`https://api.getghostpost.com`): it
   waits for `/health/ready`, then runs the health smoke. The script does not
   silently skip public verification. The default production smoke must also
   verify that the public connection's peer IP is one of the target VPS's
   global IPs, so a healthy old API still answering at the name cannot pass for
   the new release. If the name does not resolve to the VPS yet, the smoke
   fails; you may override the URL (`GHOSTPOST_API_URL`) only for deliberate
   isolated verification, and the override is recorded in the deploy log,
5. only after step 4 passes, re-checks that the `api` container runs this
   release and is ready, then updates `/opt/ghostpost/current`, appends to
   `deploys.jsonl` and keeps the five newest releases.

If any check fails, `current` and `deploys.jsonl` are not updated. Services
already started stay running and nothing is rolled back automatically; fix the
cause and re-run (each step is idempotent), or run `--rollback` to a known
release.

A brand-new database with no restore (no users yet) is a separate decision from
a migration of existing data; do not create `.database-restored` by hand to get
around the refusal.

### `bash scripts/deploy-vps.sh --rollback <sha>`

Restarts a release that is already on the host and was previously deployed
successfully (listed in `deploys.jsonl` as a deploy or rollback). It uses the
release's local images and pulls any that are missing from GHCR, before touching
a running service. It runs no migrations, never downgrades the database, never
overwrites secrets or data, and never switches back to a stale host.

Releases deployed before images moved to GHCR (`4232ecd44083`, `16f99f8b5463`
and `5778e5be69f8`) were built on the VPS and exist only there, as
`ghostpost-backend:<short-sha>` and `ghostpost-backup:<short-sha>`. They can be
rolled back to only while those local images remain, so do not prune them until
newer releases have replaced them. Their commits are not on `master`; if the
script reports `unknown commit`, run `git fetch origin <full-sha>` first (the
full SHAs are in `/opt/ghostpost/deploys.jsonl`).

It refuses if the target release contains migrations that the database has not
applied. Beyond that, the script does **not** prove an older binary works on
the current schema: migrations are not guaranteed to be expand-only, and
compatibility of the older release with the newer schema and data is the
operator's responsibility. After the restart it goes through the same public
smoke and only then marks the release current.

### Release notes

- **Coordinated app release.** Build the selected commit's web export with
  `EXPO_PUBLIC_API_URL=https://api.getghostpost.com` and run
  `app/scripts/prepare-web-dist.mjs` before updating the backend, then publish
  the prepared assets with Wrangler after the backend is healthy. The combined
  command `npm --prefix app run deploy:web` performs export, preparation and
  deployment when prebuilding separately is unnecessary.
- **GitHub Deployments.** Every release is recorded in the repository's
  Deployments section, one environment per surface: `landing` (the landing
  workflow), `app` (`npm --prefix app run deploy:web`) and `api`
  (`deploy-vps.sh`, deploy and rollback). The scripts record themselves through
  `scripts/github-deployment.sh`: it is created before the release ships, marked
  `success` with the live URL only once the release is actually serving
  (`current` switches), and marked `failure` if the deploy aborts. `--prepare`
  records nothing. Recording is advisory: it needs an authenticated `gh` as the
  operator, and a missing or signed-out `gh` only prints a warning.
  `GHOSTPOST_DEPLOY_RECORD=0` skips it.
- **Migrations that block rollback.** Rollback to a release older than a
  contracting migration breaks the product. After migration 17 (three-step
  onboarding), migration 19 (`auth_flows` drops its PKCE columns, so older
  releases cannot sign anyone in) and migration 20 (drops unused tables and
  columns, including `model_attempts.cache_hit_tokens`, so older releases fail
  every scan), fix forward rather than restoring an older binary. Migration 25
  (CRO-31) is additive, but a binary older than CRO-31 ignores
  `deleted_content_keys`: re-imports during such a rollback can restore posts
  deleted from Ghostpost, and account deletions leave identifiers behind until
  the new binary's retention sweep runs. Prefer fixing forward.

## Verification after a deploy

A green deploy proves only the minimal public API checks (health and the peer-IP
check), not these journeys. Run them against the deployed backend, and prove a
new encrypted backup restores into an isolated throwaway database before relying
on the backup path.

1. **Health.** `scripts/smoke-health.sh https://api.getghostpost.com`, plus a
   valid certificate from Caddy.
2. **Sign-in journey.** Real sign-up, sign-in, logout and account deletion at
   `app.getghostpost.com` against the VPS API (the `app/e2e/auth.spec.ts`
   suite, below).
3. **Archive flow, with a dedicated test account.** A real Reddit export and a
   real X export through the R2 PUT flow, each reaching `ready`; a scan reaching
   `succeeded` with flags; a review action on a flag; and account deletion:
   its rows and sessions are gone, its R2 keys are gone, and a ledger marker
   plus the provider-complete companion exist. Use an account that completed a
   scan and review, not just an empty account. Account purge deletes owned scans
   first so their scan/archive links cascade before imports are removed; another
   account's scans must remain untouched. The populated-account regression is
   `backend/tests/account_purge_archive_contracts.rs`
   (`cargo test --locked --test account_purge_archive_contracts -- --ignored`
   against a migrated test Postgres).
4. **Encrypted backup.** After the first scheduled run (or a manual `once`), a
   new `postgres/YYYY/MM/DD/*.dump.age` object exists in R2, is non-empty, and
   decrypts locally with `~/.config/ghostpost/backup-age.key`.

Save a report with status codes, IDs and timings (no archive content) as
`smoke-reports/<sha>.json` on the VPS.

### Browser sign-in suite

`app/e2e/auth.spec.ts` drives real WorkOS sign-up/sign-in, logout, and account
deletion against the deployed app in Chromium and mobile WebKit; see
[the app E2E instructions](../app/README.md#authentication-browser-e2e). Run
`npm run test:e2e` from `app/` with `E2E_BASE_URL` and `E2E_WORKOS_API_KEY`
loaded from your secret store. The HTML report, journey evidence, screenshots,
and videos are retained in `app/e2e/artifacts/`; failed local runs also retain
traces. CI records none, because traces contain session cookies and its
artifacts are public.

The `app-auth-e2e` GitHub workflow runs daily, manually, and on every web app
release: `npm --prefix app run deploy:web` records the release in the `app`
deployment environment, and the workflow starts when that deployment succeeds
with `APP_E2E_BASE_URL` (default `https://app.getghostpost.com`) as its
environment URL. It verifies the release that was just published, not unshipped
PR code; a VPS/API deploy does not start it. Repository secret
`WORKOS_E2E_API_KEY` contains the dedicated `ghostpost-e2e` WorkOS key. This is
deployed-release verification, not a pre-deployment gate. It does not replace
the archive/scan/review/storage journey above or physical iPhone/Home Screen
verification.

## Archive uploads on R2

R2 has no presigned POST and no object versioning (Cloudflare's R2 S3
compatibility table lists `GetBucketVersioning`/`PutBucketVersioning` as
unsupported, and presigned URLs only cover GET/PUT/HEAD/DELETE). It does support
atomic conditional writes (`If-None-Match: *` on `PutObject`) and `If-Match` on
reads, which is all the upload contract uses:

1. **Reserve** returns `{ id, upload: { method: "PUT", url, headers }, expiresAt }`.
   The URL is a SigV4 presigned PUT (`backend/src/blob/signed_put.rs`) that signs
   `content-length` (the declared size), `content-type`, `host`, and
   `if-none-match: *`. Any other length or type fails the signature, and a
   replayed PUT returns 412.
2. **Complete** runs `HEAD`, checks size and type, and pins the object's ETag in
   `archive_imports.raw_storage_etag` and the `import.normalize` payload.
3. **The worker** reads with `If-Match: <etag>`. Bytes changed after completion
   return 412, which becomes a deterministic `integrity_mismatch` rejection; the
   replaced bytes are purged, never parsed.
4. **Purge** deletes by key and clears `raw_storage_etag`, since a single-part
   ETag is the content's MD5 and must not outlive the bytes.
5. **Deletion ledger** entries are written with `If-None-Match: *`; an existing
   entry is accepted only if byte-identical.

Clients send the returned headers verbatim. The browser uses
`fetch(url, { method: 'PUT', headers, body: file })`. Native uses
`File.upload(url, { httpMethod: 'PUT', uploadType: BINARY_CONTENT, headers })`
from `expo-file-system`, which streams from disk with a fixed `Content-Length`
(`expo/fetch` would buffer the whole file in JS memory and override
`Content-Type` with the file's guessed type).

Proof on the Compose stack (MinIO):

| Check | Command |
|---|---|
| Store contract: short body 403, wrong type 403, exact 200, replay 412; pinned reads fail after an out-of-band overwrite; ledger create-once | `ARCHIVE_S3_INTEGRATION=1 cargo test --locked --test archive_store_s3_contract -- --ignored` (archive env from `backend/.env.example`; needs MinIO running) |
| Full stack: reserve, PUT, replay 412, complete, worker normalizes, raw purged, anonymous GET denied | `GP_TEST_SESSION=… bash scripts/local-upload-smoke.sh` |

A native device upload is not covered by either check.

## Backups and restore

- The `backup` service writes `postgres/YYYY/MM/DD/<timestamp>.dump.age` at
  10:00 UTC daily (`BACKUP_HOUR_UTC` in `docker-compose.prod.yml`) to R2
  `ghostpost-backups` (lifecycle: 14 days). The private age key stays on the
  laptop at `~/.config/ghostpost/backup-age.key`; it is never copied to the VPS.
- RPO is 24 hours, and backups are kept 14 days. After each successful upload
  the service pings the healthchecks.io check `ghostpost-backup`
  (`BACKUP_HEALTHCHECK_URL`; period 1 day, grace 2 hours). If no ping arrives
  within 26 hours, healthchecks.io emails the project's email integration. A failed
  ping is logged as `backup_ping_failed` but does not fail the backup. Failure
  details are in `docker compose -f docker-compose.prod.yml logs backup` on the
  VPS.
- Ledger retention (21 days) is longer than backup retention plus 7 days. A
  restored dump can't bring back an account deleted after it was taken, because
  `deletion replay` re-applies newer ledger markers first.
- `scripts/restore-production.sh` performs the restore (see
  [its section](#bash-scriptsrestore-productionsh)); only after it writes
  `.database-restored` may `scripts/deploy-vps.sh <sha>` start production.
- The first manual OVH backup, `postgres/2026/11/13/20261113T182336Z.dump.age`,
  was decrypted and restored into isolated PostgreSQL on 2026-11-13: 26 tables,
  16 applied migrations, and all application tables owned by the migrator. The
  rehearsal target had no network or published ports and was removed afterwards.
- Rehearse restoration into an isolated throwaway target. A separate
  deletion-replay rehearsal should include an account deleted after the dump.

### Stale restore

List the current objects in R2 before choosing a backup; never treat a filename
in an old deployment report as the latest backup. A stale restore loses accounts,
imports, scans and reviews written after its snapshot. It needs explicit
acceptance of that data loss. Having the tool is not authorisation.

If you accept it:

- The backup must fall within the 21-day ledger retention. Only successful replay
  stops deleted accounts from reappearing; it must finish before any traffic.
- Deleted users' WorkOS state is independent of the database; replay is what
  re-applies the provider-side deletions the ledger records, so it must succeed
  before traffic.
- Users who signed up after the backup may have WorkOS identities with no
  database rows [INFERENCE]. Plan how they re-onboard.

## Moving to a new host

The 2026-11-13 cutover from the old HTPC VM to this VPS followed this procedure.
The source writers were stopped before the final dump at `2026-11-13T18:19:20Z`;
that encrypted dump was restored and deletion replay completed before starting
the VPS API. Public health and the VPS peer-IP check passed, and the released
authentication suite passed all 8 Chromium/mobile-WebKit cases. A valid-format
**synthetic** X + Reddit smoke also passed upload, normalization, scan (14
flags), review and populated-account purge against the real providers. This does
not establish compatibility with raw user exports: the approved redacted Reddit
comments fixture has unprefixed/empty parent IDs rejected by the parser, and its
original raw ZIP is unavailable. Do not relax parsing just to accommodate that
fixture. The sanitized deployment report is in `/opt/ghostpost/smoke-reports/`
on the VPS.

Procedure:

0. [Bootstrap](#debian-bootstrap) the host through the verified key session.
1. `--prepare <sha>`. Confirm Postgres is healthy and nothing else runs.
2. Obtain a data source, in order of preference:
   1. **Fresh final dump** from the live source database, taken after the old
      API and workers stop accepting writes. Encrypt it with the production
      `BACKUP_AGE_RECIPIENT` and keep the ciphertext locally.
   2. **Latest R2 backup** if the source is unreachable (see
      [Stale restore](#stale-restore)).
3. `restore-production.sh` with `--restore-point` set to a time **at or before**
   the start of the dump's snapshot: the recorded timestamp taken just before
   starting `pg_dump` for a final dump, or the timestamp in the backup filename
   for an R2 backup (the backup service takes it just before it starts the
   dump). Never use the time the dump finished: a deletion made while the dump
   was running may be absent from its snapshot, and a restore point after the
   snapshot start would make replay skip that ledger marker. An earlier restore
   point only replays more markers.
4. Add the DNS record ([DNS](#dns)) and wait for it to resolve.
5. `deploy-vps.sh <sha>`; Caddy obtains the certificate on first request.
6. Run the [verification](#verification-after-a-deploy).
7. **Stop the old backup scheduler** on the source, and any remaining service
   that writes to or dumps the old database. Two active backup writers produce
   two interleaved histories in the same R2 prefix, and a dump of the old
   database is stale by definition.

### Same keys and single writer

- Reuse the previous values of `ARCHIVE_FINGERPRINT_KEYS`,
  `SCAN_BATCH_HMAC_KEYS`, `APP_SESSION_KEYS`, `WORKOS_COOKIE_PASSWORD`, the
  database passwords and the backup age recipient. New values make restored
  fingerprints, in-flight scan batches and sessions fail verification, and a
  recipient change makes new backups undecryptable with the old key.
- At most one database may have an active API or worker at any moment. After
  cutover the old database must have none; do not start it again "just to
  look".

### Rollback after new writes

Once the VPS has accepted any write, pointing `api.getghostpost.com` back at the
old database is **not** a rollback. It silently discards everything written
since the cutover, and it reopens a database that may be missing deletions (the
ledger replays only into the restored database). The safe options are to fix
forward, or to take a dump from the VPS and restore that into whichever host
should be active, with the other stopped. A DNS revert is acceptable only before
the first write, and only if the old database was untouched.

## Failure response

| Failure | Action |
|---|---|
| Migration fails | The API isn't restarted. Fix forward with a new migration. |
| `cannot pull ghcr.io/…` during a deploy | Nothing running was changed. Check the `images` run for that commit and the package visibility ([Production images](#production-images)), then re-run the deploy. |
| API unhealthy after deploy | `scripts/deploy-vps.sh --rollback <previous-sha>`, only for a retained release that was deployed successfully and whose migrations are all applied (see [Release notes](#release-notes) for releases that cannot be rolled back to). Otherwise fix forward. |
| VPS down | The API is unavailable (clients see errors) until it returns; the durable queue resumes on boot. Do not fail over to the stale old database. |
| Leaked secret | Rotate it in the production env file, redeploy, then confirm `api` restarts. Rotating an encryption/session/fingerprint/HMAC key is a data decision; follow its own key-versioning rules rather than replacing it. |
| Data loss or corruption | Follow the restore procedure above, on a fresh target, with the stale-backup acceptance rule. |
| Bad cutover before any write | Re-point DNS only if the old database was untouched and the VPS has accepted no writes. After any write, see [Rollback after new writes](#rollback-after-new-writes). |

## Storage layout

- `/opt/ghostpost/releases/<sha>`: unpacked releases (5 kept).
- `/opt/ghostpost/current`: symlink to the active release.
- `/opt/ghostpost/.env.production`: mode 600, shipped by the deploy scripts.
- `/opt/ghostpost/.database-restored`: written only by the restore tool.
- `/opt/ghostpost/.deploy.lock`, `deploys.jsonl`.
- Named volumes:
  - `ghostpost_postgres-data`: PostgreSQL data directory.
  - `ghostpost_import-spool`: `/var/spool/ghostpost`, disk-backed (never tmpfs).
  - `ghostpost_backup-spool`: `/var/spool/ghostpost-backup`, ciphertext only.
  - `ghostpost_caddy-data`, `ghostpost_caddy-config`.

## Capacity

- **Import spool.** The importer does not hold the archive in memory. It spools
  the pinned archive to an unlinked temporary file in `IMPORT_SPOOL_DIR`
  (`/var/spool/ghostpost`) and streams entries through bounded parsers
  (`backend/src/jobs/archive_import.rs`). Peak memory does not grow with archive
  size, but disk does: budget up to `MAX_ARCHIVE_BYTES` (2 GiB) per concurrent
  import on the Docker volume's filesystem, plus the imported rows in PostgreSQL.
- **PostgreSQL.** The container sets `shm_size: 256mb`. Size disk for the data
  directory, WAL and one extra copy of a dump during restore. Do not guess
  memory settings; measure after real imports.
- **Images.** The VPS compiles nothing and accumulates no build cache. It needs
  disk for the images of the retained releases (about 176 MB per backend and
  635 MB per backup image, with most backup layers shared with PostgreSQL and
  between releases). `deploy-vps.sh` removes a release's images together with its
  directory.

## Launch blockers outside infrastructure

- **Privacy copy.** The landing FAQ and privacy pages claim archives are
  processed in an isolated, ephemeral environment and list Instagram, TikTok and
  Facebook. The VPS and its isolation claim need to be described accurately, and
  the platform list must match what ships (Reddit and X).

## Appendix: legacy HTPC source recovery

Retained for recovery of the previous production VM, not for production
bootstrap. Its provisioning scripts were removed from the tree; recover them
with `git log -- scripts/htpc`. On 2026-11-13,
a libvirt disk snapshot `pre-ovh-recovery-20261113T170417324Z` was taken before a
user-approved reset. SSH and the old API recovered, allowing a fresh final dump.
After cutover only its PostgreSQL container remains running; the former writers
are stopped with restart policy `no`, and no Ghostpost systemd units exist.

The old VM ran inside libvirt on `htpc-ubuntu` with LAN egress blocked at the
hypervisor level (ebtables nwfilter).

- Domain: `ghostpost` (autostarts on host boot)
- Specs: 4 vCPU, 6 GiB RAM, 40 GB qcow2 (backing: Noble cloudimg)
- Network: `ghostpost` (192.168.150.0/24 NAT, bridge `virbr-ghost`)
- Static IP: `192.168.150.10` (MAC `52:54:00:67:70:01`)
- Laptop SSH alias: `ghostpost-vm` (ProxyJump through `htpc`)
- Provisioning (`create-vm.sh`, the libvirt network and nwfilter XML, and the
  cloud-init `user-data.yaml`) is no longer in the tree; see
  `git log -- scripts/htpc`.

Egress isolation: the VM interface used `filterref.filter=ghostpost-egress`,
which evaluated `ghostpost-no-lan` first. It accepted DNS (UDP/TCP 53) to
`192.168.150.1` and replies on TCP source port 22 for the host's ProxyJump, and
dropped other traffic to `10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`,
`169.254.0.0/16`, `100.64.0.0/10` and all IPv6.

Old layout inside the VM: `/opt/ghostpost/releases/<sha>`,
`/opt/ghostpost/current`, `/opt/ghostpost/.env.production` and named volumes
`ghostpost_postgres-data`, `ghostpost_import-spool`, `ghostpost_backup-spool`.
It ran `cloudflared` for ingress.

The source database is now stale. Do not start its API, tunnel or backup
scheduler, even if OVH becomes unavailable. Fix forward, or take a fresh dump
from the active VPS and restore it onto whichever host should become active,
with the other writer stopped. Keep the legacy disk and snapshot until recovery
is no longer needed; do not delete them as part of an ordinary deployment.
