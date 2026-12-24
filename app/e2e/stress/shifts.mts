import { execFile } from 'node:child_process';
import { mkdir, readFile, rename, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { promisify } from 'node:util';
import { chromium, type Browser, type Page } from 'playwright';
import type { State } from './fixtures.mts';
import { flows, type Flow, type Mark } from './shift-flows.mts';
import { routes, screenUrl, type ScreenId } from './screens.mts';
import { apiOrigin, bindStress } from './session.mts';
import { serveExport } from './static.mts';

const root = 'e2e/artifacts/fix-layout-shift';
const sizes = { 320: 780, 390: 844, 1440: 900 } as const;
const execute = promisify(execFile);

const slow4g = {
  offline: false,
  latency: 562.5,
  downloadThroughput: (1.6 * 1024 * 1024 * 0.9) / 8,
  uploadThroughput: (750 * 1024 * 0.9) / 8,
  connectionType: 'cellular4g',
} as const;

interface Rect {
  x: number;
  y: number;
  width: number;
  height: number;
}

interface Source {
  selector: string;
  from: Rect;
  to: Rect;
  interactive: boolean;
}

interface Shift {
  time: number;
  value: number;
  afterInput: boolean;
  phase: string;
  sources: Source[];
}

interface LayoutShift extends PerformanceEntry {
  value: number;
  hadRecentInput: boolean;
  sources: {
    node: Node | null;
    previousRect: DOMRectReadOnly;
    currentRect: DOMRectReadOnly;
  }[];
}

interface Tape {
  phase: string;
  shifts: Shift[];
}

declare global {
  interface Window {
    ghostpostShiftTape?: Tape;
  }
}

// Adapted from fix-layout-shift/scripts/shifts.cjs. Use selectors, not rendered
// account data, and keep the non-interactive outlines outside document flow.
function observeShifts() {
  const tape: Tape = { phase: 'load', shifts: [] };
  window.ghostpostShiftTape = tape;

  function rect({ x, y, width, height }: DOMRectReadOnly) {
    return {
      x: Math.round(x),
      y: Math.round(y),
      width: Math.round(width),
      height: Math.round(height),
    };
  }

  new PerformanceObserver((list) => {
    // SAFETY: this observer only subscribes to Layout Instability API entries.
    for (const entry of list.getEntries() as LayoutShift[]) {
      tape.shifts.push({
        time: entry.startTime,
        value: entry.value,
        afterInput: entry.hadRecentInput,
        phase: tape.phase,
        sources: entry.sources.map(({ node, previousRect, currentRect }) => {
          const element = node instanceof Element ? node : node?.parentElement;

          const interactive = Boolean(
            element?.closest(
              'a,button,input,textarea,[role=button],[role=link],[role=tab]',
            ),
          );

          const parts: string[] = [];

          for (
            let el = element;
            el && parts.length < 3;
            el = el.parentElement
          ) {
            const classes = Array.from(el.classList).slice(0, 4).join('.');
            const role = el.getAttribute('role');
            parts.unshift(
              `${el.localName}${role ? `[role=${role}]` : ''}${classes ? `.${classes}` : ''}`,
            );
          }

          if (currentRect.width > 0 && currentRect.height > 0) {
            const box = document.createElement('div');
            box.style.cssText = `position:fixed;left:${currentRect.x}px;top:${currentRect.y}px;width:${currentRect.width}px;height:${currentRect.height}px;outline:3px solid #ff2d2d;background:#ff2d2d26;pointer-events:none;z-index:2147483647`;
            document.documentElement.append(box);
            setTimeout(() => box.remove(), 900);
          }

          return {
            selector: parts.join(' > '),
            from: rect(previousRect),
            to: rect(currentRect),
            interactive,
          };
        }),
      });
    }
  }).observe({ type: 'layout-shift', buffered: true });
}

function cls(shifts: Shift[]) {
  let best = 0;
  let sum = 0;
  let start = -Infinity;
  let last = -Infinity;

  for (const { value, time, afterInput } of shifts) {
    if (afterInput) continue;

    if (time - last > 1000 || time - start > 5000) {
      sum = 0;
      start = time;
    }

    sum += value;
    last = time;
    best = Math.max(best, sum);
  }

  return Number(best.toFixed(5));
}

interface Target {
  name: string;
  screen: ScreenId;
  state: State;
  flow?: Flow;
}

type Width = keyof typeof sizes;

async function measure(
  browser: Browser,
  origin: string,
  out: string,
  target: Target,
  width: Width,
) {
  const mobile = width < 768;
  const viewport = { width, height: sizes[width] };

  const context = await browser.newContext({
    viewport,
    isMobile: mobile,
    hasTouch: mobile,
    locale: 'en-US',
    serviceWorkers: 'block',
    recordVideo: { dir: out, size: viewport },
  });

  const page = await context.newPage();
  const video = page.video();
  const file = `${target.name}--${width}.webm`;
  const pageErrors: string[] = [];
  const fonts = new Set<string>();

  const marks: {
    phase: string;
    time: number;
    boxes: Record<string, Rect | null>;
  }[] = [];

  const unstubbedRequests = await bindStress(page, origin, false, {
    apiDelay: true,
    failures: target.flow?.failures,
    afterSignIn: target.flow?.afterSignIn,
  });

  page.on('pageerror', (error) => pageErrors.push(error.message));
  page.on('requestfinished', (request) => {
    if (
      request.resourceType() === 'font' ||
      /\.ttf(?:\?|$)/.test(request.url())
    )
      fonts.add(new URL(request.url()).pathname);
  });
  await page.addInitScript(observeShifts);
  const cdp = await context.newCDPSession(page);
  await cdp.send('Network.enable');
  await cdp.send('Network.setCacheDisabled', { cacheDisabled: true });
  await cdp.send('Network.emulateNetworkConditions', slow4g);

  if (mobile) await cdp.send('Emulation.setCPUThrottlingRate', { rate: 4 });

  const url = screenUrl(target.screen, target.state, origin);

  const mark: Mark = async (phase, probes = {}) => {
    const time = await page.evaluate((label) => {
      if (window.ghostpostShiftTape) window.ghostpostShiftTape.phase = label;

      return performance.now();
    }, phase);

    const boxes: Record<string, Rect | null> = {};

    for (const [name, locator] of Object.entries(probes))
      boxes[name] = (await locator.count())
        ? await locator.boundingBox({ timeout: 1500 })
        : null;

    marks.push({ phase, time, boxes });
  };

  let error: string | undefined;
  let shifts: Shift[] = [];

  try {
    await page.goto(url.href, {
      waitUntil: 'domcontentloaded',
      timeout: 90_000,
    });
    await ready(page, target.screen);
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    await page.waitForTimeout(2100);

    if (target.flow) {
      await mark('flow');
      await target.flow.steps(page, mark);
      await page.waitForTimeout(1400);
    }
  } catch (cause) {
    error = String(cause);
  } finally {
    shifts = await page
      .evaluate(() => window.ghostpostShiftTape?.shifts ?? [])
      .catch(() => []);
    await context.close();

    if (!video) throw new Error(`Browser did not record ${file}`);
    await rename(await video.path(), join(out, file));
  }

  const initial = shifts.filter(({ phase }) => phase === 'load');
  const interaction = shifts.filter(({ phase }) => phase !== 'load');

  return {
    name: target.name,
    screen: target.screen,
    state: target.state,
    path: url.pathname,
    width,
    file,
    loadCls: cls(initial),
    flowCls: cls(interaction),
    shifts,
    marks,
    fonts: [...fonts],
    error,
    pageErrors,
    unstubbedRequests,
  };
}

async function ready(page: Page, screen: ScreenId) {
  await page
    .getByText(routes[screen].ready, { exact: true })
    .first()
    .waitFor({ timeout: 40_000 });

  if (screen === 'review')
    await page
      .getByRole('button', { name: 'Review first post', disabled: false })
      .waitFor({ timeout: 20_000 });
}

type Result = Awaited<ReturnType<typeof measure>>;

async function writeReport(out: string, results: Result[]) {
  const lines = [
    '| Target | Width | Load CLS | Flow CLS | Shifts | Video |',
    '| --- | --- | --- | --- | --- | --- |',
  ];

  for (const r of results)
    lines.push(
      `| ${r.name} | ${r.width} | ${r.loadCls} | ${r.flowCls} | ${r.shifts.length} | ${r.file} |`,
    );

  for (const r of results) {
    lines.push(
      '',
      `## ${r.name} (${r.width}px)`,
      '',
      `Route: \`${r.path}\`; fixture: ${r.state}; cold fonts: ${r.fonts.join(', ') || 'none'}`,
    );

    for (const failure of [r.error, ...r.pageErrors, ...r.unstubbedRequests]) {
      if (failure) lines.push('', `Error: ${failure}`);
    }

    for (const s of r.shifts) {
      lines.push(
        '',
        `- ${Math.round(s.time)}ms · ${s.phase} · ${s.value.toFixed(5)}${s.afterInput ? ' · after input' : ''}`,
      );

      for (const { selector, from, to, interactive } of s.sources)
        lines.push(
          `  - \`${selector}\`: (${from.x},${from.y} ${from.width}×${from.height}) → (${to.x},${to.y} ${to.width}×${to.height})${interactive ? ' · interactive' : ''}`,
        );
    }
  }

  await Promise.all([
    writeFile(join(out, 'report.md'), `${lines.join('\n')}\n`),
    writeFile(join(out, 'report.json'), JSON.stringify(results, null, 2)),
  ]);
}

async function workers<T>(tasks: T[], run: (task: T) => Promise<void>) {
  await Promise.all(
    Array.from({ length: Math.min(tasks.length, 4) }, async () => {
      for (let task = tasks.shift(); task; task = tasks.shift())
        await run(task);
    }),
  );
}

async function record(label: string, flags: URLSearchParams) {
  const out = join(root, label);
  const originFlag = flags.get('base-url');
  const exportLabel = flags.get('export') ?? label;

  if (!validLabel(exportLabel)) throw new Error('Invalid export label');

  const server = originFlag
    ? undefined
    : await serveExport(
        join(root, exportLabel, 'web-export'),
        apiOrigin,
        flags.has('export'),
      );

  const browser = await chromium.launch({
    headless: true,
    args: ['--disable-overlay-scrollbar'],
  });

  try {
    const origin = originFlag ? new URL(originFlag).origin : server?.origin;

    if (!origin) throw new Error('Missing static export origin');
    // SAFETY: `Object.keys` returns the route table's own keys.
    const screens = Object.keys(routes) as ScreenId[];

    const targets: Target[] = screens.map((screen) => ({
      name: screen,
      screen,
      state: 'demo',
    }));

    targets.push(
      ...flows.map((flow) => ({
        name: flow.name,
        screen: flow.screen,
        state: flow.state ?? 'demo',
        flow,
      })),
    );

    const widths = ([320, 390, 1440] as const).filter((width) =>
      (flags.get('width') ?? '390,1440').split(',').includes(String(width)),
    );

    const names = flags.get('target')?.split(',');
    const subset = targets.filter(({ name }) => !names || names.includes(name));

    const tasks = widths.flatMap((width) =>
      subset.map((target) => ({ width, target })),
    );

    if (!tasks.length) throw new Error('No matched shift recording targets');
    const results: Result[] = [];
    await mkdir(out, { recursive: true });
    await workers(tasks, async ({ width, target }) => {
      const result = await measure(browser, origin, out, target, width);
      results.push(result);
      console.log(
        `${target.name} ${width}: ${result.loadCls} load / ${result.flowCls} flow${result.error ? ` (${result.error.split('\n')[0]})` : ''}`,
      );

      if (result.error) console.error(result.error);
    });
    results.sort((a, b) => a.name.localeCompare(b.name) || a.width - b.width);
    await writeReport(out, results);

    if (
      results.some(
        ({ error, pageErrors, unstubbedRequests }) =>
          error || pageErrors.length || unstubbedRequests.length,
      )
    )
      process.exitCode = 1;
  } finally {
    await browser.close();
    await server?.close();
  }
}

function readReport(label: string): Promise<Result[]> {
  return readFile(join(root, label, 'report.json'), 'utf8').then((text) =>
    JSON.parse(text),
  );
}

async function compare(before: string, after: string) {
  const [earlier, later] = await Promise.all([
    readReport(before),
    readReport(after),
  ]);

  const earlierFiles = new Set(earlier.map(({ file }) => file));
  const out = join(root, 'compare');
  await mkdir(out, { recursive: true });
  await workers(
    later.filter(({ file }) => earlierFiles.has(file)),
    async ({ file }) => {
      const destination = join(out, file.replace(/\.webm$/, '.mp4'));
      // Repeat the last frame in the shorter video; do not cut off late shifts.
      await execute('ffmpeg', [
        '-y',
        '-loglevel',
        'error',
        '-threads',
        '1',
        '-i',
        join(root, before, file),
        '-threads',
        '1',
        '-i',
        join(root, after, file),
        '-filter_complex_threads',
        '1',
        '-filter_complex',
        '[0:v]pad=iw+24:ih:0:0:white[l];[l][1:v]hstack=inputs=2[v];[v]pad=ceil(iw/2)*2:ceil(ih/2)*2',
        '-c:v',
        'libx264',
        '-threads',
        '2',
        '-preset',
        'veryfast',
        '-crf',
        '18',
        '-pix_fmt',
        'yuv420p',
        '-movflags',
        '+faststart',
        destination,
      ]);
    },
  );
}

const [command, label, ...args] = process.argv.slice(2);

const validLabel = (value?: string): value is string =>
  /^[\w-]+$/.test(value ?? '');

if (command === 'compare' && validLabel(label) && validLabel(args[0])) {
  await compare(label, args[0]);
} else if (command === 'record' && validLabel(label)) {
  await record(
    label,
    new URLSearchParams(args.map((arg) => arg.replace(/^--/, '')).join('&')),
  );
} else {
  throw new Error(
    'Use: stress:shifts -- record <label> [--width=390,1440] [--target=home,...] | compare <before> <after>',
  );
}
