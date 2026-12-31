-- CRO-57: free beta post limit and paid unlimited scan scope.
-- Additive: the previous binary ignores the new columns.

ALTER TABLE entitlement_grants
  ADD COLUMN IF NOT EXISTS post_limit int;

-- Backfill existing free_beta grants before NULL platform_limit/post_limit
-- means unlimited for paid grants. The old binary keeps running during a
-- rolling deploy and inserts free_beta without post_limit; the default keeps
-- those rows explicitly bounded too (the service also treats NULL free_beta
-- limits as 2 platforms / 100 posts, never unlimited).
UPDATE entitlement_grants
SET platform_limit = COALESCE(platform_limit, 2),
    post_limit = COALESCE(post_limit, 100)
WHERE product_key = 'free_beta';

ALTER TABLE entitlement_grants
  ALTER COLUMN post_limit SET DEFAULT 100;

-- Scan-time limit snapshot and post counts. NULL counts mark scans created
-- before this change; they are never described as partial.
ALTER TABLE scans
  ADD COLUMN IF NOT EXISTS post_limit int,
  ADD COLUMN IF NOT EXISTS scanned_post_count bigint,
  ADD COLUMN IF NOT EXISTS total_eligible_post_count bigint;

-- Existing scans stay NULL (unlabeled). An old API inserting a scan without
-- post_limit during a rolling deploy gets the free-beta cap, never unlimited.
ALTER TABLE scans
  ALTER COLUMN post_limit SET DEFAULT 100;
