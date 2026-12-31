import type { Page } from 'playwright';
import { z } from 'zod';
import {
  makeData,
  pageSize,
  scan,
  scanId,
  states,
  type State,
} from './fixtures.mts';
import { appOrigin, routes } from './screens.mts';
import type {
  ArchiveImport,
  ArchiveImportList,
  CoverageResponse,
  Entitlement,
  PlatformCatalog,
  ReserveArchiveResponse,
  SendCodeResponse,
} from '../../src/services/api/types.ts';
import { isArchiveProcessing } from '../../src/services/api/types.ts';
import type {
  DashboardData,
  FlaggedPost,
  ReviewListData,
  ScanStatus,
  UserProfile,
} from '../../src/domain/types.ts';
import type { OnboardingState } from '../../src/domain/onboarding.ts';

type StressResponse =
  | DashboardData
  | FlaggedPost
  | ReviewListData
  | ScanStatus
  | OnboardingState
  | ArchiveImport
  | ArchiveImportList
  | CoverageResponse
  | Entitlement
  | PlatformCatalog
  | ReserveArchiveResponse
  | SendCodeResponse
  | { user: UserProfile }
  | { token: string };

export const apiOrigin = 'http://localhost:8080';

const answers = z.object({
  status: z.enum(['in_progress', 'completed']),
  currentStep: z.number().int().min(1).max(3),
  revision: z.number().int(),
  answers: z.object({
    comingUp: z.array(
      z.enum([
        'rush',
        'college_apps',
        'job_interviews',
        'friends_family',
        'just_concerned',
        'something_else',
        'internships',
        'career_change',
        'background_check',
      ]),
    ),
    concerns: z.array(
      z.enum([
        'inappropriate_language',
        'underage_drinking',
        'drug_use',
        'hate',
        'political_takes',
        'controversial_topics',
        'negativity',
        'public_image',
      ]),
    ),
    platforms: z.array(z.enum(['reddit', 'x'])),
    disclosureConsent: z.object({ accepted: z.boolean(), version: z.string() }),
  }),
});

const actions = z.enum(['resolve', 'delete_local', 'archive', 'keep']);

const disposition = {
  resolve: 'resolved',
  delete_local: 'deleted',
  archive: 'archived',
  keep: 'kept',
} as const;

const toggleId = 'ghostpost-stress';

export type StressFailures = Record<
  string,
  { detail: string; attempts?: number }
>;

type StressOptions = {
  apiDelay?: boolean;
  failures?: StressFailures;
  afterSignIn?: 'onboarding-coming-up';
};

