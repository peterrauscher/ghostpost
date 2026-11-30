# Ghostpost Expo app

Production Expo SDK 57 client for the Ghostpost Axum API. There is no mock or fixture fallback.

## Required environment

```bash
EXPO_PUBLIC_API_URL=http://localhost:8080
```

The app fails at API-module initialization when this variable is missing. For local web auth, keep the frontend callback and API on the same hostname (`localhost`, not a mix of `localhost` and `127.0.0.1`) so the pre-auth and session cookies remain consistent.

Android emulator API URL:

```bash
EXPO_PUBLIC_API_URL=http://10.0.2.2:8080
```

## Run

```bash
npm ci
EXPO_PUBLIC_API_URL=http://localhost:8080 npm run web
```

## Authentication

- Web uses the backend-managed `gp_auth_init` and `gp_session` HttpOnly cookies, plus `/v1/auth/csrf` for mutations.
- Native receives a server-issued one-time `exchangeSecret` from `GET /v1/auth/authorize?client=native`, stores that pending flow in SecureStore, and exchanges it once at `ghostpost://auth/callback`.
- Native stores only the returned Ghostpost `session.token`; WorkOS tokens never reach the app.

## Onboarding

The wizard has three steps, with a `1 / 3` through `3 / 3` progress indicator:

1. **Upcoming events:** college applications, job interviews, internships, rush,
   career moves, background checks, and other upcoming contexts.
2. **Post concerns:** inappropriate language, underage drinking, drug use, hate or
   harassment, political or controversial posts, negativity, and risky behavior.
   These are separate saved preferences, not upcoming events.
3. **Social accounts:** choose supported archive uploads and accept the current
   disclosure before completing onboarding. Unsupported networks say coming soon.

Back navigation restores saved answers. Editing an earlier answer does not rewind
server progress; returning to the app resumes the furthest saved step. Completing
social accounts opens the scan tab directly, without a fourth introductory screen.

## Authentication browser E2E

From `app/`, against the deployed frontend and its real API and WorkOS environment:

```bash
npm ci
npm run test:e2e:install
export E2E_BASE_URL=https://app.getghostpost.com
# Load E2E_WORKOS_API_KEY from your secret store; do not put it in source.
npm run test:e2e
npx playwright show-report e2e/artifacts/report
```

For the same journeys locally, start `bash scripts/local-up.sh` from the repo
root and the app with `EXPO_PUBLIC_API_URL=http://localhost:8080 npm --prefix app run web -- --localhost`.
Use WorkOS test credentials in the local `.env`, enable **Magic Auth** and
**Sign-up** in that development environment, and register
`http://localhost:8081/auth/callback`. Load its matching `E2E_WORKOS_API_KEY`
into the test process. Do not change the production environment. Then run from `app/`:

```bash
E2E_BASE_URL=http://localhost:8081 npm run test:e2e
```

For real AI scanning rather than the offline scanner, set `SCAN_LLM_PROVIDER=jev`
and `TYPESAFE_API_KEY` before starting the local stack (see `.env.example`).
The local backend uses PostgreSQL and MinIO; these tests do not need the VPS or R2.


`E2E_WORKOS_API_KEY` must belong to the same WorkOS environment as the API.
Missing credentials fail the run rather than silently skipping it.

