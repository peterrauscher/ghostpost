//! `purge_content` — scrub body and hard-delete content + dependent flags.
//! Triggered by `delete_local`. No outbound HTTP.
//!
//! Before deleting the row, the item's platform + source logical ID are
//! reduced to a tenant-scoped keyed identifier so a later archive re-import
//! cannot restore the post. No text, URL or raw ID is retained.
use crate::domain::content_identity;
use crate::error::{AppError, AppResult};
use crate::repository::work_items::WorkItem;
use serde::Deserialize;
use sqlx::PgPool;
use uuid::Uuid;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PurgeContentPayload {
    content_item_id: Uuid,
}

fn worker_err(msg: impl Into<String>) -> AppError {
    AppError::Worker(msg.into())
}

pub async fn handle(pool: &PgPool, item: &WorkItem) -> AppResult<()> {
    let payload: PurgeContentPayload = serde_json::from_value(item.payload.clone())
        .map_err(|e| worker_err(format!("invalid purge_content payload: {e}")))?;
    purge_item(pool, item.tenant_id, payload.content_item_id).await?;
    Ok(())
}

/// Purges one content row and returns whether it existed. Shared by the
/// `delete_local` worker and the retention sweeper.
pub async fn purge_item(pool: &PgPool, tenant_id: Uuid, content_id: Uuid) -> AppResult<bool> {
    let mut tx = pool.begin().await.map_err(AppError::from)?;

    // Read identity without locking, then take the advisory lock before the
    // row lock so import commit and purge always lock in the same order.
    let identity: Option<(Uuid, String, Option<String>)> = sqlx::query_as(
        "SELECT user_id, platform, source_logical_id \
         FROM content_items WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant_id)
    .bind(content_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(AppError::from)?;
    let Some((_, _, logical_id)) = identity else {
        tx.rollback().await.map_err(AppError::from)?;
        return Ok(false);
    };
    let keys = if logical_id.is_some() {
        Some(content_identity::archive_keys()?)
    } else {
        None
    };
    content_identity::lock_tenant_content(&mut tx, tenant_id).await?;

    // Re-read under the row lock; a concurrent purge may already have removed it.
    let locked: Option<(Uuid, String, Option<String>)> = sqlx::query_as(
        "SELECT user_id, platform, source_logical_id \
         FROM content_items WHERE tenant_id = $1 AND id = $2 FOR UPDATE",
    )
    .bind(tenant_id)
    .bind(content_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(AppError::from)?;
    let Some((user_id, platform, logical_id)) = locked else {
        tx.rollback().await.map_err(AppError::from)?;
        return Ok(false);
    };

    if let Some(logical_id) = logical_id.as_deref() {
        let keys = keys
            .as_ref()
            .ok_or_else(|| worker_err("ARCHIVE_FINGERPRINT_KEYS required"))?;
        content_identity::remember_deleted_content(
            &mut tx, tenant_id, user_id, &platform, logical_id, keys,
        )
        .await?;
    }

    // Hide any remaining flags then delete them with the content row.
    sqlx::query(
        "UPDATE flagged_posts \
         SET hidden_at = COALESCE(hidden_at, now()), updated_at = now() \
         WHERE tenant_id = $1 AND content_item_id = $2 AND hidden_at IS NULL",
    )
    .bind(tenant_id)
    .bind(content_id)
    .execute(&mut *tx)
    .await
    .map_err(AppError::from)?;

    sqlx::query("DELETE FROM flagged_posts WHERE tenant_id = $1 AND content_item_id = $2")
        .bind(tenant_id)
        .bind(content_id)
        .execute(&mut *tx)
        .await
        .map_err(AppError::from)?;

    sqlx::query(
        "DELETE FROM archive_import_content_items WHERE tenant_id = $1 AND content_item_id = $2",
    )
    .bind(tenant_id)
    .bind(content_id)
    .execute(&mut *tx)
    .await
    .map_err(AppError::from)?;

    sqlx::query("DELETE FROM content_items WHERE tenant_id = $1 AND id = $2")
        .bind(tenant_id)
        .bind(content_id)
        .execute(&mut *tx)
        .await
        .map_err(AppError::from)?;

    tx.commit().await.map_err(AppError::from)?;
    Ok(true)
}
