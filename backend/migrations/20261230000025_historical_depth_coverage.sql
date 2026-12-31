-- CRO-31: historical depth, coverage and deleted-content identity.
-- Additive only: the previous binary ignores the new column and table.

-- Real post timestamp from the archive; NULL for rows imported before this
-- column existed (never derived or guessed). Re-import fills it.
ALTER TABLE content_items
  ADD COLUMN IF NOT EXISTS content_created_at timestamptz;

-- Known gaps in the archive's allowlisted content sections, per import.
-- NULL means never computed (imports that predate this column).
-- `reparse_of_import_id` links a legacy-holder reparse to its holder; it has no
-- foreign key so a deleted holder or account purge can never block import or
-- account deletion.
ALTER TABLE archive_imports
  ADD COLUMN IF NOT EXISTS coverage_gaps text[],
  ADD COLUMN IF NOT EXISTS reparse_of_import_id uuid;

DO $$
BEGIN
  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint WHERE conname = 'archive_imports_coverage_gaps_check'
  ) THEN
    ALTER TABLE archive_imports
      ADD CONSTRAINT archive_imports_coverage_gaps_check
      CHECK (coverage_gaps <@ ARRAY[
        'reddit_posts_missing',
        'reddit_comments_missing',
        'x_tweets_missing',
        'x_notes_missing',
        'x_deleted_tweets_missing'
      ]::text[]) NOT VALID;
  END IF;
END $$;

-- Non-readable keyed identifiers for posts deleted from Ghostpost, so a later
-- archive cannot restore them. Stores no text, URL or raw source ID.
CREATE TABLE IF NOT EXISTS deleted_content_keys (
  tenant_id uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
  user_id uuid NOT NULL,
  platform text NOT NULL
    CHECK (platform IN ('facebook', 'reddit', 'instagram', 'tiktok', 'x')),
  key_version smallint NOT NULL,
  identifier bytea NOT NULL CHECK (octet_length(identifier) = 32),
  created_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (tenant_id, platform, identifier),
  FOREIGN KEY (tenant_id, user_id)
    REFERENCES users(tenant_id, id)
    ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS deleted_content_keys_user_idx
  ON deleted_content_keys (tenant_id, user_id);
