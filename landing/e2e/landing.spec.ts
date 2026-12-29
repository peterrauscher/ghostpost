import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { expect, test, type Page } from '@playwright/test';

/*
 * Ways the landing page can fail that these tests catch:
 * - Edge caching: hashed assets not immutable, or unknown paths not returning the 404 page.
 * - Runtime: any console error / uncaught exception (demo script crash leaves a frozen phone).
 * - Demo autoplay stalls: never leaves the scan screen, never opens a flag, never resolves one.
 * - Takeover: a visitor tap mid-scan leaves the phone stuck, or actions don't update count/risk.
 * - Waitlist: CTAs not leading to the form, bad input accepted, good input not persisted/normalized,
 *   duplicates erroring or leaking membership, no-JS posts dead-ending, spam not rate limited.
 * - Mobile: horizontal overflow, the phone not fitting the viewport, or a white band above the page on
 *   notched phones.
 * - Typography/spacing: marketing roles drifting off the shared scale, outranking the hero, leaking into
 *   PhoneDemo, or section rhythm leaving the 4px spacing scale.
 * - Shared pages: FAQ/contact regressing on the shared header, footer, or pill controls.
 * - Discoverability: robots/sitemap/llms.txt/manifest missing or pointing at the wrong origin, social card
 *   image broken or the wrong size, utility pages indexable, invalid JSON-LD.
 * Artifacts: screenshots + a video of every test, the persisted waitlist rows, and the discovery files, under e2e/artifacts/.
 */

/**
 * Each test gets its own client IP so the per-IP rate limiter never couples tests. wrangler dev passes this
 * header through; in production Cloudflare's edge overwrites it with the real address.
 */
const runOctet = Math.floor(Math.random() * 250);
let ipCounter = 0;
const nextIp = () => `10.${runOctet}.${Math.floor(Math.random() * 250)}.${++ipCounter}`;
// Unique per run so persisted rows from earlier runs never satisfy (or collide with) this run's checks.
const runId = Date.now().toString(36);

function queryWaitlist(sql: string): Record<string, unknown>[] {
  const out = execFileSync('bunx', ['wrangler', 'd1', 'execute', 'ghostpost-waitlist', '--local', '--json', '--command', sql], {
    encoding: 'utf8',
    stdio: ['ignore', 'pipe', 'ignore'],
  });
  return (JSON.parse(out) as { results: Record<string, unknown>[] }[])[0].results;
}

/** Viewport capture centred on the phone (element captures taller than the viewport render blank in Chromium). */
async function capturePhone(page: Page, name: string) {
  await page.locator('.d-screen').evaluate((el) => el.scrollIntoView({ block: 'center', behavior: 'instant' }));
  await page.waitForTimeout(500);
  await page.screenshot({ path: artifact(name) });
}

const artifact = (name: string) => `e2e/artifacts/${test.info().project.name}-${name}.png`;

/** Scroll the whole page once so every scroll-triggered reveal has fired before a full-page capture. */
async function revealAll(page: Page) {
  const height = await page.evaluate(() => document.documentElement.scrollHeight);
  for (let y = 0; y < height; y += 400) {
    await page.evaluate((top) => window.scrollTo({ top, behavior: 'instant' }), y);
    await page.waitForTimeout(60);
  }
  await page.waitForTimeout(1600);
}

function collectErrors(page: Page) {
  const errors: string[] = [];
  page.on('console', (message) => message.type() === 'error' && errors.push(message.text()));
  page.on('pageerror', (error) => errors.push(error.message));
  return errors;
}

test('edge headers: hashed assets are immutable, HTML revalidates, unknown paths 404', async ({ request }) => {
  const home = await request.get('/');
  expect(home.status()).toBe(200);
  expect(home.headers()['content-type']).toContain('text/html');
  expect(home.headers()['x-content-type-options']).toBe('nosniff');
  // HTML is served from the edge but revalidated by ETag, so a deploy is visible immediately.
  expect(home.headers()['cache-control']).toBe('public, max-age=0, must-revalidate');
  expect(home.headers()['etag']).toBeTruthy();

  const asset = (await home.text()).match(/\/_astro\/[\w.-]+\.(?:js|woff2|webp)/)?.[0];
  expect(asset, 'page references a hashed /_astro asset').toBeTruthy();
  const assetResponse = await request.get(asset!);
  expect(assetResponse.status()).toBe(200);
  expect(assetResponse.headers()['cache-control']).toBe('public, max-age=31536000, immutable');

  const missing = await request.get('/definitely-not-a-page');
  expect(missing.status()).toBe(404);
  expect(await missing.text()).toContain('this page ghosted you.');
});

