import { z } from 'zod';
import {
  COMING_UP_OPTIONS,
  CONCERN_OPTIONS,
  PLATFORM_OPTIONS,
} from '../../src/domain/types.ts';
import type {
  DashboardData,
  FlaggedPost,
  ReviewListData,
  ScanStatus,
  UserProfile,
} from '../../src/domain/types.ts';
import type { OnboardingState } from '../../src/domain/onboarding.ts';
import { ARCHIVE_IMPORT_STATUSES } from '../../src/services/api/types.ts';
import type {
  ArchiveImport,
  CoverageResponse,
  Entitlement,
  PlatformCatalog,
} from '../../src/services/api/types.ts';

export const states = [
  { id: 'demo', label: 'Demo' },
  { id: 'worst', label: 'Worst case' },
  { id: 'empty', label: 'Empty' },
  { id: 'one', label: 'One' },
  { id: 'huge', label: 'Huge' },
  { id: 'partial', label: 'Partial scan' },
] as const;

export type State = (typeof states)[number]['id'];

const uuid = (index: number) =>
  `e87239c4-240e-4f12-85b2-${String(index).padStart(12, '0')}`;

export const firstPostId = uuid(1);
export const scanId = uuid(4001);
const revision = '2026-07-23';
const day = '2025-12-31T23:30:00-08:00';

const longEmail =
  'bartholomew.fitzgerald+application-portfolio@portfolio-submissions.international-recruitment.northwind-industries-holdings.example.com';

export const loginEmails: Record<State, string> = {
  demo: 'jordan+ghostpost@example.com',
  worst: longEmail,
  empty: 'jordan@example.com',
  one: 'a@b.test',
  huge: 'jordan+ghostpost@example.com',
  partial: 'jordan+ghostpost@example.com',
};

const longWord =
  'https://example.com/workspaces/northwind-industries/projects/graduate-recruiting/documents/portfolio-submission-2026-final-revised?tab=comments&filter=unresolved';

const longQuote = [
  `A link for everyone who asked: ${longWord}`,
  'I wrote this after a late shift. Looking back, I wish I had left the discussion alone. The original thread is gone, but this reply still makes sense on its own.',
  'Someone sent a screenshot to the group chat the next morning. I should have called them instead of trying to settle everything in public.',
  'Here is the context that was missing at the time: three teams were trying to get the same release out before the holiday. We had already spent a week untangling the handoff, and everyone was tired.',
  'Edited later: I met with the team and apologized. We agreed to keep the project thread focused on the work and to bring the rest up in person when we can.',
].join('\n\n');

const reasons = [
  'public_image',
  'inappropriate_language',
  'controversial_topics',
] as const;

const risks = ['high', 'medium', 'low'] as const;

function flag(index: number, state: State): FlaggedPost {
  const variant = index % 3;

  const ordinary = [
    'I should have kept that group chat screenshot to myself.',
    'That joke did not come across the way I meant it to.',
    'Next time, I’m leaving the argument in the group chat.',
  ][variant];

  const quote =
    state === 'worst'
      ? [
          longQuote,
          '',
          'نور الهدى: هذا منشور قديم 👩🏽‍💻\nĐặng Thị Ngọc Hân · 王秀英 · <b>literal</b> &amp; **not Markdown**',
        ][variant]
      : ordinary;

  const platform =
    state === 'worst' && variant === 0
      ? 'reddit'
      : variant === 1
        ? 'reddit'
        : 'x';

  const category = reasons[variant];

  const sourceUrl =
    state === 'worst' && variant === 0
      ? 'javascript:alert(1)'
      : state === 'one'
        ? null
        : platform === 'x'
          ? `https://x.com/i/web/status/${String(index + 1).padStart(18, '0')}`
          : `https://www.reddit.com/r/ghostpost/comments/p${String(index + 1).padStart(6, '0')}/`;

  const post: FlaggedPost = {
    id: uuid(index + 1),
    platform,
    platformLabel: platform === 'x' ? 'X' : 'Reddit',
    date:
      state === 'one'
        ? null
        : ['Dec 31, 2025', 'Jan 1, 1970', 'Sep 30, 2014'][variant],
    quote:
      (state === 'huge' && index === 146) || (state === 'worst' && index === 50)
        ? 'I posted the screenshots before checking who was included.'
        : quote,
    risk: state === 'demo' ? risks[variant] : risks[Math.floor(index / 3) % 3],
    category,
    tags:
      state === 'worst'
        ? [
            [
              'portfolio-submission-2026-final-revised',
              'graduate-recruiting',
              'Looking back, I wish I had left the',
            ],
            [],
            ['👩🏽‍💻', 'نور الهدى', '<b>literal</b>'],
          ][variant]
        : ['public discussion'],
    explanation:
      state === 'worst' && variant === 0
        ? 'This public reply shares a private discussion and names a recruiting project. The context only appears after the first paragraph, so a reader who sees the opening on its own may miss the apology and subsequent clarification.'
        : 'The post surfaced because it matches one of your review concerns.',
    whyFlagged: `Matches your ${category.replaceAll('_', '-')} review concern.`,
    status: 'open',
    sourceUrl,
  };

  if (state === 'worst' && variant === 0) {
    post.engagementLabel = '1,000,000 engagements';
    post.likes = 1_000_000;
    post.comments = 0;
  } else if (state === 'one') {
    post.engagementLabel = '1 like';
    post.likes = 1;
  }

  return post;
}

