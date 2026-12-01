/// <reference types="jest" />

import { ARCHIVE_IMPORT_STATUSES } from '@/services/api/types';

// Mirrors the status CHECK in backend/migrations/20260723100004_import_content.sql.
const SERVER_ARCHIVE_IMPORT_STATUSES = [
  'awaiting_upload',
  'uploaded',
  'queued',
  'parsing',
  'normalizing',
  'ready',
  'failed',
  'rejected',
  'cancelled',
  'deleting',
  'deleted',
] as const;

describe('archive import status contract', () => {
  it('matches the statuses the server can send', () => {
    expect(ARCHIVE_IMPORT_STATUSES).toEqual(SERVER_ARCHIVE_IMPORT_STATUSES);
  });

  it('does not contain the retired reserved status', () => {
    expect(ARCHIVE_IMPORT_STATUSES).not.toContain('reserved');
  });
});
