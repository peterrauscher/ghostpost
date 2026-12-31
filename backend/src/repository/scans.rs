use crate::scan::ranking::RankingContext;
use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

/// Raw `scans.ranking_concerns` / `ranking_coming_up` snapshot columns.
pub type ScanRankingColumns = (Option<Vec<String>>, Option<Vec<String>>);

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Scan {
    pub tenant_id: Uuid,
    pub id: Uuid,
    pub user_id: Uuid,
    pub status: String,
    pub phase: String,
    pub progress: i32,
    pub cancel_requested_at: Option<DateTime<Utc>>,
    pub lease_owner: Option<String>,
    pub lease_expires_at: Option<DateTime<Utc>>,
    pub error_code: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub post_limit: Option<i32>,
    pub scanned_post_count: Option<i64>,
    pub total_eligible_post_count: Option<i64>,
}

pub async fn record_model_attempt_fenced(
    pool: &PgPool,
    tenant_id: Uuid,
    scan_id: Uuid,
    batch_id: Uuid,
    rec: &crate::scan::persist::ModelAttemptRecord,
) -> Result<Uuid, sqlx::Error> {
    let id: Uuid = sqlx::query_scalar(
        r#"
INSERT INTO model_attempts (
  tenant_id, scan_id, batch_id, attempt, prompt_version,
  prompt_sha256, model_id, provider, request_sha256, result_sha256,
  outcome, error_code, input_tokens, output_tokens,
  cost_usd, latency_ms, provider_request_id
)
VALUES (
  $1,$2,$3,$4,$5,
  $6,$7,$8,$9,$10,
  $11,$12,$13,$14,
  $15,$16,$17
)
RETURNING id
"#,
    )
    .bind(tenant_id)
    .bind(scan_id)
    .bind(batch_id)
    .bind(rec.attempt)
    .bind(&rec.prompt_version)
    .bind(&rec.prompt_sha256)
    .bind(&rec.model_id)
    .bind(&rec.provider)
    .bind(&rec.request_sha256)
    .bind(&rec.result_sha256)
    .bind(&rec.outcome)
    .bind(&rec.error_code)
    .bind(rec.input_tokens)
    .bind(rec.output_tokens)
    .bind(rec.cost_usd)
    .bind(rec.latency_ms)
    .bind(&rec.provider_request_id)
    .fetch_one(pool)
    .await?;
    Ok(id)
}

pub async fn get_scan(
    pool: &PgPool,
    tenant_id: Uuid,
    scan_id: Uuid,
) -> Result<Option<Scan>, sqlx::Error> {
    sqlx::query_as::<_, Scan>(
        r#"
SELECT tenant_id, id, user_id, status, phase, progress, cancel_requested_at,
       lease_owner, lease_expires_at, error_code, created_at, updated_at, finished_at,
       post_limit, scanned_post_count, total_eligible_post_count
FROM scans
WHERE tenant_id = $1 AND id = $2
"#,
    )
    .bind(tenant_id)
    .bind(scan_id)
    .fetch_optional(pool)
    .await
}

pub async fn get_current_scan(
    pool: &PgPool,
    tenant_id: Uuid,
    user_id: Uuid,
) -> Result<Option<Scan>, sqlx::Error> {
    sqlx::query_as::<_, Scan>(
        r#"
SELECT tenant_id, id, user_id, status, phase, progress, cancel_requested_at,
       lease_owner, lease_expires_at, error_code, created_at, updated_at, finished_at,
       post_limit, scanned_post_count, total_eligible_post_count
FROM scans
WHERE tenant_id = $1 AND user_id = $2
ORDER BY
  CASE WHEN status IN ('queued', 'running') THEN 0 ELSE 1 END,
  created_at DESC
LIMIT 1
"#,
    )
    .bind(tenant_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn latest_succeeded_scan(
    pool: &PgPool,
    tenant_id: Uuid,
    user_id: Uuid,
) -> Result<Option<Scan>, sqlx::Error> {
    sqlx::query_as::<_, Scan>(
        r#"
SELECT tenant_id, id, user_id, status, phase, progress, cancel_requested_at,
       lease_owner, lease_expires_at, error_code, created_at, updated_at, finished_at,
       post_limit, scanned_post_count, total_eligible_post_count
FROM scans
WHERE tenant_id = $1 AND user_id = $2 AND status = 'succeeded'
ORDER BY finished_at DESC NULLS LAST, created_at DESC, id DESC
LIMIT 1
"#,
    )
    .bind(tenant_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// Ranking context stored on the scan. `None` means the scan predates the
/// snapshot columns (its flags were never context-ranked).
pub async fn ranking_context(
    pool: &PgPool,
    tenant_id: Uuid,
    scan_id: Uuid,
) -> Result<Option<RankingContext>, sqlx::Error> {
    let snapshot: Option<ScanRankingColumns> = sqlx::query_as(
        r#"
SELECT ranking_concerns, ranking_coming_up
FROM scans
WHERE tenant_id = $1 AND id = $2
"#,
    )
    .bind(tenant_id)
    .bind(scan_id)
    .fetch_optional(pool)
    .await?;
    Ok(match snapshot {
        Some((Some(concerns), Some(coming_up))) => Some(RankingContext::new(&concerns, &coming_up)),
        _ => None,
    })
}

pub async fn create_scan_tx<'e, E>(
    executor: E,
    tenant_id: Uuid,
    user_id: Uuid,
    post_limit: Option<i32>,
) -> Result<Scan, sqlx::Error>
where
    E: sqlx::Executor<'e, Database = sqlx::Postgres>,
{
    sqlx::query_as::<_, Scan>(
        r#"
INSERT INTO scans (tenant_id, user_id, post_limit)
VALUES ($1, $2, $3)
RETURNING tenant_id, id, user_id, status, phase, progress, cancel_requested_at,
          lease_owner, lease_expires_at, error_code, created_at, updated_at, finished_at,
          post_limit, scanned_post_count, total_eligible_post_count
"#,
    )
    .bind(tenant_id)
    .bind(user_id)
    .bind(post_limit)
    .fetch_one(executor)
    .await
}

pub async fn link_scan_imports_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: Uuid,
    scan_id: Uuid,
    import_ids: &[Uuid],
) -> Result<(), sqlx::Error> {
    for import_id in import_ids {
        sqlx::query(
            r#"
INSERT INTO scan_archive_imports (tenant_id, scan_id, archive_import_id)
VALUES ($1, $2, $3)
"#,
        )
        .bind(tenant_id)
        .bind(scan_id)
        .bind(*import_id)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

pub async fn has_active_scan_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: Uuid,
    user_id: Uuid,
) -> Result<bool, sqlx::Error> {
    let row = sqlx::query_scalar::<_, Uuid>(
        r#"
SELECT id
FROM scans
WHERE tenant_id = $1 AND user_id = $2 AND status IN ('queued', 'running')
FOR UPDATE
LIMIT 1
"#,
    )
    .bind(tenant_id)
    .bind(user_id)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(row.is_some())
}