const sizes: Record<State, number> = {
  demo: 3,
  worst: 51,
  empty: 0,
  one: 1,
  huge: 1284,
  partial: 0,
};

const number = new Intl.NumberFormat('en-US').format;

const scanTotals: Record<State, { scanned: number; total: number }> = {
  demo: { scanned: 96, total: 96 },
  worst: { scanned: 100, total: 1_234_569 },
  empty: { scanned: 0, total: 0 },
  one: { scanned: 1, total: 1 },
  huge: { scanned: 100, total: 1284 },
  partial: { scanned: 100, total: 3496 },
};

const partialLabel = (state: State) => {
  const { scanned, total } = scanTotals[state];

  return scanned < total
    ? `${number(scanned)} of ${number(total)} posts checked`
    : null;
};

export const pageSize = 50; // API default in flags.rs and archive_imports.rs.

export const scan = (state: State, running: boolean): ScanStatus => {
  const progress =
    state === 'empty'
      ? 0
      : state === 'one'
        ? 0.01
        : state === 'huge'
          ? 0.99
          : 0.46;

  return {
    id: scanId,
    status: running ? (progress === 0 ? 'queued' : 'running') : 'succeeded',
    phase: !running
      ? 'complete'
      : progress >= 0.67
        ? 'flagging'
        : progress >= 0.34
          ? 'scanning'
          : 'connecting',
    progress: running ? progress : 1,
    message: !running
      ? 'scan complete'
      : progress >= 0.67
        ? 'flagging...'
        : progress >= 0.34
          ? 'scanning...'
          : 'connecting...',
    createdAt: day,
    finishedAt: running ? null : day,
    postLimit: 100,
    scannedPostCount: scanTotals[state].scanned,
    totalEligiblePostCount: scanTotals[state].total,
  };
};

const postsList = z.array(
  z.object({ id: z.uuid(), tags: z.array(z.string().max(40)).max(3) }),
);

const archiveList = z.array(
  z.object({ id: z.uuid(), status: z.enum(ARCHIVE_IMPORT_STATUSES) }),
);