Hosted AuthKit must support the suite's passwordless email-code flow.
The suite uses `example.net`, because WorkOS's default staging Test Organization
routes `example.com` to its demo SSO login. Both are reserved test domains whose
mail WorkOS drops; see [WorkOS test-domain guidance](https://workos.com/blog/authkit-test-email-domains-deliverability-check).
If passwords are also enabled, the suite clicks AuthKit's **Email sign-in code**
option; it does not disable password login. Password-only staging settings cannot
exercise these passwordless journeys.

`e2e/auth.spec.ts` runs these journeys in desktop Chromium and iPhone-sized
WebKit, with no intercepted API responses or fabricated app sessions:

- **Sign up:** use the app's `get started` passwordless email-code flow with a
  previously nonexistent identity; verify the callback, session persistence,
  distinct onboarding answers, back editing, saved-step resume, consent, completion,
  and a visible Continue action at a 320px viewport.
- **Sign in:** return in a fresh browser context; verify the same account,
  completed onboarding, profile email, and persistence after reload.
- **Log out:** use the profile action; verify a saved pre-logout cookie is
  rejected by the server and reloading stays signed out.
- **Sign up → delete account:** use the profile action; verify another live
  session is revoked, reloading stays signed out, and the real purge worker
  removes the WorkOS identity.

Every scenario generates a unique `ghostpost-e2e-<uuid>@example.net` identity
and removes it afterwards. WorkOS accepts reserved example domains without
delivering email. The Node runner retrieves that identity's one-time code from
the real WorkOS Events/Magic Auth APIs; its management key never enters the
browser or browser trace. These tests do not verify inbox delivery, email
branding, or the separate `Sign up` form inside Hosted AuthKit. That form can
require human verification; the suite does not solve or disable it.

Evidence is retained under ignored `e2e/artifacts/`: an HTML report, machine-readable
results, a per-scenario `journey.json`, completion screenshots, and videos.
Failures also retain screenshots and Playwright traces. Treat artifacts as
sensitive test-account session data; do not commit or publish them.

`.github/workflows/app-e2e.yml` runs manually, daily, and when a web app release
succeeds: `npm run deploy:web` records itself in the `app` GitHub deployment
environment, and a `success` status there with the app URL as its environment
URL starts the workflow. It verifies the deployed release, not unshipped PR
code. Configure repository secret `WORKOS_E2E_API_KEY` and optional
variable `APP_E2E_BASE_URL` (defaults to production). The dedicated WorkOS key
`ghostpost-e2e` is stored in that encrypted GitHub secret. WorkOS API keys have
broad environment access; keep this workflow restricted to trusted code and
rotate its key independently of the application's production key. CI retains
artifacts for 14 days and fails without retrying failed journeys.

Mobile WebKit exercises the browser engine and cookie/callback boundary, but is
not proof for a physical iPhone or an installed Home Screen web app.

## Archive uploads

The document picker supplies an opaque ZIP. The app reserves a presigned create-once PUT with the API, uploads the file directly to object storage (R2 in production, MinIO locally) sending the returned headers verbatim, and asks the backend to complete and pin the object's ETag. Web uploads the picked `File` with `fetch`; native streams it from disk with `expo-file-system`'s `File.upload`. The ZIP is never base64-encoded, hashed, buffered in JS, or proxied through the API process.

The scan tab shows separate ZIP upload cards for X and Reddit, with live upload,
processing, failure, and ready states. Adding the other supported platform keeps
the existing setup answers and disclosure consent. A scan is enabled only after
every selected platform has a ready archive and none is processing. Instagram,
TikTok, and Facebook are marked coming soon; these are not OAuth connections.
Choose files through the platform picker; drag-and-drop is not advertised.

## Gates

```bash
npm run typecheck
npm test
EXPO_PUBLIC_API_URL=http://localhost:8080 npm run export:web
```

Typechecking loads `expo/types` explicitly, so a clean checkout does not depend
on the ignored `expo-env.d.ts` generated by a local Expo run.

Jest owns the contracts that do not require a hosted authentication journey:

- `domain/lifecycle.test.ts`: exact routing decisions for onboarding, import readiness, scan states, and review access. Add cases to the shared table rather than replaying a weaker allowed-gate assertion.
- `features/query-keys.test.ts`: isolation in a real TanStack Query cache across users, session generations, resources, IDs, and filters. Reuse IDs across resource types to expose namespace collisions; do not pin internal tuple spelling or order.
- `services/api/client.test.ts`: native transport results, typed HTTP errors, and single-flight refresh under concurrent 401s. Reload modules for isolated client state instead of exporting production reset hooks.

Jest is a local gate; the deployed browser authentication journeys above remain separate proof.
