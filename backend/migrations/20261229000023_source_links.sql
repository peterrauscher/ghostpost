-- CRO-23: canonical live-post source link captured from the archive.
-- Existing X rows carry the tweet id in source_revision_id, which the API
-- validates and derives a link from; Reddit rows need the archive permalink
-- and stay NULL when it was not retained.
ALTER TABLE content_items
  ADD COLUMN IF NOT EXISTS source_url text;
