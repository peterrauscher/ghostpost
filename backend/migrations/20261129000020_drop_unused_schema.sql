-- Schema left behind by removed or never-finished features:
-- - content_source_aliases was never read or written.
-- - archive_imports lease columns were never set; import leases live on work_items.
-- - model_attempts.cache_hit_tokens only applied to the removed DeepSeek provider.
DROP TABLE content_source_aliases;

DROP INDEX archive_imports_stale_lease_idx;
ALTER TABLE archive_imports
  DROP COLUMN lease_owner,
  DROP COLUMN lease_expires_at;

ALTER TABLE model_attempts DROP COLUMN cache_hit_tokens;
