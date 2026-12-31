//! `purge_retention_metadata` — expire idempotency rows and related retention.
//! Idempotent; no HTTP routes.
use crate::error::{AppError, AppResult};
use crate::repository::work_items::WorkItem;
use crate::telemetry::{capture_error, ErrorCategory};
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

    // Soft-deleted content older than 24h that still has a pending marker —
    // finish the same purge as `purge_content`, including the retained keyed
    // identifier that keeps a later re-import from restoring it.
    let expired: Vec<(uuid::Uuid, uuid::Uuid)> = sqlx::query_as(
        r#"
SELECT tenant_id, id
FROM content_items
WHERE deletion_pending_at IS NOT NULL
  AND deletion_pending_at < now() - interval '24 hours'
"#,
    )
    .fetch_all(pool)
    .await
    .map_err(AppError::from)?;
    let mut pending = 0u64;
    for (tenant_id, content_id) in expired {
        match super::purge_content::purge_item(pool, tenant_id, content_id).await {
            Ok(true) => pending += 1,
            Ok(false) => {}
            Err(error) => {
                tracing::warn!(%error, "retention content purge failed; continuing sweep");
                capture_error(ErrorCategory::WorkerRetentionSweeperError);
            }
        }
    }

    // A rolled-back or interrupted account purge can leave identifiers for an
    // already-tombstoned user; finish removing them on the next sweep.
    let identifiers = sqlx::query(
        r#"
DELETE FROM deleted_content_keys k
USING users u
WHERE k.tenant_id = u.tenant_id
  AND k.user_id = u.id
  AND u.deleted_at IS NOT NULL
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

    Ok(idem + pending + identifiers + flows + webhooks)
}
