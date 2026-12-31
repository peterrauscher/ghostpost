import type { Locator, Page } from 'playwright';
import { firstPostId, type State } from './fixtures.mts';
import type { ScreenId } from './screens.mts';
import type { StressFailures } from './session.mts';

export type Mark = (
  phase: string,
  probes?: Record<string, Locator>,
) => Promise<void>;

export interface Flow {
  name: string;
  screen: ScreenId;
  state?: State;
  failures?: StressFailures;
  afterSignIn?: 'onboarding-coming-up';
  steps: (page: Page, mark: Mark) => Promise<void>;
}

function button(page: Page, name: string | RegExp) {
  return page.getByRole('button', { name, exact: true });
}

function text(page: Page, value: string | RegExp) {
  return page.getByText(value, { exact: true }).first();
}

function visible(locator: Locator) {
  return locator.waitFor({ state: 'visible', timeout: 16_000 });
}

async function chooseZip(page: Page, control: Locator) {
  const [picker] = await Promise.all([
    page.waitForEvent('filechooser'),
    control.click(),
  ]);

  await picker.setFiles({
    name: 'stress-layout.zip',
    mimeType: 'application/zip',
    buffer: Buffer.from(`504b0506${'00'.repeat(18)}`, 'hex'),
  });
}

export const flows: Flow[] = [
  {
    name: 'welcome-carousel',
    screen: 'welcome',
    async steps(page, mark) {
      const start = button(page, 'get started');
      const second = text(page, 'upload your archives,');
      const third = text(page, 'flagged posts');
      await mark('welcome-first-slide', { start });
      await second.scrollIntoViewIfNeeded();
      await page.waitForTimeout(400);
      await mark('welcome-second-slide', { start, second });
      await third.scrollIntoViewIfNeeded();
      await page.waitForTimeout(400);
      await mark('welcome-third-slide', { start, third });
      await start.click();
      await visible(button(page, 'send code'));
    },
  },
  {
    name: 'sign-in-and-resend',
    screen: 'welcome',
    afterSignIn: 'onboarding-coming-up',
    failures: {
      'POST /v1/auth/send-code': {
        detail: 'Could not send a code right now. Please try again.',
      },
      'POST /v1/auth/verify-code': {
        detail: 'That code is not valid. Check the six digits and try again.',
      },
    },
    async steps(page, mark) {
      const intro = button(page, 'get started');

      const loginLink = page.getByRole('link', {
        name: /already have an account/,
      });

      const heading = text(page, 'check your email');
      const email = page.getByRole('textbox', { name: 'Email address' });
      const send = button(page, 'send code');
      const code = page.getByRole('textbox', { name: 'Sign-in code' });
      const verify = button(page, 'verify and continue');
      const resend = button(page, 'resend code');
      await mark('welcome-hover', { intro, loginLink });
      await loginLink.hover();
      await intro.hover();
      await intro.click();
      await email.fill('not-an-email');
      await mark('invalid-email-format', { email, send });
      await email.fill('stress@example.test');
      await mark('send-error-pending', { email, send });
      await send.click();
      await visible(
        text(page, 'Could not send a code right now. Please try again.'),
      );
      await mark('send-error-visible', { email, send });
      await send.click();
      await visible(heading);
      await code.fill('123456');
      await mark('verify-error-pending', { heading, code, verify });
      await verify.click();
      await visible(
        text(
          page,
          'That code is not valid. Check the six digits and try again.',
        ),
      );
      await mark('verify-error-visible', { heading, code, verify });
      await code.fill('123456');

      const tenSeconds = text(page, /^(?:resend code in )?10s$/);
      await tenSeconds.waitFor({ timeout: 30_000 });
      await mark('timer-two-digits', {
        heading,
        code,
        verify,
        timer: tenSeconds,
      });

      const nineSeconds = text(page, /^(?:resend code in )?0?9s$/);
      await visible(nineSeconds);
      await mark('timer-one-digit', {
        heading,
        code,
        verify,
        timer: nineSeconds,
      });
      await mark('timer-expiring');
      await visible(resend);
      await mark('timer-expired', { heading, code, verify, resend });
      await resend.click();
      await visible(text(page, /^(?:resend code in )?\d+s$/));
      await mark('timer-restarted', { heading, code, verify });
      await code.fill('123456');
      await verify.click();
      await visible(text(page, 'Job interviews'));
      await mark('signed-in-onboarding');
    },
  },
  {
    name: 'onboarding-save-and-retry',
    screen: 'onboarding-coming-up',
    state: 'empty',
    failures: {
      'PUT /v1/me/onboarding': {
        detail: 'Your choices could not be saved right now. Please try again.',
      },
    },
    async steps(page, mark) {
      const next = button(page, 'continue');
      await page.getByRole('checkbox', { name: 'Job interviews' }).click();
      await mark('step-one-saving', { next });
      await next.click();
      await visible(
        text(
          page,
          'Your choices could not be saved right now. Please try again.',
        ),
      );
      await mark('step-one-error', { next });
      await next.click();
      await page.getByRole('checkbox', { name: 'Hate or harassment' }).click();
      await mark('step-two-saving', { next });
      await next.click();
      await page.getByRole('checkbox', { name: 'Reddit', exact: true }).click();
      const consent = page.getByRole('checkbox').last();
      await consent.click();
      await mark('step-three-saving', { next });
      await next.click();
      await visible(text(page, 'Your data stays private'));
      await mark('onboarding-finished');
    },
  },
  {
    name: 'dashboard-tabs-and-links',
    screen: 'home',
    state: 'worst',
    async steps(page, mark) {
      const tab = (name: string) =>
        page.getByRole('tab', { name, exact: true });

      await mark('tab-hover', {
        home: tab('home'),
        scan: tab('scan'),
        profile: tab('profile'),
      });

      for (const label of ['home', 'scan', 'profile']) await tab(label).hover();
      await mark('tab-switch');
      await tab('scan').click();
      await visible(text(page, 'Your data stays private'));
      await tab('home').click();
      await button(page, 'Open profile').click();
      await visible(button(page, 'Sign out'));
      await tab('home').click();
      const review = button(page, 'Review posts');
      await review.hover();
      await mark('dashboard-review-link', { review });
      await review.click();
      await visible(text(page, 'review flagged content'));
      await visible(button(page, 'Review first post'));
    },
  },
  {
    name: 'profile-confirmations',
    screen: 'profile',
    async steps(page, mark) {
      const logout = button(page, 'Sign out');

      await mark('logout-dialog', { logout });
      page.once('dialog', async (dialog) => dialog.dismiss());
      await logout.click();
      await mark('logout-cancelled', { logout });

      await button(page, 'Settings').click();
      const remove = button(page, 'delete Ghostpost account');
      await visible(remove);
      await mark('delete-dialog', { remove });
      page.once('dialog', async (dialog) => dialog.dismiss());
      await remove.click();
      await mark('delete-cancelled', { remove });
    },
  },
  {
    name: 'upload-error-and-retry',
    screen: 'archives',
    state: 'empty',
    failures: {
      'POST /v1/archive-imports': {
        detail:
          'The private upload could not start. Choose your ZIP to try again.',
      },
    },
    async steps(page, mark) {
      const choose = button(page, 'Choose X (Twitter) ZIP export');
      const addNewer = button(page, 'Add newer X (Twitter) ZIP export');
      await visible(choose);
      await mark('upload-before', { choose });
      await chooseZip(page, choose);
      await visible(
        text(
          page,
          'The private upload could not start. Choose your ZIP to try again.',
        ),
      );
      await mark('upload-error', { choose });
      await chooseZip(page, choose);
      await visible(text(page, 'Uploading directly to private storage…'));
      await mark('uploading', { choose });
      await visible(text(page, 'Verifying and processing archive…'));
      await mark('verifying-upload', { choose });
      await visible(addNewer);
      await mark('upload-ready', { addNewer });
    },
  },
  {
    name: 'archive-processing-and-rejected',
    screen: 'archives',
    state: 'worst',
    async steps(page, mark) {
      await visible(text(page, 'Processing'));
      await visible(text(page, 'Upload failed'));
      const retry = button(page, 'Choose Reddit ZIP export');
      await retry.hover();
      await mark('processing-and-rejected', {
        retry,
        processing: button(page, 'Choose X (Twitter) ZIP export'),
      });
      await chooseZip(page, retry);
      await visible(button(page, 'Add newer Reddit ZIP export'));
    },
  },
  {
    name: 'scan-start-to-results',
    screen: 'archives',
    async steps(page, mark) {
      const start = button(page, 'Start private scan');
      await mark('start-scan', { start });
      await start.click();
      await visible(page.getByRole('progressbar', { name: 'Scan progress' }));
      await mark('scan-progress');
      await visible(text(page, 'overall risk level'));
      await mark('scan-results');
    },
  },
  {
    name: 'review-filter-and-pagination',
    screen: 'review',
    state: 'huge',
    failures: {
      'GET /v1/flags?cursor': {
        detail: 'The next page could not load. Please try again.',
        attempts: 2,
      },
    },
    async steps(page, mark) {
      const all = button(page, /^all\b/i);
      const low = button(page, /^(?:● )?low\b/i);
      const next = button(page, 'Review first post');
      const load = button(page, 'Load more posts');
      const retry = button(page, 'Retry loading more').or(load);
      await visible(
        page.getByRole('button', {
          name: 'Review first post',
          disabled: false,
        }),
      );
      await all.hover();
      await low.hover();
      await mark('filter-hover', { all, low, next });
      await low.click();
      await mark('filter-pending', { all, low, next });
      await page.waitForTimeout(1850);
      await all.click();
      await page.waitForTimeout(1700);
      const center = await next.boundingBox();

      if (!center) throw new Error('Review footer is not visible');
      await page.mouse.move(center.x + center.width / 2, center.y - 220);
      await mark('scroll-to-pagination');

      await page.mouse.wheel(0, 20_000);
      await page.waitForTimeout(450);

      await load.scrollIntoViewIfNeeded();
      await mark('load-more-before', { load, next });
      await load.click();
      await visible(text(page, 'Could not load more posts.'));
      await mark('load-more-error', { retry, next });
      await retry.click();
      await visible(
        page.getByRole('button', { name: 'Load more posts', disabled: false }),
      );
      await mark('load-more-after', { next });
      await next.click();
      await visible(text(page, 'Why it’s flagged'));
    },
  },
  {
    name: 'review-action-error-and-retry',
    screen: 'review-detail',
    failures: {
      [`POST /v1/flags/${firstPostId}/review-actions`]: {
        detail: 'Could not update this post. Try again.',
      },
    },
    async steps(page, mark) {
      const resolve = button(page, 'Mark as resolved');
      await mark('resolve-before', { resolve });
      await resolve.click();
      await visible(text(page, 'Could not update this post. Try again.'));
      await mark('resolve-error', { resolve });
      await resolve.click();
      await visible(text(page, 'review flagged content'));
      await mark('resolved-list');
    },
  },
];
