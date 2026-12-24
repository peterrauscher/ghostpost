# Ghostpost UI stress fixtures

Run these commands from `app/`. Playwright intercepts `http://localhost:8080/**`, so no backend or WorkOS account is needed.

```sh
npm run stress:screenshots
npm run stress:interactive
```

The first command exports the app once and serves it on a temporary loopback port. It captures all routes at 320, 390, and 1440 px in each data state. Screenshots, extra bottom views, and `manifest.json` go to `e2e/artifacts/break-ui/after/chromium/`.

The second command opens a browser against your Expo dev server (`http://localhost:8081`, with `EXPO_PUBLIC_API_URL=http://localhost:8080`). Use the bottom-center **Demo**, **Worst case**, **Empty**, **One**, or **Huge** buttons and the adjacent screen menu. `?data=` remembers the selection across reloads. Reloading resets edits to the fixtures. On the code screen, submit an email again after reloading to see the masked address.

Useful subsets:

```sh
npm run stress:screenshots -- --route=home,review --state=worst,huge --width=320
npm run stress:screenshots -- --browser=webkit --width=390
npm run stress:screenshots -- --zoom --width=390 --state=worst
npm run stress:interactive -- --route=archives --state=huge
npm run stress:interactive -- --base-url=http://localhost:8081
```

`--base-url=<origin>` points either mode at an existing web server and skips the export. `--run=<name>` saves to a separate artifact folder. `--zoom` halves the CSS viewport and doubles the pixel scale to approximate 200% browser zoom. Install missing browsers with `npm run test:e2e:install`. Use the screen menu to jump between screens protected by different lifecycle stages. The app bundle contains none of the harness controls or data.

## Layout shifts

```sh
npm run stress:shifts -- record before
# Apply the UI changes.
npm run stress:shifts -- record after
npm run stress:shifts -- compare before after
```

The recorder exports once per label and opens a fresh Chromium context for
each route and flow at 390 and 1440 px. It uses Slow 4G, a disabled cache,
4× CPU throttling below 768 px, and staggered 600–1,500 ms API fixtures.
No login, backend, or dev server is required. Each run writes outlined WebM
videos, a Markdown summary, and JSON with shift rectangles, input flags,
interaction checkpoints, and cold font requests under
`e2e/artifacts/fix-layout-shift/<label>/`. `compare` requires `ffmpeg` and writes
side-by-side MP4s to `e2e/artifacts/fix-layout-shift/compare/`.

Use `--width=320` for a smaller mobile viewport, `--target=archives,upload-error-and-retry`
for a route or flow subset, `--export=before` to reuse that run's frozen web
export, or `--base-url=<origin>` to use an already running static server. Use a
separate label for a subset so its report does not replace a full run.
