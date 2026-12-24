import type { Page } from 'playwright';
import { firstPostId, scanId, type State } from './fixtures.mts';

export const appOrigin = 'http://localhost:8081';

export const routes = {
  home: { label: 'Dashboard', path: '/(tabs)', ready: 'overall risk level' },
  name: {
    label: 'Name (after sign-up)',
    path: '/name',
    ready: 'what’s your name?',
  },
  'home-connect': {
    label: 'Dashboard (no archives)',
    path: '/(tabs)',
    ready: 'Select at least 1 social media account that you want scanned.',
  },
  archives: {
    label: 'Archive uploads',
    path: '/(tabs)/scan',
    ready: 'Your data stays private',
  },
  notifications: {
    label: 'Updates',
    path: '/notifications',
    ready: 'Choose which accounts to scan',
  },
  profile: {
    label: 'Profile',
    path: '/profile',
    ready: 'Subscription',
  },
  settings: {
    label: 'Settings',
    path: '/settings',
    ready: 'delete Ghostpost account',
  },
  review: {
    label: 'Review list',
    path: '/review',
    ready: 'review flagged content',
  },
  'review-detail': {
    label: 'Post detail',
    path: `/review/${firstPostId}`,
    ready: 'Why it’s flagged',
  },
  'onboarding-coming-up': {
    label: 'Upcoming events',
    path: '/onboarding/coming-up',
    ready: 'Job interviews',
  },
  'onboarding-concerns': {
    label: 'Concerns',
    path: '/onboarding/concerns',
    ready: 'Hate or harassment',
  },
  'onboarding-platforms': {
    label: 'Social accounts',
    path: '/onboarding/platforms',
    ready: 'LinkedIn',
  },
  'scan-progress': {
    label: 'Scan progress',
    path: `/scan?scanId=${scanId}`,
    ready: /^(connecting|scanning|flagging)\.\.\.$/,
  },
  welcome: { label: 'Welcome', path: '/welcome', ready: 'get started' },
  login: { label: 'Login', path: '/login', ready: 'send code' },
  'login-code': {
    label: 'Login code',
    path: '/login/code',
    ready: 'check your email',
  },
} as const;

export type ScreenId = keyof typeof routes;

export function screenUrl(screen: ScreenId, state: State, origin = appOrigin) {
  const url = new URL(routes[screen].path, origin);
  url.searchParams.set('screen', screen);
  url.searchParams.set('data', state);

  return url;
}

export async function settleImages(page: Page) {
  await page.waitForFunction(
    () =>
      Array.from(document.images).every((image) => {
        const bounds = image.getBoundingClientRect();

        const inView =
          bounds.width > 0 &&
          bounds.height > 0 &&
          bounds.bottom > 0 &&
          bounds.top < innerHeight &&
          bounds.right > 0 &&
          bounds.left < innerWidth;

        return !inView || (image.complete && image.naturalWidth > 0);
      }),
    undefined,
    { timeout: 5000 },
  );
}

export async function openScreen(
  page: Page,
  screen: ScreenId,
  state: State,
  loginEmail: string,
  origin = appOrigin,
) {
  const url = screenUrl(screen, state, origin);

  if (screen === 'login-code') url.pathname = '/login';
  await page.goto(url.href, { waitUntil: 'domcontentloaded' });

  if (screen === 'login' || screen === 'login-code') {
    await page.getByRole('textbox', { name: 'Email address' }).fill(loginEmail);

    if (screen === 'login-code')
      await page.getByRole('button', { name: 'send code' }).click();
  }

  const ready =
    screen === 'review-detail' && state === 'empty'
      ? 'Post not found.'
      : routes[screen].ready;

  const anchor = page.getByText(ready, { exact: true }).first();
  await anchor.waitFor({ state: 'visible', timeout: 12_000 });
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  await settleImages(page);
}
