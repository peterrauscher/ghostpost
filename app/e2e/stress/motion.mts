import assert from 'node:assert/strict';
import { mkdir, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import {
  chromium,
  devices,
  expect,
  webkit,
  type Locator,
} from '@playwright/test';
import { scan, scanId, type State } from './fixtures.mts';
import { openScreen, screenUrl } from './screens.mts';
import { apiOrigin, bindStress } from './session.mts';
import { flows } from './shift-flows.mts';
import { serveExport } from './static.mts';

const [label] = process.argv.slice(2);

assert.ok(label && /^[\w-]+$/.test(label), 'Pass a capture label');

const out = join('e2e/artifacts/review-animations', label);

await mkdir(out, { recursive: true });

const server = await serveExport(
  join(out, 'export'),
  apiOrigin,
  process.argv.includes('--reuse-export'),
);

const { origin } = server;

function appearance(locator: Locator) {
  return locator.evaluate((node) => {
    const { opacity, transform, transitionDuration, transitionProperty } =
      getComputedStyle(node);

    return { opacity, transform, transitionDuration, transitionProperty };
  });
}

try {
  for (const [engine, device, name] of [
    [chromium, 'Pixel 7', 'chromium-390'],
    [webkit, 'iPhone 13', 'iphone-webkit'],
  ] as const) {
    const browser = await engine.launch();

    try {
      await Promise.all(
        (['no-preference', 'reduce'] as const).map(async (reducedMotion) => {
          const context = await browser.newContext({
            ...devices[device],
            viewport: { width: 390, height: 844 },
            reducedMotion,
            recordVideo: { dir: out, size: { width: 390, height: 844 } },
          });

          const page = await context.newPage();
          const tag = `${name}--${reducedMotion}`;
          const video = page.video();
          const errors: string[] = [];
          page.on('pageerror', (error) => errors.push(error.message));

          const problems = await bindStress(page, origin, false, {
            apiDelay: true,
          });

          const events: { phase: string; time: number }[] = [];

          const mark = async (phase: string) => {
            events.push({ phase, time: await page.evaluate(() => Date.now()) });
          };

          const open = (
            screen: Parameters<typeof openScreen>[1],
            state: State = 'demo',
          ) => openScreen(page, screen, state, 'motion@example.test', origin);

          const button = (name: string) =>
            page.getByRole('button', { name, exact: true });

          try {
            assert.equal(
              await page.evaluate(
                () => matchMedia('(prefers-reduced-motion: reduce)').matches,
              ),
              reducedMotion === 'reduce',
            );
            await open('welcome');
            const pager = page.locator('[data-app-scroll="pager"]');
            const intro = button('get started');

            const position = () =>
              pager.evaluate((node) => ({
                left: node.scrollLeft,
                width: node.clientWidth,
              }));

            await mark('carousel start');

            if (engine === chromium) {
              const session = await context.newCDPSession(page);
              const bounds = await pager.boundingBox();
              assert.ok(bounds);
              const y = Math.round(bounds.y + bounds.height / 2);
              const x = Math.round(bounds.x + bounds.width * 0.9);
              await session.send('Input.dispatchTouchEvent', {
                type: 'touchStart',
                touchPoints: [{ x, y }],
              });

              for (let step = 1; step <= 8; step++) {
                await session.send('Input.dispatchTouchEvent', {
                  type: 'touchMove',
                  touchPoints: [
                    { x: x - Math.round((bounds.width * step) / 11), y },
                  ],
                });
              }

              await session.send('Input.dispatchTouchEvent', {
                type: 'touchEnd',
                touchPoints: [],
              });
              await session.detach();
            } else {
              // Playwright's hosted WebKit exposes taps but not a touch drag.
              await pager.evaluate((node) => {
                node.scrollLeft = node.clientWidth * 0.9;
              });
            }

            await expect
              .poll(async () => {
                const { left, width } = await position();

                return Math.abs(left - width);
              })
              .toBeLessThan(2);
            const carousel = await position();
            await mark('carousel settled');
            const box = await intro.boundingBox();
            assert.ok(box);
            const normal = await appearance(intro);
            await page.mouse.move(
              box.x + box.width / 2,
              box.y + box.height / 2,
            );
            await page.mouse.down();
            await mark('press down');
            const pressed = await appearance(intro);
            await page.waitForTimeout(250);
            await page.mouse.move(box.x + box.width / 2, box.y - 60);
            await page.mouse.up();
            const released = await appearance(intro);
            await mark('press released outside control');
            await intro.tap();
            const email = page.getByRole('textbox', { name: 'Email address' });
            await email.fill('motion@example.test');
            const send = button('send code');
            await expect(send).toBeEnabled();
            await mark('keyboard submits synthetic send-code request');
            await email.press('Enter');
            await expect(send).toBeDisabled();

            const pending = await send.evaluate((node) => ({
              text: node.textContent,
              busy: node.getAttribute('aria-busy'),
              animations: node
                .getAnimations({ subtree: true })
                .map((animation) => animation.effect?.getTiming()),
            }));

            await expect(
              page.getByText('check your email', { exact: true }),
            ).toBeVisible();
            await mark('code route visible');

            await open('onboarding-coming-up', 'empty');
            await page.getByRole('checkbox', { name: 'Job interviews' }).tap();
            await button('continue').tap();
            await expect(
              page.getByText('Hate or harassment', { exact: true }),
            ).toBeVisible();
            await mark('onboarding concerns visible');

            for (const name of [
              'archive-processing-and-rejected',
              'dashboard-tabs-and-links',
              'profile-confirmations',
            ]) {
              const flow = flows.find((item) => item.name === name);

              assert.ok(flow);
              await open(flow.screen, flow.state ?? 'demo');
              await flow.steps(page, mark);

              if (name === 'dashboard-tabs-and-links') {
                await button('Review first post').tap();
                await expect(
                  page.getByText('Why it’s flagged', { exact: true }),
                ).toBeVisible();
                await mark('review detail visible');
              }
            }

            let poll = 0;
            await page.route(`${apiOrigin}/v1/scans/${scanId}`, (route) =>
              route.fulfill({
                json: {
                  ...scan('demo', true),
                  progress: [0.12, 0.62, 0.86][Math.min(2, poll++)],
                },
                headers: {
                  'access-control-allow-origin': origin,
                  'access-control-allow-credentials': 'true',
                },
              }),
            );
            await page.goto(screenUrl('scan-progress', 'demo', origin).href);

            const track = page.getByRole('progressbar', {
              name: 'Scan progress',
            });

            const fill = track.locator('> div');

            const visiblePercent = () =>
              fill.evaluate((node) => {
                const track = node.parentElement?.getBoundingClientRect();
                const bar = node.getBoundingClientRect();

                if (!track?.width) throw new Error('Scan track has no width');

                return Math.round(
                  ((bar.right - track.left) / track.width) * 100,
                );
              });

            await expect.poll(visiblePercent).toBe(12);
            await mark('scan progress samples start');

            const progress = await track.evaluate(
              (node) =>
                new Promise<object[]>((done) => {
                  const fill = node.firstElementChild;

                  if (!fill) throw new Error('Scan fill not mounted');
                  const frames: object[] = [];
                  const started = performance.now();

                  const sample = () => {
                    const time = Math.round(performance.now() - started);
                    const track = node.getBoundingClientRect();
                    const bar = fill.getBoundingClientRect();
                    const style = getComputedStyle(fill);
                    frames.push({
                      time,
                      value: node.getAttribute('aria-valuenow'),
                      fraction:
                        Math.round(
                          ((bar.right - track.left) / track.width) * 1000,
                        ) / 1000,
                      left: track.left,
                      width: track.width,
                      property: style.transitionProperty,
                      duration: style.transitionDuration,
                      easing: style.transitionTimingFunction,
                    });

                    if (time < 2600) requestAnimationFrame(sample);
                    else done(frames);
                  };

                  requestAnimationFrame(sample);
                }),
            );

            await expect.poll(visiblePercent).toBe(86);
            await page.emulateMedia({
              reducedMotion:
                reducedMotion === 'reduce' ? 'no-preference' : 'reduce',
            });
            const switchedPreference = await appearance(fill);
            assert.deepEqual(errors, []);
            assert.deepEqual(problems, []);
            await writeFile(
              join(out, `${tag}.json`),
              JSON.stringify(
                {
                  reducedMotion,
                  carousel,
                  normal,
                  pressed,
                  released,
                  pending,
                  events,
                  progress,
                  switchedPreference,
                },
                null,
                2,
              ),
            );
          } finally {
            await context.close();
            await video?.saveAs(join(out, `${tag}.webm`));
          }

          console.log(`${label}: ${tag}`);
        }),
      );
    } finally {
      await browser.close();
    }
  }
} finally {
  await server.close();
}
