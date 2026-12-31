-- CRO-32 / CRO-43: Meta export coverage gap vocabulary.
-- Additive replacement of the CHECK constraint from migration 25. Existing
-- rows only contain the old codes, which remain in the allowed set.

ALTER TABLE archive_imports
  DROP CONSTRAINT IF EXISTS archive_imports_coverage_gaps_check;

ALTER TABLE archive_imports
  ADD CONSTRAINT archive_imports_coverage_gaps_check
  CHECK (coverage_gaps <@ ARRAY[
    'reddit_posts_missing',
    'reddit_comments_missing',
    'x_tweets_missing',
    'x_notes_missing',
    'x_deleted_tweets_missing',
    'instagram_posts_missing',
    'instagram_archived_posts_missing',
    'instagram_stories_missing',
    'instagram_reels_missing',
    'instagram_comments_missing',
    'facebook_posts_missing',
    'facebook_comments_missing',
    'facebook_groups_missing'
  ]::text[]) NOT VALID;
