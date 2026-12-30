//! `purge_retention_metadata` — expire idempotency rows and related retention.
//! Idempotent; no HTTP routes.
use crate::error::{AppError, AppResult};
use crate::repository::work_items::WorkItem;
use sqlx::PgPool;

pub async fn handle(pool: &PgPool, _item: &WorkItem) -> AppResult<()> {
    sweep_once(pool).await.map(|_| ())
}

/// Shared sweeper used by scheduled ticks and the work-item handler.
pub async fn sweep_once(pool: &PgPool) -> AppResult<u64> {
    let idem = sqlx::query(
        r#"
DELETE FROM idempotency_keys
WHERE created_at < now() - interval '24 hours'
"#,
    )
    .execute(pool)
    .await
    .map_err(AppError::from)?
    .rows_affected();

    // Soft-deleted content older than 24h that still has pending marker — ensure purge.
    let pending = sqlx::query(
        r#"
UPDATE content_items
SET body = NULL,
    title = NULL,
    source_url = NULL,
    purged_at = COALESCE(purged_at, now()),
    updated_at = now()
WHERE deletion_pending_at IS NOT NULL
  AND purged_at IS NULL
  AND deletion_pending_at < now() - interval '24 hours'
"#,
    )
    .execute(pool)
    .await
    .map_err(AppError::from)?
    .rows_affected();

    // Expired login attempts are dead: every verifier rejects them. Consumed
    // or not, only rows past `expires_at` may go.
    let flows = sqlx::query(
        r#"
DELETE FROM auth_flows
WHERE expires_at < now()
"#,
    )
    .execute(pool)
    .await
    .map_err(AppError::from)?
    .rows_affected();

    // Webhook dedupe rows are the only replay guard for provider events.
    // Replaying `user.deleted` would tombstone, revoke, cancel work, and
    // enqueue purge again, so keep 30 days as a safety bound rather than
    // relying on any provider retry window.
    let webhooks = sqlx::query(
        r#"
DELETE FROM webhook_events
WHERE processed_at < now() - interval '30 days'
"#,
    )
    .execute(pool)
    .await
    .map_err(AppError::from)?
    .rows_affected();

    Ok(idem + pending + flows + webhooks)
}
