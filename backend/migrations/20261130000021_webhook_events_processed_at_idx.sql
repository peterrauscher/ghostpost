-- Retention sweeps delete webhook_events by age; keep that scan cheap.
CREATE INDEX IF NOT EXISTS webhook_events_processed_at_idx
  ON webhook_events (processed_at);
