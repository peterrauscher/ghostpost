import { formatCount } from '@/domain/format';
import type { Entitlement } from '@/services/api/types';

export function planName(entitlement?: Entitlement) {
  if (!entitlement) return 'Your plan';

  return entitlement.productId === 'free_beta' ? 'Free beta' : 'Paid plan';
}

export function planLimitsText(entitlement?: Entitlement) {
  if (!entitlement) return null;

  const { platformLimit, postLimit } = entitlement.capabilities;

  const platforms =
    platformLimit === null
      ? 'Unlimited platforms'
      : `${platformLimit} ${platformLimit === 1 ? 'platform' : 'platforms'}`;

  const posts =
    postLimit === null
      ? 'Unlimited posts'
      : `${formatCount(postLimit)} most recent posts`;

  return `${platforms} · ${posts}`;
}

/** The pre-scan summary; caps use the plan limit across the whole scan. */
export function scanSummaryText(totalPosts: number, postLimit: number | null) {
  if (postLimit === null || totalPosts <= postLimit) {
    return `We'll check all ${formatCount(totalPosts)} ${totalPosts === 1 ? 'post' : 'posts'}.`;
  }

  return `We'll check your ${formatCount(postLimit)} most recent ${postLimit === 1 ? 'post' : 'posts'} out of ${formatCount(totalPosts)}.`;
}

/** The progress line for a partial scan; legacy and complete scans get none. */
export function postCheckProgress(
  scanned?: number | null,
  total?: number | null,
) {
  if (scanned == null || total == null || scanned >= total) return null;

  return `${formatCount(scanned)} of ${formatCount(total)} posts checked`;
}
