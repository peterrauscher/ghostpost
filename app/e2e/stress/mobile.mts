import assert from 'node:assert/strict';
import { join } from 'node:path';
import {
  chromium,
  devices,
  expect,
  webkit,
  type Locator,
} from '@playwright/test';
import { makeData } from './fixtures.mts';
import { openScreen, screenUrl } from './screens.mts';
import { apiOrigin, bindStress } from './session.mts';
import { serveExport } from './static.mts';

const out = 'e2e/artifacts/mobile-native';

const server = await serveExport(
  join(out, 'web-export'),
  apiOrigin,
  process.argv.includes('--reuse-export'),
);

const { origin } = server;
const email = 'mobile@example.com';

function computed(locator: Locator, property: string) {
  return locator.evaluate(
    (node, key) => getComputedStyle(node).getPropertyValue(key),
    property,
  );
}

try {
  const html = await fetch(`${origin}/login`).then((response) =>
    response.text(),
  );

  for (const [engine, device] of [
    [webkit, 'iPhone 13'],
    [chromium, 'Pixel 7'],
  ] as const) {
    const browser = await engine.launch();

    try {
      const context = await browser.newContext({
        ...devices[device],
        hasTouch: true,
        isMobile: true,
        colorScheme: 'dark',
      });

      const page = await context.newPage();
      const pageErrors: string[] = [];
      page.on('pageerror', (error) => pageErrors.push(error.message));
      const problems = await bindStress(page, origin, false);
      const tag = device.toLowerCase().replaceAll(' ', '-');

      const shot = (target: string) =>
        page.screenshot({ path: join(out, `${tag}--${target}.png`) });

      const safeScreen = page.locator('[data-safe-area="screen"]:visible');
      const tabs = page.locator('[data-safe-area="tabs"]');
      const theme = page.locator('meta[name="theme-color"]');

      const insetStyle =
        ':root { --safe-top: 51px; --safe-right: 24px; --safe-bottom: 34px; --safe-left: 36px; }';

      const open = (name: Parameters<typeof openScreen>[1]) =>
        openScreen(page, name, 'demo', email, origin);

      await open('welcome');
      assert.deepEqual(
        await page.evaluate((markup) => {
          const html = new DOMParser().parseFromString(markup, 'text/html');

          return ['viewport', 'color-scheme', 'theme-color'].map((name) =>
            Array.from(
              html.querySelectorAll<HTMLMetaElement>(`meta[name="${name}"]`),
              (meta) => meta.content,
            ),
          );
        }, html),
        [
          [
            'width=device-width, initial-scale=1, viewport-fit=cover, interactive-widget=resizes-content',
          ],
          ['light'],
          ['#FAFAFC'],
        ],
      );
      await expect(theme).toHaveCount(1);
      await expect(theme).toHaveAttribute('content', '#F7F1FF');
      assert.equal(
        await page.evaluate(
          () => matchMedia('(hover: none) and (pointer: coarse)').matches,
        ),
        true,
      );
      await expect(page.locator('html')).toHaveCSS(
        '-webkit-tap-highlight-color',
        'rgba(0, 0, 0, 0)',
      );
      const textSizeAdjust = '-webkit-text-size-adjust';

      if (
        await page.evaluate(
          (prop) => CSS.supports(prop, '100%'),
          textSizeAdjust,
        )
      )
        await expect(page.locator('html')).toHaveCSS(textSizeAdjust, '100%');
      await expect(page.locator('html')).toHaveCSS('color-scheme', 'light');

      for (const selector of ['html', 'body'])
        await expect(page.locator(selector)).toHaveCSS(
          'overscroll-behavior',
          'none',
        );
      await expect(page.locator('body')).toHaveCSS('overflow', 'hidden');
      assert.equal(
        await page.locator('#root').evaluate((node) => node.clientHeight),
        await page.evaluate(() => innerHeight),
      );

      await page.addStyleTag({ content: insetStyle });

      for (const [side, size] of [
        ['top', 51],
        ['bottom', 34],
        ['left', 36],
        ['right', 24],
      ] as const)
        await expect(safeScreen).toHaveCSS(`padding-${side}`, `${size}px`);
      const pager = page.locator('[data-app-scroll="pager"]');
      const snap = page.locator('[data-app-snap]');
      const slides = page.locator('[data-app-scroll="slide"]');

      await expect(pager).toHaveCSS('touch-action', 'auto');
      await expect(pager).toHaveCSS('overscroll-behavior', 'contain');
      await expect(pager).toHaveCSS('scroll-snap-type', 'x mandatory');
      await expect(snap.first()).toHaveCSS('scroll-snap-align', 'start');
      await expect(slides.first()).toHaveCSS('overscroll-behavior-x', 'auto');
      await expect(slides.first()).toHaveCSS(
        'overscroll-behavior-y',
        'contain',
      );
      assert.equal(
        await pager.evaluate((node) => node.clientWidth),
        await slides.first().evaluate((node) => node.clientWidth),
      );
      await shot('welcome-insets');

      if (engine === chromium) {
        const cdp = await context.newCDPSession(page);
        const bounds = await pager.boundingBox();
        assert.ok(bounds);
        const y = Math.round(bounds.y + bounds.height / 2);
        const x = Math.round(bounds.x + bounds.width * 0.9);
        await cdp.send('Input.dispatchTouchEvent', {
          type: 'touchStart',
          touchPoints: [{ x, y }],
        });

        for (let step = 1; step <= 8; step++) {
          await cdp.send('Input.dispatchTouchEvent', {
            type: 'touchMove',
            touchPoints: [{ x: x - Math.round((bounds.width * step) / 11), y }],
          });
        }

        await cdp.send('Input.dispatchTouchEvent', {
          type: 'touchEnd',
          touchPoints: [],
        });
        await cdp.detach();
      } else {
        await pager.evaluate((node) => {
          node.scrollLeft = node.clientWidth * 0.9;
        });
      }
      // The track settles on one slide boundary, not a fraction or a vertical pan.

      await expect
        .poll(() =>
          pager.evaluate((node) =>
            Math.abs(node.scrollLeft - node.clientWidth),
          ),
        )
        .toBeLessThan(2);
      await expect(
        page.getByText('get started', { exact: true }),
      ).toBeInViewport();

      await open('login');
      const field = page.getByRole('textbox', { name: 'Email address' });
      const back = page.getByRole('button', { name: 'Go back' });
      const send = page.getByRole('button', { name: 'send code' });

      const assertInput = async (
        input: Locator,
        attrs: Record<string, string>,
      ) => {
        assert.ok(Number.parseFloat(await computed(input, 'font-size')) >= 16);
        await expect(input).toHaveCSS('touch-action', 'manipulation');
        assert.notEqual(await computed(input, 'user-select'), 'none');

        for (const [key, value] of Object.entries({
          autocapitalize: 'none',
          autocorrect: 'off',
          ...attrs,
        }))
          await expect(input).toHaveAttribute(key, value);
      };

      await assertInput(field, {
        type: 'email',
        inputmode: 'email',
        autocomplete: 'email',
        enterkeyhint: 'send',
      });
      await expect(page.locator('[data-app-scroll="contained"]')).toHaveCSS(
        'overscroll-behavior',
        'contain',
      );

      const touchCallout = '-webkit-touch-callout';

      const hasTouchCallout = await page.evaluate(
        (property) => CSS.supports(property, 'none'),
        touchCallout,
      );

      for (const control of [back, send]) {
        await expect(control).toHaveCSS('touch-action', 'manipulation');
        await expect(control).toHaveCSS('user-select', 'none');

        if (hasTouchCallout)
          await expect(control).toHaveCSS(touchCallout, 'none');
      }

      assert.notEqual(
        await computed(
          page.getByText('log in', { exact: true }),
          'user-select',
        ),
        'none',
      );

      const idle = await back.evaluate((node) => {
        const style = getComputedStyle(node);

        return [
          style.opacity,
          style.backgroundColor,
          style.color,
          style.transform,
          style.filter,
          style.boxShadow,
        ];
      });

      await back.hover();
      assert.deepEqual(
        await back.evaluate((node) => {
          const style = getComputedStyle(node);

          return [
            style.opacity,
            style.backgroundColor,
            style.color,
            style.transform,
            style.filter,
            style.boxShadow,
          ];
        }),
        idle,
      );
      await page.mouse.down();
      await expect(back).toHaveCSS('opacity', '0.76');
      await page.mouse.move(0, 0);
      await page.mouse.up();
      await expect(back).toHaveCSS('opacity', idle[0]);
      await field.tap();
      await expect(field).toBeFocused();
      assert.equal(await page.evaluate(() => visualViewport?.scale), 1);
      await shot('login');

      await field.press('Enter');
      const code = page.getByRole('textbox', { name: 'Sign-in code' });
      await assertInput(code, {
        type: 'text',
        inputmode: 'numeric',
        autocomplete: 'one-time-code',
        enterkeyhint: 'done',
        maxlength: '6',
      });
      await code.tap();
      await expect(code).toBeFocused();
      await shot('login-code');
      // Resize the layout viewport to exercise the keyboard-constrained form, not the keyboard itself.
      const size = page.viewportSize();
      assert.ok(size);
      await page.setViewportSize({ width: size.width, height: 315 });
      await page.addStyleTag({ content: insetStyle });
      await expect(page.locator('#root')).toHaveCSS('height', '315px');
      await page
        .getByRole('button', { name: /^resend code/ })
        .scrollIntoViewIfNeeded();
      await expect(
        page.getByRole('button', { name: /^resend code/ }),
      ).toBeInViewport();
      await shot('short-code-viewport');
      await page.setViewportSize(size);
      await code.fill('123456');
      await code.press('Enter');
      await expect(
        page.getByText('overall risk level', { exact: true }),
      ).toBeVisible();

      await open('home');
      await page.addStyleTag({ content: insetStyle });
      await expect(tabs).toHaveCSS('padding-bottom', '34px');
      await expect(tabs).toHaveCSS('padding-left', '36px');
      await expect(tabs).toHaveCSS('padding-right', '24px');
      await expect(safeScreen).toHaveCSS('padding-top', '51px');
      await expect(safeScreen).toHaveCSS('padding-bottom', '0px');
      await expect(tabs.getByRole('tab', { name: 'home' })).toHaveCSS(
        'touch-action',
        'manipulation',
      );
      const tabBounds = await tabs.boundingBox();
      assert.ok(tabBounds);
      assert.equal(
        Math.round(tabBounds.y + tabBounds.height),
        await page.evaluate(() => innerHeight),
      );
      await shot('tabs-insets');
      await tabs.getByRole('tab', { name: 'scan' }).tap();
      await expect(theme).toHaveAttribute('content', '#F7F1FF');

      const privacy = page.getByText('Your data stays private', {
        exact: true,
      });

      await expect(safeScreen.filter({ has: privacy })).toHaveCSS(
        'padding-bottom',
        '0px',
      );
      await tabs.getByRole('tab', { name: 'home' }).tap();
      await expect(theme).toHaveAttribute('content', '#FAFAFC');

      const { onboarding } = makeData('empty', 'archives');
      onboarding.answers.disclosureConsent.accepted = false;

      await page.route(
        `${apiOrigin}/v1/me/onboarding`,
        (route) =>
          route.fulfill({
            json: onboarding,
            headers: {
              'access-control-allow-origin': origin,
              'access-control-allow-credentials': 'true',
            },
          }),
        { times: 1 },
      );

      await openScreen(page, 'archives', 'empty', email, origin);
      await expect(page.locator('[data-selectable]')).toHaveCSS(
        'user-select',
        'text',
      );

      await page.goto(screenUrl('onboarding-concerns', 'demo', origin).href);
      await expect(
        page.getByRole('checkbox', { name: 'Hate or harassment' }),
      ).toBeVisible();

      const onboardingFooter = page.locator('[data-safe-onboarding-footer]');
      const footerGutter = await computed(onboardingFooter, 'padding-left');

      await page.addStyleTag({ content: insetStyle });
      await expect(theme).toHaveAttribute('content', '#FBF9FF');
      await expect(page.locator('[data-safe-area="onboarding"]')).toHaveCSS(
        'padding-top',
        '59px',
      );
      await expect(onboardingFooter).toHaveCSS('padding-bottom', '38px');
      await expect(onboardingFooter).toHaveCSS('padding-left', footerGutter);
      await expect(page.locator('[data-app-scroll="contained"]')).toHaveCSS(
        'overscroll-behavior',
        'contain',
      );
      await shot('onboarding-insets');

      await open('review');
      await page.addStyleTag({ content: insetStyle });
      await expect(safeScreen).toHaveCSS('padding-bottom', '34px');
      await expect(page.locator('[data-app-scroll="contained"]')).toHaveCSS(
        'overscroll-behavior',
        'contain',
      );
      await expect(
        page.getByRole('button', { name: 'Review first post' }),
      ).toBeInViewport();
      await shot('review-insets');

      assert.deepEqual(problems, []);
      assert.deepEqual(pageErrors, []);
      console.log(
        `${device}: passed static metadata, touch, press-in, scroll, forms, and injected insets`,
      );
    } finally {
      await browser.close();
    }
  }
} finally {
  await server.close();
}
