const X_PREFIX = 'https://x.com/i/web/status/';
const REDDIT_PREFIX = 'https://www.reddit.com';

const X_URL = /^https:\/\/x\.com\/i\/web\/status\/[0-9]{1,20}$/;

const REDDIT_URL =
  /^https:\/\/www\.reddit\.com\/r\/[A-Za-z0-9_-]{1,64}\/comments\/[a-z0-9]{1,20}\/(?:comment\/[a-z0-9]{1,20}\/)?$/;

/**
 * Client-side mirror of the backend's strict allowlist. A source link is only
 * ever opened when it matches the canonical HTTPS shape for that platform.
 */
export function allowedSourceUrl(
  platform: string,
  url?: string | null,
): string | null {
  if (!url) return null;

  if (platform === 'x')
    return url.startsWith(X_PREFIX) && X_URL.test(url) ? url : null;

  if (platform === 'reddit')
    return url.startsWith(REDDIT_PREFIX) && REDDIT_URL.test(url) ? url : null;

  return null;
}

export function sourceLinkLabel(platform: string): string {
  if (platform === 'x') return 'View on X';

  if (platform === 'reddit') return 'View on Reddit';

  return 'View source post';
}
