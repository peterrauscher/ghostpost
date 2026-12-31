import type { LifecycleGate } from '@/domain/lifecycle';
import { postCheckProgress } from '@/domain/plan';
import type { ScanStatus } from '@/domain/types';
import type { Entitlement, PlatformCatalogItem } from '@/services/api/types';

export type NotificationKind = 'scan' | 'scan-stopped' | 'usage' | 'news';

export type NotificationHref =
  | '/review'
  | '/(tabs)'
  | '/(tabs)/scan'
  | '/profile';

export interface AppNotification {
  /** Stable: read state is stored by id, so a new id means a new notification. */
  id: string;
  kind: NotificationKind;
  title: string;
  body: string;
  /** When it happened; current-state nudges have none and sort first. */
  at?: string;
  href?: NotificationHref;
}

function joinLabels(labels: string[]): string {
  if (labels.length <= 1) return labels[0] ?? '';

  if (labels.length === 2) return `${labels[0]} and ${labels[1]}`;

  return `${labels.slice(0, -1).join(', ')}, and ${labels[labels.length - 1]}`;
}

/** Product news derived from the platform catalog, newest first. */
function announcements(
  platforms?: readonly PlatformCatalogItem[],
): AppNotification[] {
  if (!platforms) return [];

  const enabled = platforms.flatMap((platform) =>
    platform.archiveEnabled ? [platform.label] : [],
  );

  const disabled = platforms.flatMap((platform) =>
    !platform.archiveEnabled ? [platform.label] : [],
  );

  const items: AppNotification[] = [];

  if (enabled.length > 0) {
    items.push({
      id: 'news:2026-12-profile',
      kind: 'news',
      title: 'Choose which accounts to scan',
      body: `Add or remove ${joinLabels(enabled)} from your profile at any time.`,
      // Noon UTC keeps the announced calendar date in every user's time zone.
      at: '2026-12-21T12:00:00Z',
      href: '/profile',
    });
  }

  if (disabled.length > 0) {
    items.push({
      id: 'news:2026-12-more-platforms',
      kind: 'news',
      title: 'More networks are on the way',
      body: `${joinLabels(disabled)} support is coming soon.`,
      at: '2026-12-12T12:00:00Z',
    });
  }

  return items;
}

/** Nudge once the plan is down to its last scan. */
const USAGE_NUDGE_AT = 1;

/** The feed, derived from the account's current scan and plan plus shipped news. */
export function buildNotifications({
  scan,
  entitlement,
  gate,
  platforms,
}: {
  scan?: ScanStatus | null;
  entitlement?: Entitlement;
  gate: LifecycleGate;
  platforms?: readonly PlatformCatalogItem[];
}): AppNotification[] {
  const items: AppNotification[] = [];
  const left = entitlement?.capabilities.rescansRemaining;

  if (left != null && left <= USAGE_NUDGE_AT)
    items.push({
      id: `usage:${left}`,
      kind: 'usage',
      title: left === 0 ? 'You’re out of scans' : '1 scan left',
      body:
        left === 0
          ? 'Upgrade to keep scanning new posts.'
          : 'Upgrade for unlimited scans before you run out.',
      href: '/profile',
    });

  if (scan?.status === 'succeeded') {
    const partialLabel = postCheckProgress(
      scan.scannedPostCount,
      scan.totalEligiblePostCount,
    );

    items.push({
      id: `scan:${scan.id}:succeeded`,
      kind: 'scan',
      title: 'Scan complete',
      body: partialLabel
        ? `${partialLabel}. Your results are ready to review.`
        : 'Your results are ready to review.',
      at: scan.finishedAt ?? scan.createdAt,
      href: gate === 'app' ? '/review' : '/(tabs)',
    });
  } else if (scan?.status === 'failed' || scan?.status === 'cancelled')
    items.push({
      id: `scan:${scan.id}:${scan.status}`,
      kind: 'scan-stopped',
      title: 'Your scan stopped',
      body: 'Start it again from the Scan tab.',
      at: scan.finishedAt ?? scan.createdAt,
      href: '/(tabs)/scan',
    });

  const dated = [
    ...items.filter((item) => item.at),
    ...announcements(platforms),
  ].sort((a, b) => (b.at ?? '').localeCompare(a.at ?? ''));

  return [...items.filter((item) => !item.at), ...dated];
}
