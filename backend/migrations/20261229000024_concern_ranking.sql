-- CRO-19: context-weighted rank within a risk level, frozen at scan time.
ALTER TABLE flagged_posts
  ADD COLUMN IF NOT EXISTS rank_score integer NOT NULL DEFAULT 0;

-- Scan-time ranking context snapshot. NULL marks legacy scans created before
-- this migration; new scans always write canonical arrays (possibly empty).
ALTER TABLE scans
  ADD COLUMN IF NOT EXISTS ranking_concerns text[];
ALTER TABLE scans
  ADD COLUMN IF NOT EXISTS ranking_coming_up text[];
