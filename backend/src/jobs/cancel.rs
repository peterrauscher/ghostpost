//! Cancellation propagation and recovery.
//!
//! - Setting `cancel_requested_at` must not delete rows inline.
//! - Worker checks cancel after claim and commits `cancelled`.
//! - Recovery: scans stuck in running with expired lease and cancel → terminal cancelled.
//! - Recovery: scans running with expired lease and no cancel → `queued` (resumable).
//! - Recovery: in-progress imports with cancel → terminal cancelled. Import leases
//!   live on `work_items`; a lost import lease is retried there.

use sqlx::PgPool;
use tracing::info;
use uuid::Uuid;

use super::archive_import::return_fingerprint_to_holder;

type CancelImportRow = (Uuid, Uuid, Option<Uuid>, Option<Vec<u8>>, Option<i16>);

pub async fn recover_once(pool: &PgPool) -> Result<(u64, u64, u64), sqlx::Error> {
    let mut tx = pool.begin().await?;

    // Cancel work items and close open attempts atomically.
    let work = sqlx::query_scalar::<_, i64>(
        r#"
WITH targets AS (
  SELECT tenant_id, id
  FROM work_items
  WHERE cancel_requested_at IS NOT NULL
    AND status IN ('pending', 'running')
    AND (
      status = 'pending'
      OR (status = 'running' AND lease_expires_at IS NOT NULL AND lease_expires_at < now())
    )
  FOR UPDATE
),
updated AS (
  UPDATE work_items wi
  SET status = 'cancelled',
      finished_at = COALESCE(finished_at, now()),
      lease_owner = NULL,
      lease_expires_at = NULL,
      updated_at = now()
  FROM targets t
  WHERE wi.tenant_id = t.tenant_id AND wi.id = t.id
  RETURNING wi.tenant_id, wi.id
),
closed AS (
  UPDATE work_item_attempts a
  SET outcome = 'cancelled',
      finished_at = COALESCE(a.finished_at, now())
  FROM updated u
  WHERE a.tenant_id = u.tenant_id
    AND a.work_item_id = u.id
    AND a.finished_at IS NULL
)
SELECT count(*)::bigint FROM updated
"#,
    )
    .fetch_one(&mut *tx)
    .await? as u64;

    let scans_cancel = sqlx::query(
        r#"
UPDATE scans
SET status = 'cancelled',
    finished_at = COALESCE(finished_at, now()),
    lease_owner = NULL,
    lease_expires_at = NULL,
    updated_at = now()
WHERE cancel_requested_at IS NOT NULL
  AND status IN ('queued', 'running')
  AND (
    status = 'queued'
    OR (status = 'running' AND lease_expires_at IS NOT NULL AND lease_expires_at < now())
  )
"#,
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();

    let scans_resume = sqlx::query(
        r#"
UPDATE scans
SET status = 'queued',
    lease_owner = NULL,
    lease_expires_at = NULL,
    updated_at = now()
WHERE cancel_requested_at IS NULL
  AND status = 'running'
  AND lease_expires_at IS NOT NULL
  AND lease_expires_at < now()
"#,
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();

    let to_cancel: Vec<CancelImportRow> = sqlx::query_as(
        r#"
SELECT tenant_id, id, reparse_of_import_id, archive_fingerprint, fingerprint_key_version
FROM archive_imports
WHERE cancel_requested_at IS NOT NULL
  AND status IN ('queued', 'parsing', 'normalizing')
FOR UPDATE
"#,
    )
    .fetch_all(&mut *tx)
    .await?;
    let mut imports_cancel = 0u64;
    for (tenant_id, id, holder, fingerprint, key_version) in to_cancel {
        let updated = sqlx::query(
            r#"
UPDATE archive_imports
SET status = 'cancelled',
    finished_at = COALESCE(finished_at, now()),
    updated_at = now()
WHERE tenant_id = $1 AND id = $2
  AND status IN ('queued', 'parsing', 'normalizing')
"#,
        )
        .bind(tenant_id)
        .bind(id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if updated == 0 {
            continue;
        }
        imports_cancel += 1;
        if let (Some(holder), Some(fingerprint), Some(key_version)) =
            (holder, fingerprint, key_version)
        {
            return_fingerprint_to_holder(&mut tx, tenant_id, id, holder, &fingerprint, key_version)
                .await?;
        }
    }

    tx.commit().await?;

    let total_scans = scans_cancel + scans_resume;
    if work > 0 || total_scans > 0 || imports_cancel > 0 {
        info!(
            work,
            scans_cancel, scans_resume, imports_cancel, "cancellation recovery tick"
        );
    }
    Ok((work, total_scans, imports_cancel))
}