test('discoverability: robots, sitemap, llms.txt, manifest, social card, and structured data', async ({ page, request }) => {
  const origin = 'https://getghostpost.com';
  const fetchText = async (path: string, type: string) => {
    const response = await request.get(path);
    expect(response.status(), path).toBe(200);
    expect(response.headers()['content-type'], path).toContain(type);
    const body = await response.text();
    writeFileSync(`e2e/artifacts/${test.info().project.name}-${path.slice(1)}`, body);
    return body;
  };

  expect(await fetchText('/robots.txt', 'text/plain')).toContain(`Sitemap: ${origin}/sitemap.xml`);
  const sitemap = await fetchText('/sitemap.xml', 'xml');
  expect([...sitemap.matchAll(/<loc>(.*?)<\/loc>/g)].map((m) => m[1])).toEqual([`${origin}/`]);
  const llms = await fetchText('/llms.txt', 'text/');
  expect(llms).toMatch(/^# Ghostpost\n\n> .+\n/);
  expect(llms).toContain(`](${origin}/)`);
  const manifest = JSON.parse(await fetchText('/site.webmanifest', ''));
  for (const icon of manifest.icons) expect((await request.get(icon.src)).status(), icon.src).toBe(200);

  await page.goto('/');
  const meta = (selector: string) => page.locator(selector).first().getAttribute('content');
  const title = await page.title();
  expect(title.length).toBeLessThanOrEqual(60);
  expect((await meta('meta[name="description"]'))!.length).toBeLessThanOrEqual(160);
  expect(await meta('meta[property="og:title"]')).toBe(title);
  expect(await meta('meta[name="twitter:card"]')).toBe('summary_large_image');
  expect(await meta('meta[name="robots"]')).not.toContain('noindex');
  expect(await page.locator('link[rel="canonical"]').getAttribute('href')).toBe(`${origin}/`);

  // The card URL is absolute on the production origin; fetch the same path locally and check its real size.
  const cardUrl = new URL((await meta('meta[property="og:image"]'))!);
  expect(cardUrl.origin).toBe(origin);
  const card = await request.get(cardUrl.pathname);
  expect(card.status()).toBe(200);
  const png = await card.body();
  expect([png.readUInt32BE(16), png.readUInt32BE(20)]).toEqual([1200, 630]);
  expect(await meta('meta[property="og:image:width"]')).toBe('1200');

  const graph = JSON.parse((await page.locator('script[type="application/ld+json"]').textContent())!)['@graph'];
  expect(graph.map((node: { '@type': string }) => node['@type'])).toEqual(['Organization', 'WebSite', 'MobileApplication']);

  for (const path of ['/404', '/joined/', '/oops/']) {
    await page.goto(path);
    expect(await meta('meta[name="robots"]'), path).toBe('noindex');
  }
});

test('page renders, CTAs lead to the waitlist, demo autoplays scan → review → clean up', async ({ page }) => {
  const errors = collectErrors(page);
  await page.goto('/');

  await expect(page.getByRole('heading', { level: 1 })).toHaveText(/let’s clean\s*your slate\./);
  await page.screenshot({ path: artifact('hero') });
  const ctas = page.locator('a[href$="#join"]');
  expect(await ctas.count()).toBeGreaterThanOrEqual(2);
  for (const text of await ctas.allInnerTexts()) {
    expect(['join the waitlist', 'get early access']).toContain(text.trim().toLowerCase());
  }
  await expect(page.locator('#join form[data-waitlist]')).toHaveCount(1);
  await expect(page.locator('a[href*="login"]')).toHaveCount(0);

  const demo = page.locator('[data-demo]');
  const screen = demo.locator('.d-screen');
  await demo.scrollIntoViewIfNeeded();

  await expect(screen).toHaveAttribute('data-view', 'scan');
  await expect(screen).toHaveAttribute('data-view', 'home', { timeout: 10_000 });
  await expect(demo.locator('[data-field="count"]')).toHaveText('4');
  await capturePhone(page, 'demo-home');
  await expect(screen).toHaveAttribute('data-view', 'detail', { timeout: 10_000 });
  await expect(demo.locator('[data-field="d-quote"]')).toContainText('never drinking again');
  // Autoplay taps "Delete Ghostpost copy": high-risk flag disappears, overall risk drops to Medium.
  await expect(demo.locator('[data-field="count"]')).toHaveText('3', { timeout: 10_000 });
  await expect(demo.locator('[data-field="risk-label"]')).toHaveText('Medium');
  await expect(demo.locator('.d-row')).toHaveCount(3);

  await revealAll(page);
  await page.screenshot({ path: artifact('full'), fullPage: true });
  expect(errors).toEqual([]);
});

test('visitor can take over mid-scan and drive the demo', async ({ page }) => {
  const errors = collectErrors(page);
  await page.goto('/');
  const demo = page.locator('[data-demo]');
  const screen = demo.locator('.d-screen');
  await demo.scrollIntoViewIfNeeded();
  await expect(screen).toHaveAttribute('data-view', 'scan');

  await screen.click({ position: { x: 40, y: 400 } });
  await expect(demo).toHaveAttribute('data-mode', 'manual');
  // The interrupted scan still finishes on its own.
  await expect(screen).toHaveAttribute('data-view', 'home', { timeout: 10_000 });

  await demo.locator('.d-row__btn[data-id="p3"]').click();
  await expect(screen).toHaveAttribute('data-view', 'detail');
  await expect(demo.locator('[data-field="d-platform"]')).toHaveText('TikTok');
  await demo.locator('[data-action="back"]').click();
  await expect(screen).toHaveAttribute('data-view', 'home');
  await expect(demo.locator('[data-field="count"]')).toHaveText('4');

  // Resolve every flag through the banner CTA; each action shrinks the list.
  for (const [action, remaining] of [['delete', 3], ['archive', 2], ['keep', 1], ['resolve', 0]] as const) {
    await demo.locator('[data-action="review"]').click();
    await expect(screen).toHaveAttribute('data-view', 'detail');
    await demo.locator(`[data-action="${action}"]`).click();
    await expect(screen).toHaveAttribute('data-view', 'home');
    await expect(demo.locator('[data-field="count"]')).toHaveText(String(remaining));
  }
  await expect(demo.locator('[data-field="headline"]')).toHaveText('your slate is clean. nice work ✨');
  await expect(demo.locator('[data-field="risk-label"]')).toHaveText('Clear');
  await expect(demo.getByText('nothing left to review 👻')).toBeVisible();
  await capturePhone(page, 'demo-clean');

  // "scan again" restarts with a fresh set of flags.
  await demo.locator('[data-action="review"]').click();
  await expect(screen).toHaveAttribute('data-view', 'scan');
  await expect(screen).toHaveAttribute('data-view', 'home', { timeout: 10_000 });
  await expect(demo.locator('[data-field="count"]')).toHaveText('4');
  expect(errors).toEqual([]);
});

test('waitlist: hero takes an email, CTA takes a phone, both persist normalized', async ({ page }) => {
  const errors = collectErrors(page);
  await page.setExtraHTTPHeaders({ 'CF-Connecting-IP': nextIp() });
  const project = test.info().project.name;
  const email = `Jordan+${runId}-${project}@Example.com`;
  const digits = String((Date.now() + project.length) % 10_000_000).padStart(7, '0');
  const phone = `(415) ${digits.slice(0, 3)}-${digits.slice(3)}`;
  await page.goto('/');

  const hero = page.locator('form[data-waitlist]').first();
  const heroStatus = hero.locator('[data-waitlist-status]');
  await hero.getByRole('textbox', { name: 'Email or phone number' }).fill('not a contact');
  await hero.getByRole('button', { name: 'join the waitlist' }).click();
  await expect(heroStatus).toHaveText('that doesn’t look like an email or phone number.');
  await expect(hero).toHaveAttribute('data-state', 'error');

  await hero.getByRole('textbox', { name: 'Email or phone number' }).fill(email);
  await hero.getByRole('button', { name: 'join the waitlist' }).click();
  await expect(heroStatus).toHaveText('you’re on the list 👻 we’ll email you.');
  await page.screenshot({ path: artifact('waitlist-hero-joined') });

  // The header CTA jumps to the closing form.
  await page.locator('header').getByRole('link', { name: 'get early access' }).click();
  await expect(page).toHaveURL(/#join$/);
  const cta = page.locator('#join form[data-waitlist]');
  await expect(cta).toBeInViewport();
  await cta.getByRole('textbox', { name: 'Email or phone number' }).fill(phone);
  await cta.getByRole('button', { name: 'join the waitlist' }).click();
  await expect(cta.locator('[data-waitlist-status]')).toHaveText('you’re on the list 👻 we’ll text you.');
  await cta.screenshot({ path: artifact('waitlist-cta-joined') });

  const rows = queryWaitlist(
    `SELECT contact, kind, source FROM waitlist WHERE contact IN ('${email.toLowerCase()}', '+1415${digits}') ORDER BY kind`,
  );
  expect(rows).toEqual([
    { contact: email.toLowerCase(), kind: 'email', source: 'hero' },
    { contact: `+1415${digits}`, kind: 'phone', source: 'cta' },
  ]);
  writeFileSync(`e2e/artifacts/${project}-waitlist-rows.json`, `${JSON.stringify(rows, null, 2)}\n`);
  expect(errors).toEqual([]);
});

test('waitlist API: duplicates are silent no-ops, honeypot is dropped, bursts are rate limited', async ({ request }) => {
  const headers = { Accept: 'application/json', 'CF-Connecting-IP': nextIp() };
  const contact = `dupe-${runId}-${test.info().project.name}@example.com`;
  const join = (form: Record<string, string>) => request.post('/api/waitlist', { headers, multipart: form });

  const first = await join({ contact, source: 'hero' });
  const again = await join({ contact: contact.toUpperCase(), source: 'cta' });
  expect([first.status(), again.status()]).toEqual([200, 200]);
  expect(await again.json()).toEqual({ ok: true });
  expect(queryWaitlist(`SELECT source FROM waitlist WHERE contact = '${contact}'`)).toEqual([{ source: 'hero' }]);

  const bot = `bot-${runId}-${test.info().project.name}@example.com`;
  expect((await join({ contact: bot, company: 'Acme' })).status()).toBe(200);
  expect(queryWaitlist(`SELECT id FROM waitlist WHERE contact = '${bot}'`)).toEqual([]);

  // Limit is 5 per minute per IP and three were spent above.
  const statuses: number[] = [];
  for (let i = 0; i < 4; i++) statuses.push((await join({ contact: `burst-${i}-${runId}@example.com` })).status());
  expect(statuses).toEqual([200, 200, 429, 429]);
  const limited = await join({ contact: `burst-x-${runId}@example.com` });
  expect(await limited.json()).toEqual({ ok: false, error: 'too many tries. give it a minute and try again.' });

  expect((await request.get('/api/waitlist')).status()).toBe(405);
});

test.describe('without JavaScript', () => {
  test.use({ javaScriptEnabled: false });

  test('waitlist form still works and lands on a confirmation page', async ({ page }) => {
    await page.setExtraHTTPHeaders({ 'CF-Connecting-IP': nextIp() });
    await page.goto('/');
    const hero = page.locator('form[data-waitlist]').first();
    await hero.getByRole('textbox', { name: 'Email or phone number' }).fill(`nojs-${runId}-${test.info().project.name}@example.com`);
    await hero.getByRole('button', { name: 'join the waitlist' }).click();
    await expect(page).toHaveURL(/\/joined\/$/);
    await expect(page.getByRole('heading', { level: 1 })).toHaveText('you’re on the list 👻');

    await page.goto('/');
    await page.locator('form[data-waitlist]').first().getByRole('textbox', { name: 'Email or phone number' }).fill('nope');
    await page.locator('form[data-waitlist]').first().getByRole('button', { name: 'join the waitlist' }).click();
    await expect(page).toHaveURL(/\/oops\/$/);
    await expect(page.getByRole('link', { name: 'try again' })).toHaveAttribute('href', '/#join');
  });
});

test('layout fits the viewport without horizontal scroll', async ({ page }) => {
  await page.goto('/');
  const { scrollWidth, innerWidth } = await page.evaluate(() => ({
    scrollWidth: document.documentElement.scrollWidth,
    innerWidth: window.innerWidth,
  }));
  expect(scrollWidth).toBeLessThanOrEqual(innerWidth);
  const phone = await page.locator('.d-phone').boundingBox();
  expect(phone!.x).toBeGreaterThanOrEqual(0);
  expect(phone!.x + phone!.width).toBeLessThanOrEqual(innerWidth);
});

test('marketing typography and spacing follow the shared scale across breakpoints', async ({ page }) => {
  test.skip(test.info().project.name !== 'desktop', 'widths are set explicitly in this test');
  await page.goto('/');
  await page.evaluate(() => document.fonts.ready);

  const roles: Record<string, { selector: string; desktop: number; mobile: number; weight: number; tracking?: number }> = {
    hero: { selector: '.hero__title', desktop: 72, mobile: 44, weight: 700, tracking: -0.035 },
    closing: { selector: '.cta__title', desktop: 56, mobile: 36, weight: 700 },
    section: { selector: '.receipts__title', desktop: 40, mobile: 30, weight: 700 },
    feature: { selector: '.feature__title', desktop: 36, mobile: 28, weight: 700 },
    quote: { selector: '.statement__quote', desktop: 32, mobile: 24, weight: 700 },
    stat: { selector: '.receipts__value', desktop: 64, mobile: 48, weight: 700 },
    lead: { selector: '.hero__lede', desktop: 20, mobile: 18, weight: 400 },
    statLabel: { selector: '.receipts__label', desktop: 20, mobile: 18, weight: 700 },
    body: { selector: '.feature__body', desktop: 16, mobile: 16, weight: 400 },
    bullet: { selector: '.feature__list li', desktop: 16, mobile: 16, weight: 400 },
    input: { selector: '.wl__input', desktop: 16, mobile: 16, weight: 400 },
    submit: { selector: '.wl__submit', desktop: 16, mobile: 16, weight: 600 },
    pill: { selector: 'header .pill', desktop: 16, mobile: 16, weight: 600 },
    footerHeading: { selector: '.footer__cols h3', desktop: 16, mobile: 16, weight: 700 },
    fine: { selector: '.wl__fine', desktop: 14, mobile: 14, weight: 400 },
    source: { selector: '.receipts__source', desktop: 14, mobile: 14, weight: 400 },
    footerText: { selector: '.footer__brand p', desktop: 14, mobile: 14, weight: 400 },
    eyebrow: { selector: '.feature__eyebrow', desktop: 14, mobile: 14, weight: 500 },
    receiptsPill: { selector: '.receipts__pill', desktop: 14, mobile: 14, weight: 500 },
    byline: { selector: '.statement__by', desktop: 14, mobile: 14, weight: 500 },
    nav: { selector: '.header__nav a', desktop: 14, mobile: 14, weight: 500 },
    footerLink: { selector: '.footer__cols a', desktop: 14, mobile: 14, weight: 500 },
    status: { selector: '.wl__status', desktop: 14, mobile: 14, weight: 600 },
  };
  const roleSelectors = Object.fromEntries(Object.entries(roles).map(([name, role]) => [name, role.selector]));

  const spacing: Record<string, { selector: string; property: string }> = {
    heroPadTop: { selector: '.hero', property: 'padding-top' },
    heroPadBottom: { selector: '.hero', property: 'padding-bottom' },
    featuresPadTop: { selector: '.features', property: 'padding-top' },
    featuresPadBottom: { selector: '.features', property: 'padding-bottom' },
    featuresGap: { selector: '.features__stack', property: 'row-gap' },
    featureColumnGap: { selector: '.feature', property: 'column-gap' },
    featureRowGap: { selector: '.feature', property: 'row-gap' },
    featureListGap: { selector: '.feature__list', property: 'margin-top' },
    receiptsPadTop: { selector: '.receipts', property: 'padding-top' },
    receiptsPadBottom: { selector: '.receipts', property: 'padding-bottom' },
    receiptsGridMarginTop: { selector: '.receipts__grid', property: 'margin-top' },
    statementPadTop: { selector: '.statement', property: 'padding-top' },
    ctaPadTop: { selector: '.cta', property: 'padding-top' },
    ctaCardPadTop: { selector: '.cta__card', property: 'padding-top' },
    ctaCardPadLeft: { selector: '.cta__card', property: 'padding-left' },
    ctaCardGap: { selector: '.cta__card', property: 'row-gap' },
    footerPadTop: { selector: '.footer', property: 'padding-top' },
    footerInnerGap: { selector: '.footer__inner', property: 'column-gap' },
    footerColsRowGap: { selector: '.footer__cols', property: 'row-gap' },
    footerColsColumnGap: { selector: '.footer__cols', property: 'column-gap' },
    headerPadTop: { selector: '.header', property: 'padding-top' },
    waitlistGap: { selector: '.wl', property: 'row-gap' },
    dividerHeight: { selector: '.divider', property: 'height' },
  };

  const readComputed = (entries: Record<string, string>) =>
    page.evaluate((map: Record<string, string>) => {
      const result: Record<string, { size: number; weight: number; tracking: number }> = {};
      for (const [name, selector] of Object.entries(map)) {
        const el = document.querySelector(selector);
        if (!el) throw new Error(`missing ${selector}`);
        const style = getComputedStyle(el);
        const size = Number.parseFloat(style.fontSize);
        result[name] = {
          size,
          weight: Number(style.fontWeight),
          tracking: style.letterSpacing === 'normal' ? 0 : Number.parseFloat(style.letterSpacing) / size,
        };
      }
      return result;
    }, entries);

  const readSpacing = (entries: Record<string, { selector: string; property: string }>) =>
    page.evaluate((map: Record<string, { selector: string; property: string }>) => {
      const result: Record<string, number> = {};
      for (const [name, { selector, property }] of Object.entries(map)) {
        const el = document.querySelector(selector);
        if (!el) throw new Error(`missing ${selector}`);
        result[name] = Number.parseFloat(getComputedStyle(el).getPropertyValue(property));
      }
      return result;
    }, entries);

  const expectedSpacing = (width: number) => {
    const mobile = width <= 767;
    const tablet = width <= 1023;
    const narrow = width <= 640;
    return {
      heroPadTop: mobile ? 96 : 128,
      heroPadBottom: mobile ? 96 : 128,
      featuresPadTop: mobile ? 64 : tablet ? 96 : 128,
      featuresPadBottom: mobile ? 64 : tablet ? 96 : 128,
      featuresGap: mobile ? 48 : 64,
      featureColumnGap: tablet ? 48 : 64,
      featureRowGap: tablet ? 48 : 64,
      featureListGap: mobile ? 32 : 48,
      receiptsPadTop: narrow ? 64 : 96,
      receiptsPadBottom: narrow ? 64 : 96,
      receiptsGridMarginTop: 64,
      statementPadTop: mobile ? 64 : 96,
      ctaPadTop: mobile ? 64 : 96,
      ctaCardPadTop: 64,
      ctaCardPadLeft: 24,
      ctaCardGap: 32,
      footerPadTop: mobile ? 64 : 96,
      footerInnerGap: 48,
      footerColsRowGap: mobile ? 48 : 64,
      footerColsColumnGap: mobile ? 48 : 96,
      headerPadTop: 12,
      waitlistGap: 12,
      dividerHeight: 24,
    };
  };

  // PhoneDemo keeps the app's own type scale, independent of the marketing roles.
  await page.setViewportSize({ width: 1440, height: 900 });
  const demo = await readComputed({ title: '.d-title', statusTime: '.d-status__time' });
  expect(demo.title.size, 'demo title keeps app size').toBe(24);
  expect(demo.title.weight, 'demo title keeps app weight').toBe(700);
  expect(demo.statusTime.size, 'demo status bar keeps app size').toBe(17);
  expect(demo.statusTime.weight, 'demo status bar keeps app weight').toBe(650);

  for (const width of [1440, 1024, 820, 768, 767, 390, 320]) {
    await page.setViewportSize({ width, height: 900 });
    const styles = await readComputed(roleSelectors);
    for (const [name, role] of Object.entries(roles)) {
      expect(styles[name].size, `${name} size @ ${width}px`).toBe(width <= 767 ? role.mobile : role.desktop);
      expect(styles[name].weight, `${name} weight @ ${width}px`).toBe(role.weight);
      if (role.tracking !== undefined) {
        expect(styles[name].tracking, `${name} tracking @ ${width}px`).toBeCloseTo(role.tracking, 3);
      }
    }

    const boxes = await readSpacing(spacing);
    for (const [name, value] of Object.entries(expectedSpacing(width))) {
      expect(boxes[name], `${name} @ ${width}px`).toBe(value);
    }

    const { scrollWidth, innerWidth } = await page.evaluate(() => ({
      scrollWidth: document.documentElement.scrollWidth,
      innerWidth: window.innerWidth,
    }));
    expect(scrollWidth, `horizontal overflow @ ${width}px`).toBeLessThanOrEqual(innerWidth);

    // The fixed header never expands scrollWidth, so check the CTA pill stays inside the viewport.
    const cta = await page.locator('header .pill').first().boundingBox();
    expect(cta!.x, `header CTA left edge @ ${width}px`).toBeGreaterThanOrEqual(0);
    expect(cta!.x + cta!.width, `header CTA right edge @ ${width}px`).toBeLessThanOrEqual(innerWidth);
  }
});

test('FAQ and contact keep their shared layout and controls intact', async ({ page }) => {
  const errors = collectErrors(page);
  for (const [path, heading] of [['/faq', 'frequently asked questions'], ['/contact', 'get in touch']] as const) {
    await page.goto(path);
    await expect(page.getByRole('heading', { level: 1 })).toHaveText(heading);
    await expect(page.locator('header').getByRole('link', { name: 'get early access' })).toBeVisible();
    await expect(page.locator('footer').getByRole('link', { name: 'FAQ' })).toBeVisible();
    await expect(page.locator('header .pill')).toHaveCSS('font-size', '16px');
    await expect(page.locator('header .pill')).toHaveCSS('font-weight', '600');
    const { scrollWidth, innerWidth } = await page.evaluate(() => ({
      scrollWidth: document.documentElement.scrollWidth,
      innerWidth: window.innerWidth,
    }));
    expect(scrollWidth, `${path} horizontal overflow`).toBeLessThanOrEqual(innerWidth);
  }

  await page.goto('/faq');
  const firstFaq = page.locator('.faq__item').first();
  await expect(firstFaq).toHaveJSProperty('open', false);
  await firstFaq.locator('summary').click();
  await expect(firstFaq).toHaveJSProperty('open', true);
  await expect(firstFaq.locator('.faq__content')).toBeVisible();

  await page.goto('/contact');
  await expect(page.locator('.contact-page__primary .pill')).toBeVisible();
  const cards = page.locator('.contact-card__link');
  await expect(cards).toHaveCount(3);
  for (const link of await cards.all()) await expect(link).toHaveAttribute('href', /^mailto:/);
  expect(errors).toEqual([]);
});

test('root canvas matches the top of the page, so notched phones get no white band', async ({ page }) => {
  // iOS keeps a strip above the page for the status bar and fills it with the body element's
  // (and root element's) background. If that color doesn't match the top of the page, the strip reads as a white band.
  for (const [path, selector] of [['/', '.hero'], ['/joined/', '.notice']]) {
    await page.goto(path);
    const { canvas, bodyCanvas, topOfPage } = await page.evaluate((sel) => {
      const top = getComputedStyle(document.querySelector(sel)!);
      return {
        canvas: getComputedStyle(document.documentElement).backgroundColor,
        bodyCanvas: getComputedStyle(document.body).backgroundColor,
        topOfPage: top.backgroundImage.match(/rgba?\([^)]+\)/)?.[0] ?? top.backgroundColor,
      };
    }, selector);
    // Colors are compared by their channels so a different color syntax on either side can't hide a mismatch.
    expect(canvas.match(/[\d.]+/g), `${path} root canvas`).toEqual(topOfPage.match(/[\d.]+/g));
    expect(bodyCanvas.match(/[\d.]+/g), `${path} body canvas`).toEqual(topOfPage.match(/[\d.]+/g));
  }
});
