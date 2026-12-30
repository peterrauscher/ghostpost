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
 * - Hero fold: the waitlist action pushed below the first screen, the scan screen pushed below it on desktops
 *   and tablets (phones show copy first), or the demo clipped or squeezed beside the copy.
 * - Mobile: horizontal overflow, the phone not fitting the viewport, or a white band above the page on
 *   notched phones.
 * - Signup/demo layout: icons behind the form in any state, described errors missing, demo rows
 *   spilling out of their card.
 * - Narrow layouts: header or signup controls being clipped by containers that hide their own overflow.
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

test('feature and privacy artwork stays inside its frame on phones', async ({ page }) => {
  test.skip(test.info().project.name !== 'desktop', 'widths are set explicitly in this test');
  await page.emulateMedia({ reducedMotion: 'reduce' });
  for (const width of [320, 360, 390, 430]) {
    await page.setViewportSize({ width, height: 900 });
    await page.goto('/');
    const frames = [
      ['#how article:nth-of-type(1) .feature__media', '.art__file'],
      ['#how article:nth-of-type(2) .feature__media', '.art__why'],
      ['#how article:nth-of-type(3) .feature__media', '.art__action:last-of-type'],
      ['#privacy .privacy-band__media', '.art__ghost'],
      ['#privacy .privacy-band__media', '.art__pills'],
    ] as const;
    for (const [frame, inner] of frames) {
      const result = await page.locator(frame).evaluate((el, selector) => {
        const f = el.getBoundingClientRect();
        const i = el.querySelector(selector)!.getBoundingClientRect();
        return { top: i.top - f.top, bottom: i.bottom - f.bottom, left: i.left - f.left, right: i.right - f.right };
      }, inner);
      expect(result.top, `${width}px ${frame} ${inner} top`).toBeGreaterThanOrEqual(-1);
      expect(result.bottom, `${width}px ${frame} ${inner} bottom`).toBeLessThanOrEqual(1);
      expect(result.left, `${width}px ${frame} ${inner} left`).toBeGreaterThanOrEqual(-1);
      expect(result.right, `${width}px ${frame} ${inner} right`).toBeLessThanOrEqual(1);
    }
  }
});

test('content and artwork stay visible when landing scripts fail to load', async ({ page }) => {
  await page.route('**/_astro/*.js', (route) => route.abort());
  await page.goto('/');
  const headings = page.locator('#how').getByRole('heading', { level: 2 });
  expect(await headings.count()).toBeGreaterThan(0);
  for (const heading of await headings.all()) await expect(heading).toBeVisible();
  const media = page.locator('#how .feature__media');
  expect(await media.count()).toBeGreaterThan(0);
  for (const item of await media.all()) await expect(item).toBeVisible();
  await expect(page.locator('#privacy')).toBeVisible();
  await expect(page.locator('#privacy h2')).toBeVisible();
  await expect(page.locator('#privacy .art__note')).toBeVisible();
  await expect(page.locator('#receipts h2')).toBeVisible();
  await expect(page.locator('#receipts a[target="_blank"]')).toBeVisible();
  await expect(page.locator('#join form')).toBeVisible();
});

test('survey source link opens the cited CareerBuilder release safely', async ({ page, context }) => {
  await context.route('https://www.prnewswire.com/**', (route) =>
    route.fulfill({ status: 200, contentType: 'text/html', body: '<title>CareerBuilder survey</title>' }),
  );
  await page.goto('/');
  const source = page.locator('#receipts a[href^="https://www.prnewswire.com/"]');
  await expect(source).toBeVisible();
  const href = await source.getAttribute('href');
  expect(href).toContain('careerbuilder-survey');
  const popupPromise = page.waitForEvent('popup');
  await source.click();
  const popup = await popupPromise;
  await popup.waitForLoadState('domcontentloaded');
  expect(popup.url()).toBe(href);
  expect(await popup.evaluate(() => window.opener)).toBeNull();
  await popup.close();
});

