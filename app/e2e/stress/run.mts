import { mkdir, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { chromium, webkit, type Page } from 'playwright';
import { loginEmails, states } from './fixtures.mts';
import {
  appOrigin,
  openScreen,
  routes,
  settleImages,
  type ScreenId,
} from './screens.mts';
import { apiOrigin, bindStress } from './session.mts';
import { serveExport } from './static.mts';

const sizes = { 320: 780, 390: 844, 1440: 900 } as const;

const args = new Map(
  process.argv.slice(2).map((arg) => {
    const [key, value] = arg.split('=', 2);

    return [key, value ?? 'true'];
  }),
);

const headed = args.has('--headed');
const engine = args.get('--browser') ?? 'chromium';

if (engine !== 'chromium' && engine !== 'webkit')
  throw new Error(`Unknown browser: ${engine}`);

const selectedWidths = ([320, 390, 1440] as const).filter(
  (width) =>
    !args.has('--width') ||
    args.get('--width')?.split(',').includes(String(width)),
);

const selectedStates = states.filter(
  ({ id }) =>
    !args.has('--state') || args.get('--state')?.split(',').includes(id),
);

// SAFETY: the screen IDs are exactly the own keys of the route table.
const selectedScreens = (Object.keys(routes) as ScreenId[]).filter(
  (screen) =>
    !args.has('--route') || args.get('--route')?.split(',').includes(screen),
);

if (!selectedWidths.length || !selectedStates.length || !selectedScreens.length)
  throw new Error('No matching widths, states, or routes');

const zoom = args.has('--zoom') ? 2 : 1;

const runDirectory = join(
  'e2e/artifacts/break-ui',
  args.get('--run') ?? 'after',
);

const out = join(runDirectory, engine + (zoom === 2 ? '-200pct' : ''));
const target = args.get('--base-url');

const browser = await (engine === 'webkit' ? webkit : chromium).launch({
  headless: !headed,
});

const context = await browser.newContext({
  reducedMotion: 'reduce',
  locale: 'en-US',
  deviceScaleFactor: zoom,
  isMobile: engine === 'webkit',
  hasTouch: engine === 'webkit',
});

async function capture(page: Page, screen: ScreenId, name: string) {
  const options = { animations: 'disabled' } as const;
  await page.screenshot({ ...options, path: join(out, `${name}.png`) });

  if (
    ![
      'home',
      'archives',
      'onboarding-coming-up',
      'onboarding-concerns',
      'onboarding-platforms',
      'review-detail',
      'welcome',
    ].includes(screen)
  )
    return;

  const scrolled = await page.evaluate(() => {
    const candidates = Array.from(
      document.querySelectorAll<HTMLElement>('#root div'),
    ).filter(
      (el) =>
        el.clientHeight > 0 &&
        el.scrollHeight > el.clientHeight + 30 &&
        getComputedStyle(el).overflowY === 'auto' &&
        el.getBoundingClientRect().width > 0,
    );

    const scroll = candidates[0];

    if (!scroll) return false;
    scroll.scrollTop = scroll.scrollHeight;

    return true;
  });

  if (scrolled) {
    await settleImages(page);
    await page.screenshot({
      ...options,
      path: join(out, `${name}-bottom.png`),
    });
  }
}

let server: Awaited<ReturnType<typeof serveExport>> | undefined;

try {
  if (!headed && !target)
    server = await serveExport(join(runDirectory, 'web-export'), apiOrigin);

  const origin = target
    ? new URL(target).origin
    : (server?.origin ?? appOrigin);

  if (headed) {
    const page = await context.newPage();
    await bindStress(page, origin);
    const width = args.has('--width') ? selectedWidths[0] : 390;
    await page.setViewportSize({
      width: width / zoom,
      height: Math.round(sizes[width] / zoom),
    });
    const state = selectedStates[0].id;
    const screen = selectedScreens[0];
    await openScreen(page, screen, state, loginEmails[state], origin);
    console.log(`Stress browser: ${page.url()} (close the window to exit)`);
    await new Promise<void>((resolve) => {
      page.once('close', () => resolve());
      browser.once('disconnected', () => resolve());
    });
  } else {
    await mkdir(out, { recursive: true });

    const tasks = selectedWidths.flatMap((width) =>
      selectedStates.flatMap(({ id }) =>
        selectedScreens.map((screen) => ({ width, state: id, screen })),
      ),
    );

    const report: {
      name: string;
      url: string;
      width: number;
      pageErrors: string[];
      unstubbedRequests: string[];
      error?: string;
    }[] = [];

    await Promise.all(
      Array.from({ length: Math.min(tasks.length, 3) }, async () => {
        const page = await context.newPage();
        const unstubbedRequests = await bindStress(page, origin, false);
        const pageErrors: string[] = [];
        page.on('pageerror', (error) => pageErrors.push(error.message));

        for (let task = tasks.shift(); task; task = tasks.shift()) {
          const { width, state, screen } = task;
          const name = `${screen}--${state}--${width}`;
          pageErrors.length = 0;
          unstubbedRequests.length = 0;
          let cause: string | undefined;

          try {
            await page.setViewportSize({
              width: width / zoom,
              height: Math.round(sizes[width] / zoom),
            });
            await openScreen(page, screen, state, loginEmails[state], origin);
            await capture(page, screen, name);
          } catch (error) {
            cause = String(error);
            await page
              .screenshot({
                path: join(out, `${name}-error.png`),
              })
              .catch(() => undefined);
            console.error(`${name}: ${cause}`);
          }

          report.push({
            name,
            url: page.url(),
            width: await page.evaluate(
              () => document.documentElement.scrollWidth,
            ),
            pageErrors: [...pageErrors],
            unstubbedRequests: [...unstubbedRequests],
            error: cause,
          });
        }

        await page.close();
      }),
    );
    report.sort((a, b) => a.name.localeCompare(b.name));
    await writeFile(
      join(out, 'manifest.json'),
      JSON.stringify(report, null, 2),
    );

    const failed = report.filter(
      ({ error, pageErrors, unstubbedRequests }) =>
        error || pageErrors.length || unstubbedRequests.length,
    );

    console.log(
      `${report.length - failed.length}/${report.length} route captures succeeded: ${out}`,
    );

    if (failed.length) process.exitCode = 1;
  }
} finally {
  await browser.close();
  await server?.close();
}
