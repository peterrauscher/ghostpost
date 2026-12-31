//! Per-platform archive coverage: distinct readable items linked to at least
//! one ready import, their post-date range, and recorded export gaps.
use crate::api::problem::Problem;
use crate::api::router::AppState;
use crate::auth::extract::AuthSession;
use crate::domain::scan_eligibility::SCAN_ELIGIBLE_CONTENT_SQL;
use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::{PgPool, Row};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

type ApiResult<T> = Result<T, Problem>;

fn problem(status: StatusCode, detail: &str, code: Option<&str>) -> Problem {
    Problem {
        type_uri: "https://ghostpost.app/problems/archive-import".into(),
        title: status.canonical_reason().unwrap_or("Request failed").into(),
        status: status.as_u16(),
        detail: detail.into(),
        instance: None,
        code: code.map(str::to_owned),
    }
}

fn db_problem(_: sqlx::Error) -> Problem {
    crate::telemetry::capture_error(crate::telemetry::ErrorCategory::ApiArchiveImportsDatabase);
    problem(
        StatusCode::INTERNAL_SERVER_ERROR,
        "Coverage operation failed",
        None,
    )
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CoverageResponse {
    platforms: Vec<CoveragePlatform>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CoveragePlatform {
    platform: String,
    item_count: i64,
    eligible_count: i64,
    undated_count: i64,
    earliest: Option<DateTime<Utc>>,
    latest: Option<DateTime<Utc>>,
    gaps: Vec<String>,
}

#[derive(Debug, sqlx::FromRow)]
struct CoverageAggregate {
    platform: String,
    item_count: i64,
    eligible_count: i64,
    undated_count: i64,
    earliest: Option<DateTime<Utc>>,
    latest: Option<DateTime<Utc>>,
}

async fn platform_gaps(
    pool: &PgPool,
    tenant_id: Uuid,
    user_id: Uuid,
) -> Result<BTreeMap<String, BTreeSet<String>>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT platform, coverage_gaps FROM archive_imports \
         WHERE tenant_id = $1 AND user_id = $2 AND status = 'ready'",
    )
    .bind(tenant_id)
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    let mut platforms: BTreeMap<String, Option<BTreeSet<String>>> = BTreeMap::new();
    for row in rows {
        let platform: String = row.try_get("platform")?;
        let gaps: Option<Vec<String>> = row.try_get("coverage_gaps")?;
        let entry = platforms.entry(platform).or_insert(None);
        if let Some(gaps) = gaps {
            let set: BTreeSet<String> = gaps.into_iter().collect();
            match entry {
                Some(existing) => {
                    *existing = existing.intersection(&set).cloned().collect();
                }
                None => *entry = Some(set),
            }
        }
    }
    Ok(platforms
        .into_iter()
        .map(|(platform, gaps)| (platform, gaps.unwrap_or_default()))
        .collect())
}

async fn aggregates(
    pool: &PgPool,
    tenant_id: Uuid,
    user_id: Uuid,
) -> Result<BTreeMap<String, CoverageAggregate>, sqlx::Error> {
    let rows: Vec<CoverageAggregate> = sqlx::query_as(&format!(
        r#"
SELECT c.platform,
       count(*)::bigint AS item_count,
       count(*) FILTER (WHERE {SCAN_ELIGIBLE_CONTENT_SQL})::bigint AS eligible_count,
       count(*) FILTER (WHERE c.content_created_at IS NULL)::bigint AS undated_count,
       min(c.content_created_at) AS earliest,
       max(c.content_created_at) AS latest
FROM content_items c
WHERE c.tenant_id = $1 AND c.user_id = $2
  AND c.purged_at IS NULL
  AND c.deletion_pending_at IS NULL
  AND c.body IS NOT NULL
  AND COALESCE(c.content_state, 'active') NOT IN ('deleted', 'removed')
  AND EXISTS (
    SELECT 1
    FROM archive_import_content_items l
    JOIN archive_imports a
      ON a.tenant_id = l.tenant_id AND a.id = l.import_id
    WHERE l.tenant_id = c.tenant_id AND l.content_item_id = c.id
      AND a.tenant_id = $1 AND a.user_id = $2 AND a.status = 'ready'
  )
GROUP BY c.platform
"#
    ))
    .bind(tenant_id)
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| (row.platform.clone(), row))
        .collect())
}

pub async fn get_coverage(
    State(state): State<AppState>,
    AuthSession(session): AuthSession,
) -> ApiResult<Json<CoverageResponse>> {
    let gaps = platform_gaps(&state.pool, session.tenant_id, session.user_id)
        .await
        .map_err(db_problem)?;
    let aggregates = aggregates(&state.pool, session.tenant_id, session.user_id)
        .await
        .map_err(db_problem)?;

    let platforms = gaps
        .into_iter()
        .map(|(platform, gaps)| {
            let aggregate = aggregates.get(&platform);
            CoveragePlatform {
                item_count: aggregate.map(|a| a.item_count).unwrap_or(0),
                eligible_count: aggregate.map(|a| a.eligible_count).unwrap_or(0),
                undated_count: aggregate.map(|a| a.undated_count).unwrap_or(0),
                earliest: aggregate.and_then(|a| a.earliest),
                latest: aggregate.and_then(|a| a.latest),
                gaps: gaps.into_iter().collect(),
                platform,
            }
        })
        .collect();

    Ok(Json(CoverageResponse { platforms }))
}