export function makeData(state: State, screen: string) {
  const onboardingScreen = screen.startsWith('onboarding');
  const isArchive = screen === 'archives';
  // A completed onboarding with nothing uploaded yet.
  const noArchives = screen === 'home-connect';
  // Signed up without giving a name yet: the server falls back to the email.
  const unnamed = screen === 'name';

  const firstName = unnamed
    ? null
    : state === 'worst'
      ? '👩🏽‍💻 Aleksandra'
      : state === 'one'
        ? 'J'
        : state === 'empty'
          ? '秀英'
          : 'Jordan';

  const lastName = unnamed
    ? null
    : state === 'worst'
      ? 'Wiśniewska-Kowalczyk · Đặng Thị Ngọc Hân'
      : state === 'one'
        ? null
        : state === 'empty'
          ? '王'
          : 'Lee';

  const user: UserProfile = {
    id: uuid(4002),
    name: unnamed
      ? loginEmails[state]
      : [firstName, lastName].filter(Boolean).join(' '),
    greetingName: unnamed
      ? loginEmails[state].split('@')[0]
      : (firstName ?? '').toLowerCase(),
    firstName,
    lastName,
    email: state === 'empty' ? undefined : loginEmails[state],
    ...(state === 'worst'
      ? { avatarUrl: 'https://avatar.example.test/not-found.png' }
      : { avatarUrl: null }),
  };

  const comingUp =
    state === 'worst' || state === 'huge'
      ? COMING_UP_OPTIONS.map(({ id }) => id)
      : state === 'empty' && onboardingScreen
        ? []
        : (['job_interviews'] as const);

  const concerns =
    state === 'worst' || state === 'huge'
      ? CONCERN_OPTIONS.map(({ id }) => id)
      : state === 'empty' && onboardingScreen
        ? []
        : (['public_image'] as const);

  const onboarding: OnboardingState = {
    status: onboardingScreen
      ? state === 'empty'
        ? 'not_started'
        : 'in_progress'
      : 'completed',
    currentStep:
      onboardingScreen && state === 'empty'
        ? 1
        : screen === 'onboarding-concerns'
          ? 2
          : screen === 'onboarding-platforms' || !onboardingScreen
            ? 3
            : 1,
    revision: 1,
    answers: {
      comingUp: [...comingUp],
      concerns: [...concerns],
      platforms:
        state === 'empty' && onboardingScreen
          ? []
          : state === 'worst' ||
              state === 'huge' ||
              state === 'demo' ||
              state === 'partial'
            ? ['x', 'reddit']
            : ['x'],
      disclosureConsent: {
        accepted: state !== 'empty' || !onboardingScreen,
        version: revision,
      },
    },
  };

  const catalog: PlatformCatalog = {
    revision,
    platforms: PLATFORM_OPTIONS.map((platform) => ({
      ...platform,
      archiveEnabled: platform.id === 'x' || platform.id === 'reddit',
    })),
  };

  const imports: ArchiveImport[] = [];

  if (isArchive && state === 'worst') {
    imports.push({
      id: uuid(5000),
      platform: 'reddit',
      status: 'rejected',
      errorCode: 'UNSUPPORTED_ARCHIVE_FORMAT',
    });
    imports.push({ id: uuid(5001), platform: 'x', status: 'parsing' });

    const history = ARCHIVE_IMPORT_STATUSES.filter(
      (status) =>
        ![
          'ready',
          'uploaded',
          'queued',
          'parsing',
          'normalizing',
          'failed',
          'rejected',
        ].includes(status),
    );

    imports.push(
      ...history.map((status, i) => ({
        id: uuid(5002 + i),
        platform: 'x' as const,
        status,
      })),
    );
  } else if (!noArchives && (!isArchive || state !== 'empty')) {
    if (isArchive && state === 'huge') {
      for (let i = 0; i < sizes.huge; i++) {
        imports.push({
          id: uuid(5000 + i),
          platform: i % 2 === 0 ? 'x' : 'reddit',
          status: i < 52 ? 'failed' : i < sizes.huge - 2 ? 'deleted' : 'ready',
        });
      }
    } else {
      imports.push(
        ...onboarding.answers.platforms.map((platform, i) => ({
          id: uuid(5000 + i),
          platform,
          status: 'ready' as const,
        })),
      );
    }
  }

  const posts = Array.from({ length: sizes[state] }, (_, i) => flag(i, state));

  const coverage: CoverageResponse =
    state === 'empty'
      ? { platforms: [] }
      : state === 'one'
        ? {
            platforms: [
              {
                platform: 'x',
                itemCount: 1,
                eligibleCount: 1,
                undatedCount: 1,
                earliest: null,
                latest: null,
                gaps: ['x_notes_missing'],
              },
            ],
          }
        : state === 'partial'
          ? {
              platforms: [
                {
                  platform: 'x',
                  itemCount: 2000,
                  eligibleCount: 2000,
                  undatedCount: 0,
                  earliest: '2012-01-01T00:00:00Z',
                  latest: '2025-12-31T23:59:59Z',
                  gaps: [],
                },
                {
                  platform: 'reddit',
                  itemCount: 1496,
                  eligibleCount: 1496,
                  undatedCount: 0,
                  earliest: '2014-05-05T00:00:00Z',
                  latest: '2025-12-31T23:59:59Z',
                  gaps: [],
                },
              ],
            }
          : state === 'worst'
            ? {
                platforms: [
                  {
                    platform: 'x',
                    itemCount: 1_234_567,
                    eligibleCount: 1_234_567,
                    undatedCount: 42,
                    earliest: '2006-03-21T00:00:00Z',
                    latest: '2026-12-31T23:59:59Z',
                    gaps: ['x_notes_missing', 'x_deleted_tweets_missing'],
                  },
                  {
                    platform: 'reddit',
                    itemCount: 2,
                    eligibleCount: 2,
                    undatedCount: 2,
                    earliest: null,
                    latest: null,
                    gaps: [],
                  },
                ],
              }
            : state === 'huge'
              ? {
                  platforms: [
                    {
                      platform: 'x',
                      itemCount: 642,
                      eligibleCount: 642,
                      undatedCount: 0,
                      earliest: '2012-01-01T00:00:00Z',
                      latest: '2025-12-31T23:59:59Z',
                      gaps: [],
                    },
                    {
                      platform: 'reddit',
                      itemCount: 642,
                      eligibleCount: 642,
                      undatedCount: 0,
                      earliest: '2014-05-05T00:00:00Z',
                      latest: '2025-12-31T23:59:59Z',
                      gaps: [],
                    },
                  ],
                }
              : {
                  platforms: [
                    {
                      platform: 'x',
                      itemCount: 12,
                      eligibleCount: 12,
                      undatedCount: 0,
                      earliest: '2019-01-15T12:00:00Z',
                      latest: '2025-12-31T23:30:00Z',
                      gaps: [],
                    },
                    {
                      platform: 'reddit',
                      itemCount: 84,
                      eligibleCount: 84,
                      undatedCount: 0,
                      earliest: '2017-06-01T08:00:00Z',
                      latest: '2025-11-20T17:45:00Z',
                      gaps: ['reddit_posts_missing'],
                    },
                  ],
                };

  const catalogSymbols = ['⌂', '🎓', '💼', '👥', '🔍', '•', '🧑‍💻', '🚀', '📋'];

  const focusAreas = COMING_UP_OPTIONS.flatMap(({ id, label }, i) =>
    comingUp.some((value) => value === id)
      ? [{ id, label: label.toLowerCase(), symbol: catalogSymbols[i] }]
      : [],
  );

  const entitlement: Entitlement = {
    status: 'active',
    productId: 'free_beta',
    validFrom: day,
    expiresAt: null,
    scanId,
    capabilities: {
      reviewAccess: true,
      // Exercise the usage nudges: out of scans, last scan, unlimited.
      rescansRemaining: state === 'worst' ? 0 : state === 'one' ? 1 : null,
      platformLimit: 2,
      postLimit: 100,
    },
  };

  z.email().optional().parse(user.email);
  postsList.parse(posts);
  archiveList.parse(imports);

  const flags = (params: URLSearchParams): ReviewListData => {
    const open = posts.filter(
      ({ status }) => status === (params.get('status') ?? 'open'),
    );

    const filters = { all: open.length, high: 0, medium: 0, low: 0 };

    for (const { risk } of open) filters[risk]++;
    const risk = params.get('risk');

    const sorted = risks.flatMap((group) =>
      !risk || risk === 'all' || risk === group
        ? open.filter((post) => post.risk === group)
        : [],
    );

    const cursor = params.get('cursor');
    const offset = cursor ? sorted.findIndex(({ id }) => id === cursor) + 1 : 0;

    const limit = Math.min(
      100,
      Math.max(1, Number(params.get('limit') ?? pageSize)),
    );

    const items = sorted.slice(offset, offset + limit);
    const hasMore = sorted.length > offset + items.length;

    return {
      posts: items,
      filters,
      hasMore,
      nextCursor: hasMore ? items.at(-1)?.id : null,
      ranking: {
        concerns: [...concerns],
        comingUp: [...comingUp],
      },
      scannedPostCount: scanTotals[state].scanned,
      totalEligiblePostCount: scanTotals[state].total,
    };
  };

  const dashboard = (): DashboardData => {
    const { posts: preview, filters } = flags(
      new URLSearchParams({ limit: '3' }),
    );

    const count = filters.all;

    const baseHeadline =
      count === 0
        ? 'no flagged posts found'
        : `we found ${number(count)} ${count === 1 ? 'post' : 'posts'} that could raise red flags`;

    const partial = partialLabel(state) !== null;
    const checked = number(scanTotals[state].scanned);

    const auditHeadline = !partial
      ? baseHeadline
      : count === 0
        ? `no flagged posts in the ${checked} we checked`
        : count === 1
          ? `1 post in the ${checked} we checked could raise red flags`
          : `${number(count)} posts in the ${checked} we checked could raise red flags`;

    return {
      user,
      scanId,
      focusAreas,
      flaggedPreview: preview,
      auditHeadline,
      risk: {
        level: count === 0 ? 'none' : 'high',
        flaggedCount: count,
        gaugeSweep: count === 0 ? 0 : 320,
      },
      scannedPostCount: scanTotals[state].scanned,
      totalEligiblePostCount: scanTotals[state].total,
    };
  };

  return {
    user,
    onboarding,
    catalog,
    imports,
    coverage,
    posts,
    entitlement,
    flags,
    dashboard,
  };
}
