#!/usr/bin/env bash
# Build and publish the Expo web export to Cloudflare, and record it in the
# repository's GitHub Deployments section (`app` environment) so releases of
# app.getghostpost.com are visible there and trigger .github/workflows/app-e2e.yml
# (which listens for a successful `app` deployment).
#
#   npm run deploy:web        # from app/, or npm --prefix app run deploy:web
#
# Run from an up-to-date checkout: the deployed assets are the working tree,
# and the recorded ref is HEAD. A dirty tree is recorded as such rather than
# refused, because hotfixing an artifact does not need a commit to publish.
set -euo pipefail

cd -- "$(dirname -- "$0")/.." # app/
ROOT="$(git rev-parse --show-toplevel)"
APP_URL=https://app.getghostpost.com
export EXPO_PUBLIC_API_URL=https://api.getghostpost.com
PATH="$PWD/node_modules/.bin:$PATH"
export PATH

record() { bash "$ROOT/scripts/github-deployment.sh" "$@"; }

sha="$(git rev-parse HEAD)"
export EXPO_PUBLIC_SENTRY_RELEASE="${sha:0:12}"
desc="Release ${sha:0:7}"
start=(start app "$sha")
if [[ -n "$(git status --porcelain)" ]]; then
  desc="$desc (uncommitted changes)"
  start+=(--dirty)
fi
start+=(--description "$desc")

dep_id=""
finish() {
  local rc=$?
  if [[ -n "$dep_id" ]]; then
    if ((rc == 0)); then
      record status "$dep_id" success --url "$APP_URL" --description "$desc live" || true
    else
      record status "$dep_id" failure --description "$desc failed" || true
    fi
  fi
  exit "$rc"
}
trap finish EXIT

dep_id="$(record "${start[@]}")"

# Expo and its Sentry uploader load .env.production.local in their own
# processes. Keep the token out of the parent shell and Wrangler.
upload_maps="$(NODE_ENV=production node -e '
  require("@expo/env").load(process.cwd(), { silent: true });
  const { EXPO_PUBLIC_SENTRY_DSN, SENTRY_AUTH_TOKEN, SENTRY_ORG } = process.env;
  if (EXPO_PUBLIC_SENTRY_DSN && SENTRY_AUTH_TOKEN) {
    if (!SENTRY_ORG) throw new Error("Set SENTRY_ORG to upload Expo source maps");
    process.stdout.write("yes");
  }
')"

# Metro's cache ignores EXPO_PUBLIC_* changes, so a cached module can carry
# another build's API URL or DSN. Always rebuild, and check before publishing.
rm -rf dist
if [[ "$upload_maps" == yes ]]; then
  expo export --platform web --clear --source-maps
  if ! grep -rqF --include='*.js' -- "$EXPO_PUBLIC_SENTRY_RELEASE" dist/_expo/static/js/web; then
    echo "Bundle is missing release $EXPO_PUBLIC_SENTRY_RELEASE; refusing to publish" >&2
    exit 1
  fi
  NODE_ENV=production SENTRY_PROJECT=ghostpost-app SENTRY_RELEASE="$EXPO_PUBLIC_SENTRY_RELEASE" \
    sentry-expo-upload-sourcemaps dist
  # Never publish source maps with the static assets.
  find dist -type f -name '*.map' -delete
else
  expo export --platform web --clear
fi
if ! grep -rqF --include='*.js' -- "$EXPO_PUBLIC_API_URL" dist/_expo/static/js/web; then
  echo "Bundle does not target $EXPO_PUBLIC_API_URL; refusing to publish" >&2
  exit 1
fi
node scripts/prepare-web-dist.mjs
wrangler deploy