test('mobile navigation, skip link, and focus clearance', async ({ page }) => {
  test.skip(test.info().project.name !== 'desktop', 'widths are set explicitly in this test');
  await page.emulateMedia({ reducedMotion: 'reduce' });

  for (const width of [390, 768, 860]) {
    await page.setViewportSize({ width, height: 900 });
    await page.goto('/');
    const toggle = page.locator('[data-menu-toggle]');
    await expect(toggle, `${width}px menu button`).toBeVisible();
    await expect(toggle).toHaveAccessibleName(/open menu/i);
    await expect(toggle).toHaveAttribute('aria-expanded', 'false');
    await toggle.focus();
    await page.keyboard.press('Enter');
    await expect(toggle).toHaveAttribute('aria-expanded', 'true');
    await expect(toggle).toHaveAccessibleName(/close menu/i);
    const navLinks = page.locator('#primary-nav a');
    await expect(navLinks.first()).toBeFocused();
    for (const link of await navLinks.all()) await expect(link).toBeVisible();
    await page.keyboard.press('Tab');
    await expect(navLinks.nth(1)).toBeFocused();
    await page.keyboard.press('Escape');
    await expect(toggle).toHaveAttribute('aria-expanded', 'false');
    await expect(toggle).toHaveAccessibleName(/open menu/i);
    await expect(toggle).toBeFocused();
    await expect(navLinks.first()).toBeHidden();
  }

  await page.setViewportSize({ width: 390, height: 900 });
  await page.goto('/faq');
  const mobileToggle = page.locator('[data-menu-toggle]');
  await mobileToggle.click();
  await page.locator('#primary-nav a[href="/#privacy"]').click();
  await expect(page).toHaveURL(/\/#privacy$/);
  await expect(mobileToggle).toHaveAttribute('aria-expanded', 'false');
  const heading = (await page.locator('#privacy h2').boundingBox())!;
  const header = (await page.locator('.header__bar').boundingBox())!;
  expect(heading.y, 'privacy heading under fixed header').toBeGreaterThanOrEqual(header.y + header.height);

  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto('/');
  await expect(page.locator('#primary-nav a').first()).toBeVisible();
  await expect(page.locator('[data-menu-toggle]')).toBeHidden();

  await page.goto('/');
  await page.keyboard.press('Tab');
  const skip = page.getByRole('link', { name: 'Skip to content' });
  await expect(skip).toBeFocused();
  await expect(skip).toBeVisible();
  await page.keyboard.press('Enter');
  await expect(page.locator('#main-content')).toBeFocused();

  for (const id of ['how', 'privacy', 'receipts']) {
    await page.goto('/faq');
    await page.goto(`/#${id}`);
    const box = (await page.locator(`#${id} h2`).first().boundingBox())!;
    const bar = (await page.locator('.header__bar').boundingBox())!;
    expect(box.y, `${id} heading under fixed header`).toBeGreaterThanOrEqual(bar.y + bar.height);
  }
});

test('demo autoplay can be paused and resumed from the keyboard', async ({ page }) => {
  await page.clock.install();
  await page.goto('/');
  const demo = page.locator('[data-demo]');
  const screen = demo.locator('.d-screen');
  const pause = demo.locator('[data-demo-pause]');
  await demo.scrollIntoViewIfNeeded();
  await page.clock.pauseAt((await page.evaluate(() => Date.now())) + 1000);
  await page.waitForTimeout(50);
  await page.clock.runFor(1000);
  await expect(screen).toHaveAttribute('data-view', 'scan');
  await expect(pause).toBeVisible();
  await expect(pause).toHaveAccessibleName(/pause demo/i);

  await page.locator('#waitlist-hero').focus();
  await page.keyboard.press('Tab');
  await page.keyboard.press('Tab');
  await expect(pause).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(pause).toHaveAccessibleName(/resume demo/i);
  const message = await demo.locator('[data-field="scan-message"]').textContent();
  await page.clock.runFor(5000);
  await expect(screen).toHaveAttribute('data-view', 'scan');
  await expect(demo.locator('[data-field="scan-message"]')).toHaveText(message ?? '');

  await page.keyboard.press('Enter');
  await expect(pause).toHaveAccessibleName(/pause demo/i);
  await page.clock.runFor(4000);
  await expect(screen).toHaveAttribute('data-view', 'home');

  await page.locator('#waitlist-hero').focus();
  await page.keyboard.press('Tab');
  await page.keyboard.press('Tab');
  await expect(pause).toBeFocused();
  await page.keyboard.press('Tab');
  const bannerButton = demo.locator('.d-banner__btn');
  await expect(bannerButton).toBeFocused();
  await expect(demo).toHaveAttribute('data-mode', 'manual');
  await expect(pause).toBeHidden();
  await page.clock.runFor(5000);
  await expect(screen).toHaveAttribute('data-view', 'home');
  await expect(bannerButton).toBeFocused();
  await demo.locator('.d-row__btn').first().click();
  await expect(screen).toHaveAttribute('data-view', 'detail');
});

test('reduced motion shows a static review state and follows preference changes', async ({ page }) => {
  await page.clock.install();
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await page.goto('/');
  const demo = page.locator('[data-demo]');
  const screen = demo.locator('.d-screen');
  const pause = demo.locator('[data-demo-pause]');
  await demo.scrollIntoViewIfNeeded();
  await page.clock.pauseAt((await page.evaluate(() => Date.now())) + 1000);
  await page.clock.runFor(5000);
  await expect(screen).toHaveAttribute('data-view', 'home');
  await expect(pause).toBeHidden();
  expect(await demo.locator('.d-row').count()).toBeGreaterThan(0);
  await expect(demo.locator('[data-field="count"]')).not.toHaveText('');

  await demo.locator('.d-row__btn').first().click();
  await expect(demo).toHaveAttribute('data-mode', 'manual');
  await expect(screen).toHaveAttribute('data-view', 'detail');
  await expect(demo.locator('[data-field="d-quote"]')).toHaveText(/\S/);
  await page.clock.runFor(5000);
  await expect(screen).toHaveAttribute('data-view', 'detail');
  await demo.locator('[data-action="back"]').click();
  await expect(screen).toHaveAttribute('data-view', 'home');

  await page.emulateMedia({ reducedMotion: 'no-preference' });
  await page.clock.runFor(5000);
  await expect(screen).toHaveAttribute('data-view', 'home');
  await expect(demo).toHaveAttribute('data-mode', 'manual');

  await page.clock.resume();
  await page.goto('/');
  await demo.scrollIntoViewIfNeeded();
  await page.clock.pauseAt((await page.evaluate(() => Date.now())) + 1000);
  await page.waitForTimeout(50);
  await page.clock.runFor(500);
  await expect(screen).toHaveAttribute('data-view', 'scan');
  await expect(pause).toBeVisible();
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await expect(screen).toHaveAttribute('data-view', 'home');
  await expect(pause).toBeHidden();
  await page.clock.runFor(5000);
  await expect(screen).toHaveAttribute('data-view', 'home');
  await page.emulateMedia({ reducedMotion: 'no-preference' });
  await expect(screen).toHaveAttribute('data-view', 'scan');
  await expect(pause).toBeVisible();
});

test('page renders, CTAs lead to the waitlist, demo autoplays scan → review → clean up', async ({ page }) => {
  const errors = collectErrors(page);
  await page.goto('/');

  await expect(page.getByRole('heading', { level: 1 })).toHaveText(/find the posts that could\s*hold you back\./);
  await page.screenshot({ path: artifact('hero') });
  const ctas = page.locator('a[href$="#join"]');
  expect(await ctas.count()).toBeGreaterThanOrEqual(2);
  for (const text of await ctas.allInnerTexts()) {
    expect(text.trim().toLowerCase()).toBe('join the waitlist');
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
  await expect(demo.locator('[data-field="d-platform"]')).toHaveText(/^(X|Reddit)$/);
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

  // Document position, not viewport: Playwright may scroll while it waits out the form's error wiggle.
  const headlineTop = () =>
    page.getByRole('heading', { level: 1 }).evaluate((el) => el.getBoundingClientRect().top + window.scrollY);
  const topBeforeJoining = await headlineTop();
  await hero.getByRole('textbox', { name: 'Email or phone number' }).fill(email);
  await hero.getByRole('button', { name: 'join the waitlist' }).click();
  await expect(heroStatus).toHaveText('you’re on the list 👻 we’ll email you.');
  expect(await headlineTop(), 'success state does not shift the headline').toBeCloseTo(topBeforeJoining, 0);
  await page.screenshot({ path: artifact('waitlist-hero-joined') });

  // The header CTA jumps to the closing form.
  await page.locator('header').getByRole('link', { name: 'join the waitlist' }).click();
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

  test('walkthrough, privacy, survey, and mobile navigation render without JavaScript', async ({ page }) => {
    await page.goto('/');
    const howHeadings = page.locator('#how').getByRole('heading', { level: 2 });
    expect(await howHeadings.count()).toBeGreaterThan(0);
    for (const heading of await howHeadings.all()) await expect(heading).toBeVisible();
    for (const media of await page.locator('#how .feature__media').all()) await expect(media).toBeVisible();
    await expect(page.locator('#privacy h2')).toBeVisible();
    await expect(page.locator('#privacy .art__note')).toBeVisible();
    await expect(page.locator('#receipts h2')).toBeVisible();
    await expect(page.locator('#receipts a[target="_blank"]')).toBeVisible();
    await expect(page.locator('#join form')).toBeVisible();
    const navLinks = page.locator('#primary-nav a');
    expect(await navLinks.count()).toBeGreaterThan(0);
    for (const link of await navLinks.all()) await expect(link).toBeVisible();
  });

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

test('signup: icons stay clear, forms hold layout, and every state is announced', async ({ page }) => {
  test.skip(test.info().project.name !== 'desktop', 'widths are set explicitly in this test');
  await page.emulateMedia({ reducedMotion: 'reduce' });
  const invalid = 'that doesn’t look like an email or phone number.';
  const rateLimitError = 'too many tries. give it a minute and try again.';
  let offline = false;
  let rateLimited = false;
  let release = () => {};
  await page.route('**/api/waitlist', async (route) => {
    if (offline) return route.abort();
    if (rateLimited) return route.fulfill({ status: 429, json: { ok: false, error: rateLimitError } });
    await new Promise<void>((resolve) => { release = resolve; });
    await route.fulfill({ json: { ok: true } });
  });

  for (const width of [320, 390, 481, 768, 1440]) {
    await page.setViewportSize({ width, height: 900 });
    await page.goto('/');
    await page.evaluate(async () => { await document.fonts.ready; });
    for (const source of ['hero', 'cta']) {
      const form = page.locator(`form[data-waitlist]:has(#waitlist-${source})`);
      const input = form.getByRole('textbox', { name: 'email or phone number' });
      const status = form.getByRole('status');
      const submit = async (contact: string) => {
        await input.fill(contact);
        await form.getByRole('button', { name: 'join the waitlist' }).click();
        await page.mouse.move(0, 0);
      };
      const measure = () => form.evaluate((el, formSource) => {
        const rect = (target: Element) => target.getBoundingClientRect();
        const docTop = (target: Element | null) => (target ? rect(target).top + window.scrollY : null);
        const overlap = (a: Element, b: Element) =>
          rect(a).left < rect(b).right && rect(a).right > rect(b).left && rect(a).top < rect(b).bottom && rect(a).bottom > rect(b).top;
        const isVisible = (target: Element) => {
          const style = getComputedStyle(target);
          return style.display !== 'none' && style.visibility !== 'hidden' && target.getClientRects().length > 0;
        };
        const formRect = rect(el);
        const fine = el.querySelector('.wl__fine')!;
        const field = el.querySelector('.wl__field')!;
        const status = el.querySelector('.wl__status')!;
        const submitButton = el.querySelector('.wl__submit')!;
        const controls = [...el.querySelectorAll('.wl__name, .wl__field, .wl__fine, .wl__status')].filter(isVisible);
        const tiles = [...document.querySelectorAll('.cta__tile')].filter((tile) => tile.getClientRects().length > 0);
        const scope = el.closest<HTMLElement>(formSource === 'hero' ? '.hero' : '.cta')!;
        const next = formSource === 'hero' ? document.querySelector('.hero__stage') : document.querySelector('footer');
        return {
          visibleTiles: tiles.length,
          tileOverlaps: tiles.filter((tile) => overlap(tile, el)).length,
          consentOverlaps: [field, status].filter(isVisible).filter((block) => overlap(block, fine)).length,
          clipped: controls.some((control) => {
            const box = rect(control);
            return box.left < formRect.left - 1 || box.right > formRect.right + 1;
          }) || formRect.left < -1 || formRect.right > document.documentElement.clientWidth + 1,
          heading: docTop(scope.querySelector('h1, h2')),
          next: docTop(next),
          consent: docTop(fine),
          submit: isVisible(submitButton) ? docTop(submitButton) : null,
        };
      }, source);
      const idle = await measure();
      const expectLayout = async (state: string) => {
        const now = await measure();
        const at = `${source} ${state} @ ${width}px`;
        expect(now.visibleTiles, `${at}: visible tiles`).toBeGreaterThan(0);
        expect(now.tileOverlaps, `${at}: icons over the form`).toBe(0);
        expect(now.consentOverlaps, `${at}: consent overlaps field or status`).toBe(0);
        expect(now.clipped, `${at}: form clipped horizontally`).toBe(false);
        for (const key of ['heading', 'next', 'consent'] as const) {
          expect(now[key], `${at}: ${key} missing`).not.toBeNull();
          expect(idle[key], `${at}: idle ${key} missing`).not.toBeNull();
          expect(Math.abs(now[key]! - idle[key]!), `${at}: ${key} moved`).toBeLessThanOrEqual(1);
        }
        if (state === 'done') {
          expect(now.submit, `${at}: submit should be hidden`).toBeNull();
        } else {
          expect(now.submit, `${at}: submit missing`).not.toBeNull();
          expect(idle.submit, `${at}: idle submit missing`).not.toBeNull();
          expect(Math.abs(now.submit! - idle.submit!), `${at}: submit moved`).toBeLessThanOrEqual(1);
        }
      };

      await expectLayout('idle');

      await submit('not a contact');
      await expect(input).toHaveAccessibleDescription(invalid);
      await expectLayout('invalid');

      offline = true;
      await submit('offline@example.com');
      await expect(form).toHaveAttribute('data-state', 'error');
      await expect(status).toHaveText(/\S/);
      await expect(status).toBeVisible();
      await expectLayout('network error');
      offline = false;

      rateLimited = true;
      await submit('limited@example.com');
      await expect(form).toHaveAttribute('data-state', 'error');
      await expect(status).toHaveText(rateLimitError);
      await expect(status).toBeVisible();
      await expectLayout('429 error');
      rateLimited = false;

      await submit('pending@example.com');
      await expect(form).toHaveAttribute('data-state', 'sending');
      await expect(status).toHaveText(/\S/);
      await expectLayout('sending');

      await expect.poll(() => { release(); return form.getAttribute('data-state'); }).toBe('done');
      await expect(status).toHaveText(/\S/);
      await expect(form.getByRole('textbox')).toHaveCount(0);
      await expect(form.getByRole('button')).toHaveCount(0);
      await expectLayout('done');
    }
  }
});

test('demo: long previews truncate inside the card and open to the full quote', async ({ page }) => {
  test.skip(test.info().project.name !== 'desktop', 'widths are set explicitly in this test');
  await page.goto('/');
  const demo = page.locator('[data-demo]');
  const screen = demo.locator('.d-screen');
  await screen.click({ position: { x: 40, y: 400 } });
  await expect(screen).toHaveAttribute('data-view', 'home', { timeout: 10_000 });

  for (const width of [320, 360, 390, 768, 1440]) {
    await page.setViewportSize({ width, height: 900 });
    const { card, rows } = await demo.evaluate((root) => {
      return {
        card: root.querySelector('.d-flagged')!.getBoundingClientRect().right,
        rows: [...root.querySelectorAll('.d-row')].map((row) => {
          const quote = row.querySelector('.d-row__quote')!;
          return {
            chevron: row.querySelector('.d-chev')!.getBoundingClientRect().right,
            truncated: quote.scrollWidth > quote.clientWidth,
          };
        }),
      };
    });
    expect(rows).toHaveLength(4);
    for (const row of rows) expect(row.chevron, `chevron inside the card @ ${width}px`).toBeLessThan(card);
    expect(rows[0].truncated, `long preview truncates @ ${width}px`).toBe(true);

    await demo.locator('.d-row__btn[data-id="p1"]').click();
    await expect(screen).toHaveAttribute('data-view', 'detail');
    const quote = demo.locator('[data-field="d-quote"]');
    await expect(quote).toHaveText('still recovering from saturday 🍻🍻 never drinking again (lie)');
    // Content that is too tall pushes the bottom bar out of the phone, where it is clipped without scroll overflow.
    for (const bar of ['.d-tabs', '.d-footer']) {
      const clipped = await demo.locator(bar).evaluate((el) => el.getBoundingClientRect().bottom - el.closest('.d-screen')!.getBoundingClientRect().bottom);
      expect(clipped, `${bar} pushed out of the phone @ ${width}px`).toBeLessThanOrEqual(0.5);
    }
    await demo.locator('[data-action="back"]').click();
    await expect(screen).toHaveAttribute('data-view', 'home');
  }
});

test('header and signup controls stay inside their containers at narrow widths', async ({ page }) => {
  test.skip(test.info().project.name !== 'desktop', 'widths are set explicitly in this test');
  await page.goto('/');

  for (const width of [320, 360, 390]) {
    await page.setViewportSize({ width, height: 900 });
    const { scrollWidth, innerWidth } = await page.evaluate(() => ({
      scrollWidth: document.documentElement.scrollWidth,
      innerWidth: window.innerWidth,
    }));
    expect(scrollWidth, `horizontal overflow @ ${width}px`).toBeLessThanOrEqual(innerWidth);

    // The fixed header and the clipped CTA card do not expand scrollWidth, so compare their contents with their containers.
    const bar = (await page.locator('.header__bar').boundingBox())!;
    const pill = (await page.locator('header .pill').boundingBox())!;
    expect(pill.x, `header CTA left edge @ ${width}px`).toBeGreaterThanOrEqual(bar.x);
    expect(pill.x + pill.width, `header CTA right edge @ ${width}px`).toBeLessThanOrEqual(bar.x + bar.width);

    const card = (await page.locator('.cta__card').boundingBox())!;
    for (const selector of ['.cta__title', '#join .wl__input', '#join .wl__submit']) {
      const box = (await page.locator(selector).boundingBox())!;
      expect(box.x, `${selector} left edge @ ${width}px`).toBeGreaterThanOrEqual(card.x);
      expect(box.x + box.width, `${selector} right edge @ ${width}px`).toBeLessThanOrEqual(card.x + card.width);
    }
  }
});

test('FAQ and contact keep their shared layout and controls intact', async ({ page }) => {
  const errors = collectErrors(page);
  const viewport = page.viewportSize()!;
  for (const [path, heading] of [['/faq', 'frequently asked questions'], ['/contact', 'get in touch']] as const) {
    await page.goto(path);
    await expect(page.getByRole('heading', { level: 1 })).toHaveText(heading);
    await expect(page.locator('header').getByRole('link', { name: 'join the waitlist' })).toBeVisible();
    await expect(page.locator('footer').getByRole('link', { name: 'FAQ' })).toBeVisible();
    for (const width of [320, viewport.width]) {
      await page.setViewportSize({ width, height: viewport.height });
      const scrollWidth = await page.evaluate(() => document.documentElement.scrollWidth);
      expect(scrollWidth, `${path} horizontal overflow @ ${width}px`).toBeLessThanOrEqual(width);
    }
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

test('hero fits the waitlist action, and the scan screen from tablets up, before scrolling', async ({ page }) => {
  const layouts =
    test.info().project.name === 'desktop'
      ? [
          { width: 1440, height: 900, split: true, scan: true },
          { width: 1024, height: 768, split: true, scan: true },
          { width: 820, height: 1180, split: false, scan: true },
          { width: 768, height: 1024, split: false, scan: true },
        ]
      : [{ width: 390, height: 844, split: false, scan: false }];

  for (const { width, height, split, scan } of layouts) {
    const size = `${width}x${height}`;
    await page.setViewportSize({ width, height });
    await page.goto('/');
    await expect(page.locator('.hero').getByRole('button', { name: 'join the waitlist' }), size).toBeInViewport({ ratio: 1 });

    const demo = page.locator('[data-demo]');
    await expect(demo.locator('.d-screen'), size).toHaveAttribute('data-view', 'scan');
    if (scan) await expect(demo.locator('[data-field="scan-message"]'), size).toBeInViewport({ ratio: 1 });
    await page.screenshot({ path: artifact(`hero-${size}`) });

    const form = (await page.locator('.hero form').boundingBox())!;
    const phone = (await demo.locator('.d-phone').boundingBox())!;
    expect(phone.x + phone.width, `${size}: phone is not clipped`).toBeLessThanOrEqual(width);
    if (split) expect(form.x + form.width, `${size}: phone sits beside the form`).toBeLessThanOrEqual(phone.x);
    else expect(form.y + form.height, `${size}: phone stacks below the form`).toBeLessThanOrEqual(phone.y);
  }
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
