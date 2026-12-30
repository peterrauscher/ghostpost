/// <reference types="jest" />

import { allowedSourceUrl, sourceLinkLabel } from '@/domain/source-link';

describe('source link allowlist', () => {
  it('accepts canonical X and Reddit links for their own platform', () => {
    expect(
      allowedSourceUrl('x', 'https://x.com/i/web/status/1234567890123456789'),
    ).toBe('https://x.com/i/web/status/1234567890123456789');
    expect(
      allowedSourceUrl(
        'reddit',
        'https://www.reddit.com/r/synthetic/comments/p1/',
      ),
    ).toBe('https://www.reddit.com/r/synthetic/comments/p1/');
    expect(
      allowedSourceUrl(
        'reddit',
        'https://www.reddit.com/r/synthetic/comments/p1/comment/c2/',
      ),
    ).toBe('https://www.reddit.com/r/synthetic/comments/p1/comment/c2/');
    expect(
      allowedSourceUrl(
        'reddit',
        'https://www.reddit.com/r/u_some-name/comments/p1/',
      ),
    ).toBe('https://www.reddit.com/r/u_some-name/comments/p1/');
  });

  it('rejects missing, misplaced and non-canonical links', () => {
    expect(allowedSourceUrl('x', undefined)).toBeNull();
    expect(allowedSourceUrl('x', null)).toBeNull();
    expect(allowedSourceUrl('x', '')).toBeNull();
    expect(allowedSourceUrl('x', 'http://x.com/i/web/status/123')).toBeNull();
    expect(
      allowedSourceUrl('x', 'https://x.com/i/web/status/123?ref=1'),
    ).toBeNull();
    expect(allowedSourceUrl('x', 'https://x.com/i/web/status/123/')).toBeNull();
    expect(
      allowedSourceUrl('x', 'https://x.com@evil.example/i/web/status/123'),
    ).toBeNull();
    expect(allowedSourceUrl('x', 'javascript:alert(1)')).toBeNull();
    expect(
      allowedSourceUrl('x', 'https://www.reddit.com/r/synthetic/comments/p1/'),
    ).toBeNull();
    expect(
      allowedSourceUrl(
        'reddit',
        'https://x.com/i/web/status/1234567890123456789',
      ),
    ).toBeNull();
    expect(
      allowedSourceUrl(
        'reddit',
        'https://www.reddit.com/r/synthetic/comments/p1/hello_world/',
      ),
    ).toBeNull();
    expect(
      allowedSourceUrl(
        'reddit',
        'https://www.reddit.com.evil.example/r/synthetic/comments/p1/',
      ),
    ).toBeNull();
    expect(
      allowedSourceUrl(
        'reddit',
        'https://www.reddit.com/r/synthetic/comments/p1/../evil/',
      ),
    ).toBeNull();
    expect(
      allowedSourceUrl('facebook', 'https://x.com/i/web/status/123'),
    ).toBeNull();
  });

  it('labels the live-post action per platform', () => {
    expect(sourceLinkLabel('x')).toBe('View on X');
    expect(sourceLinkLabel('reddit')).toBe('View on Reddit');
    expect(sourceLinkLabel('facebook')).toBe('View source post');
  });
});