export async function bindStress(
  page: Page,
  origin = appOrigin,
  showControls = true,
  options: StressOptions = {},
) {
  let state: State = 'demo';
  let data = makeData(state, 'home');
  let signedIn = true;
  let scanning = false;
  let processingPolls = 0;
  let requestIndex = 0;
  let failures = new Map(Object.entries(options.failures ?? {}));
  const problems: string[] = [];

  const cors = {
    'access-control-allow-origin': origin,
    'access-control-allow-credentials': 'true',
    'access-control-allow-methods': 'GET, POST, PUT, DELETE, OPTIONS',
    'access-control-allow-headers':
      'content-type, idempotency-key, x-csrf-token',
  };

  await page.addInitScript(
    ({ toggleId, states, links, appOrigin, showControls }) => {
      if (window.top !== window || location.origin !== appOrigin) return;
      const params = new URLSearchParams(location.search);

      const state =
        states.find(({ id }) => params.get('data') === id)?.id ?? 'demo';

      const screen = params.get('screen') ?? 'home';

      const screenAt = (url: URL) => {
        if (url.pathname === '/scan')
          return url.searchParams.has('scanId') || screen === 'scan-progress'
            ? 'scan-progress'
            : 'archives';

        if (url.pathname.startsWith('/review/')) return 'review-detail';

        if (url.pathname === '/onboarding') return 'onboarding-coming-up';

        const match =
          links.find((link) => link.path === url.pathname)?.id ?? 'home';

        // Screens that share a path (data variants) keep the current one.
        const path = (id: string) => links.find((link) => link.id === id)?.path;

        return path(match) === path(screen) ? screen : match;
      };

      const keepState = (next?: URL | string | null) => {
        const url = new URL(next ?? location.href, location.href);

        if (url.origin === location.origin) {
          url.searchParams.set('data', state);
          url.searchParams.set('screen', screenAt(url));
        }

        return url;
      };

      for (const method of ['pushState', 'replaceState'] as const) {
        const original = history[method].bind(history);
        history[method] = (
          ...[data, title, url]: Parameters<History['pushState']>
        ) => original(data, title, keepState(url));
      }

      if (!showControls) return;

      window.addEventListener(
        'DOMContentLoaded',
        () => {
          const bar = document.createElement('aside');
          bar.id = toggleId;
          bar.setAttribute('aria-label', 'Ghostpost stress controls');
          bar.style.cssText =
            'position:fixed;z-index:2147483647;bottom:calc(env(safe-area-inset-bottom) + 4px);left:50%;transform:translateX(-50%);display:flex;gap:3px;align-items:center;background:#e5e7eb;color:#1f2937;border:1px solid #9ca3af;border-radius:16px;padding:3px;font:11px system-ui;max-width:calc(100% - 12px);white-space:nowrap;overflow-x:auto';

          for (const item of states) {
            const button = document.createElement('button');
            button.textContent = item.label;
            button.type = 'button';
            button.setAttribute('aria-pressed', String(item.id === state));
            button.style.cssText = `border:0;border-radius:12px;padding:5px 6px;background:${item.id === state ? '#fff' : 'transparent'};color:inherit;font:inherit;cursor:pointer`;
            button.onclick = () => {
              const url = new URL(location.href);
              url.searchParams.set('data', item.id);
              url.searchParams.set('screen', screenAt(url));
              location.assign(url);
            };

            bar.append(button);
          }

          const select = document.createElement('select');
          select.setAttribute('aria-label', 'Stress screen');
          select.style.cssText = 'width:24px;color:inherit;font:inherit';

          for (const link of links)
            select.add(
              new Option(link.label, link.id, false, screen === link.id),
            );
          select.onchange = () => {
            const route = links.find(({ id }) => id === select.value);

            if (!route) return;
            const url = new URL(route.path, location.href);
            url.searchParams.set('screen', route.id);
            url.searchParams.set('data', state);
            location.assign(url);
          };

          bar.append(select);
          const root = document.getElementById('root');

          if (root)
            root.style.height =
              'calc(100% - 38px - env(safe-area-inset-bottom))';

          document.body.append(bar);
        },
        { once: true },
      );
    },
    {
      toggleId,
      states,
      appOrigin: origin,
      showControls,
      links: Object.entries(routes).map(([id, { path, label }]) => ({
        id,
        path,
        label,
      })),
    },
  );

  page.on('request', (request) => {
    const url = new URL(request.url());

    if (
      url.origin !== origin ||
      request.resourceType() !== 'document' ||
      request.frame() !== page.mainFrame()
    )
      return;
    const active = url.searchParams.get('screen') ?? 'home';
    state =
      states.find(({ id }) => id === url.searchParams.get('data'))?.id ??
      'demo';
    data = makeData(state, active);
    signedIn = !['welcome', 'login', 'login-code'].includes(active);
    scanning = active === 'scan-progress';
    processingPolls = 0;
    requestIndex = 0;
    failures = new Map(Object.entries(options.failures ?? {}));
  });

  // Expo uses /scan for both routes. Re-enter the tab's explicit group path
  // on a reload, when no in-memory navigation state disambiguates it.
  await page.route(
    (url) =>
      url.origin === origin &&
      url.pathname === '/scan' &&
      url.searchParams.get('screen') === 'archives',
    async (route) => {
      const url = new URL(route.request().url());
      url.pathname = routes.archives.path;

      await route.fulfill({ status: 302, headers: { location: url.href } });
    },
  );

  await page.route(`${apiOrigin}/**`, async (route) => {
    const request = route.request();
    const { pathname, searchParams } = new URL(request.url());
    const method = request.method();

    const json = (value: StressResponse, status = 200) =>
      route.fulfill({ status, headers: cors, json: value });

    const empty = (status = 204) => route.fulfill({ status, headers: cors });

    const problem = (status: number, detail: string, code: string) =>
      route.fulfill({
        status,
        headers: { ...cors, 'content-type': 'application/problem+json' },
        body: JSON.stringify({ status, detail, code }),
      });

    if (method === 'OPTIONS') return empty();

    if (options.apiDelay) {
      // Deterministic staggering exposes intermediate states without making
      // before/after runs depend on random network timing.
      const delay = 600 + ((requestIndex++ * 273) % 901);
      await new Promise<void>((done) => setTimeout(done, delay));
    }

    const key = `${method} ${pathname}${searchParams.has('cursor') ? '?cursor' : ''}`;
    const failure = failures.get(key);

    if (failure) {
      const { detail, attempts = 1 } = failure;

      if (attempts > 1) failures.set(key, { detail, attempts: attempts - 1 });
      else failures.delete(key);

      if (pathname === '/v1/auth/verify-code')
        return problem(400, detail, 'AUTH_CODE_INVALID');

      return problem(503, detail, 'STRESS_FIXTURE_FAILURE');
    }

    if (pathname === '/v1/auth/csrf')
      return signedIn
        ? json({ token: 'stress-csrf-token' })
        : problem(401, 'No active session', 'UNAUTHORIZED');

    if (pathname === '/v1/auth/send-code' && method === 'POST')
      return json({
        state: 'stress-sign-in',
        expiresAt: new Date(Date.now() + 600_000).toISOString(),
      } satisfies SendCodeResponse);

    if (pathname === '/v1/auth/verify-code' && method === 'POST') {
      signedIn = true;

      if (options.afterSignIn) data = makeData(state, options.afterSignIn);

      return empty();
    }

    if (
      pathname === '/v1/auth/logout' ||
      (pathname === '/v1/me' && method === 'DELETE')
    ) {
      signedIn = false;

      return empty();
    }

    if (!signedIn) return problem(401, 'No active session', 'UNAUTHORIZED');

    if (pathname === '/v1/me' && method === 'PATCH') {
      const name = z
        .object({ firstName: z.string(), lastName: z.string() })
        .parse(request.postDataJSON());

      const firstName = name.firstName.trim();
      const lastName = name.lastName.trim();

      if (!firstName || !lastName)
        return problem(
          422,
          'lastName must be 1 to 100 characters',
          'PROFILE_NAME_INVALID',
        );

      data.user = {
        ...data.user,
        firstName,
        lastName,
        name: `${firstName} ${lastName}`,
        greetingName: firstName.toLowerCase(),
      };
    }

    if (pathname === '/v1/me') return json({ user: data.user });

    if (pathname === '/v1/me/onboarding') {
      if (method === 'PUT') {
        const updated = answers.parse(request.postDataJSON());
        data.onboarding = { ...updated, revision: updated.revision + 1 };
      }

      return json(data.onboarding);
    }

    if (pathname === '/v1/platforms') return json(data.catalog);

    if (pathname === '/v1/coverage') return json(data.coverage);

    if (pathname === '/v1/me/entitlement') return json(data.entitlement);

    if (pathname === '/v1/archive-imports' && method === 'POST') {
      const { platform } = z
        .object({ platform: z.enum(['x', 'reddit']) })
        .parse(request.postDataJSON());

      const id = `e87239c4-240e-4f12-85b2-${String(8000 + data.imports.length).padStart(12, '0')}`;

      const reservation: ReserveArchiveResponse = {
        id,
        upload: {
          method: 'PUT',
          url: `${apiOrigin}/stress-blob/${id}`,
          headers: {},
        },
        expiresAt: new Date(Date.now() + 300_000).toISOString(),
      };

      data.imports.push({ id, platform, status: 'awaiting_upload' });

      return json(reservation, 201);
    }

    if (pathname.startsWith('/stress-blob/') && method === 'PUT')
      return empty();

    if (pathname === '/v1/archive-imports') {
      const cursor = searchParams.get('cursor');
      const platform = searchParams.get('platform');
      const status = searchParams.get('status');
      const relevant = searchParams.get('scanRelevant') === 'true';

      const offset = cursor
        ? data.imports.findIndex(({ id }) => id === cursor) + 1
        : 0;

      const filtered = data.imports
        .slice(offset)
        .filter(
          (item) =>
            (!platform || item.platform === platform) &&
            (!status || item.status === status) &&
            (!relevant ||
              isArchiveProcessing(item.status) ||
              ['ready', 'failed', 'rejected'].includes(item.status)),
        );

      const limit = Math.min(
        100,
        Math.max(1, Number(searchParams.get('limit') ?? pageSize)),
      );

      const items = filtered.slice(0, limit);

      return json({
        items,
        nextCursor: filtered.length > items.length ? items.at(-1)?.id : null,
      });
    }

    const complete = pathname.match(
      /^\/v1\/archive-imports\/([^/]+)\/complete$/,
    );

    if (complete && method === 'POST') {
      const archive: ArchiveImport | undefined = data.imports.find(
        ({ id }) => id === complete[1],
      );

      if (!archive)
        return problem(404, 'Archive not found', 'RESOURCE_NOT_FOUND');
      archive.status = 'ready';

      return json(archive);
    }

    if (pathname === '/v1/scans' && method === 'POST') {
      scanning = true;
      processingPolls = 3;

      return json(scan(state, true), 201);
    }

    if (
      pathname === '/v1/scans/current' ||
      pathname === `/v1/scans/${scanId}`
    ) {
      if (processingPolls > 0 && --processingPolls === 0) scanning = false;

      return json(scan(state, scanning));
    }

    if (pathname === '/v1/dashboard') return json(data.dashboard());

    if (pathname === '/v1/flags') return json(data.flags(searchParams));
    const flag = pathname.match(/^\/v1\/flags\/([^/]+)(\/review-actions)?$/);

    if (flag) {
      const post = data.posts.find(({ id }) => id === flag[1]);

      if (!post) return problem(404, 'Post not found', 'RESOURCE_NOT_FOUND');

      if (flag[2] && method === 'POST') {
        const { action } = z
          .object({ action: actions })
          .parse(request.postDataJSON());

        post.status = disposition[action];
      }

      return json(post);
    }

    problems.push(`${method} ${pathname}`);

    return problem(501, 'Missing stress fixture', 'UNSUPPORTED_STRESS_REQUEST');
  });

  return problems;
}
