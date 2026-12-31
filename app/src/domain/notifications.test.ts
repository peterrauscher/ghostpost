/// <reference types="jest" />

import { buildNotifications } from '@/domain/notifications';
import type { ScanStatus } from '@/domain/types';

function succeededScan(
  counts: Pick<ScanStatus, 'scannedPostCount' | 'totalEligiblePostCount'>,
): ScanStatus {
  return {
    id: 'scan-1',
    status: 'succeeded',
    phase: 'complete',
    progress: 1,
    message: 'scan complete',
    createdAt: '2026-12-31T00:00:00Z',
    finishedAt: '2026-12-31T00:01:00Z',
    ...counts,
  };
}

describe('scan result notifications', () => {
  it('qualifies a partial scan with the checked count', () => {
    const items = buildNotifications({
      scan: succeededScan({
        scannedPostCount: 100,
        totalEligiblePostCount: 150,
      }),
      gate: 'app',
    });

    const result = items.find((item) => item.kind === 'scan');

    expect(result?.body).toContain('100 of 150 posts checked');
    expect(result?.body).not.toContain('150 of 150 posts checked');
  });

  it('leaves complete and legacy scans unqualified', () => {
    for (const counts of [
      { scannedPostCount: 150, totalEligiblePostCount: 150 },
      { scannedPostCount: null, totalEligiblePostCount: null },
      {},
    ]) {
      const items = buildNotifications({
        scan: succeededScan(counts),
        gate: 'app',
      });

      const result = items.find((item) => item.kind === 'scan');

      expect(result?.body).not.toContain('posts checked');
    }
  });
});
