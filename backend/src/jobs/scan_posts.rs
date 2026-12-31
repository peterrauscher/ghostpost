//! Durable `scan_posts` worker: pack → classifier → validate → fenced persist.
use crate::domain::scan_eligibility::SCAN_ELIGIBLE_CONTENT_SQL;
use crate::error::{AppError, AppResult};
use crate::repository::scans::{self, ScanRankingColumns};
use crate::repository::work_items::WorkItem;
use crate::scan::dto::{ScanBatchInput, ScanInputItem, ScanPolicy};
use crate::scan::llm::{self, ScanCompletionRequest, ScanLlmError, ScanLlmProvider};
use crate::scan::persist::{self, FlagInsert, ModelAttemptRecord};
use crate::scan::ranking::{self, RankingContext};
use crate::scan::validate::parse_and_validate;
use scan_text::{
    aggregate_source_results, pack_batches, AggregateEvidence, AggregateReason, Authorship,
    BatchHmacKey, BatchLimits, NormalizedRow, SegmentResult,
};
use serde::Deserialize;
use sha2::Digest;
use sqlx::PgPool;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tracing::info;
use uuid::Uuid;

const MAX_HTTP_CALLS: u32 = 5;
const MAX_VALID_RESPONSES: u32 = 2;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanPostsPayload {
    pub scan_id: Uuid,
    #[serde(default)]
    pub archive_import_ids: Vec<Uuid>,
    #[serde(default)]
    pub import_ids: Vec<Uuid>,
}

fn worker_err(msg: impl Into<String>) -> AppError {
    AppError::Worker(msg.into())
}

fn map_authorship(raw: &str) -> Option<Authorship> {
    Authorship::from_storage(raw)
}

async fn finish_scan(
    pool: &PgPool,
    item: &WorkItem,
    tenant_id: Uuid,
    scan_id: Uuid,
    user_id: Uuid,
    flags: &[FlagInsert],
) -> AppResult<()> {
    let mut finish = pool.begin().await?;
    if let Some(owner) = item.lease_owner.as_deref() {
        let held: Option<bool> = sqlx::query_scalar(
            "SELECT true FROM work_items WHERE tenant_id = $1 AND id = $2 AND lease_owner = $3 AND status = 'running' AND (lease_expires_at IS NULL OR lease_expires_at > now()) FOR SHARE",
        )
        .bind(item.tenant_id)
        .bind(item.id)
        .bind(owner)
        .fetch_optional(&mut *finish)
        .await?;
        if held.is_none() {
            return Err(worker_err("lost scan lease"));
        }
    }
    persist::insert_flags_tx(&mut finish, tenant_id, scan_id, user_id, flags).await?;
    persist::update_scan_succeeded_tx(&mut finish, tenant_id, scan_id).await?;
    finish.commit().await?;
    Ok(())
}

fn load_batch_keys() -> AppResult<Vec<BatchHmacKey>> {
    let raw = std::env::var("SCAN_BATCH_HMAC_KEYS")
        .map_err(|_| worker_err("SCAN_BATCH_HMAC_KEYS is required"))?;
    parse_batch_keys(&raw).map_err(worker_err)
}

pub fn parse_batch_keys(raw: &str) -> Result<Vec<BatchHmacKey>, String> {
    let v: serde_json::Value =
        serde_json::from_str(raw).map_err(|_| "invalid SCAN_BATCH_HMAC_KEYS JSON".to_string())?;
    let arr = v
        .as_array()
        .ok_or_else(|| "SCAN_BATCH_HMAC_KEYS must be array".to_string())?;
    if arr.is_empty() {
        return Err("SCAN_BATCH_HMAC_KEYS empty".into());
    }
    let mut keys = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for item in arr {
        let id = item
            .get("id")
            .and_then(|x| x.as_str())
            .ok_or_else(|| "key missing id".to_string())?;
        if !seen.insert(id.to_string()) {
            return Err(format!("duplicate batch key id {id}"));
        }
        let secret_b64 = item
            .get("secret")
            .and_then(|x| x.as_str())
            .ok_or_else(|| "key missing secret".to_string())?;
        use base64::Engine;
        let secret = base64::engine::general_purpose::STANDARD
            .decode(secret_b64)
            .map_err(|_| "invalid batch key secret b64".to_string())?;
        if secret.len() != 32 {
            return Err("batch key secret must be 32 bytes".into());
        }
        keys.push(BatchHmacKey {
            id: id.to_string(),
            secret,
        });
    }
    Ok(keys)
}

fn batch_limits_from_env() -> BatchLimits {
    let mut limits = BatchLimits::default();
    if let Ok(v) = std::env::var("SCAN_BATCH_MAX_ITEMS") {
        if let Ok(n) = v.parse() {
            limits.max_items = n;
        }
    }
    if let Ok(v) = std::env::var("SCAN_BATCH_MAX_TOKENS") {
        if let Ok(n) = v.parse() {
            limits.max_tokens = n;
        }
    }
    if let Ok(v) = std::env::var("SCAN_BATCH_MAX_SCALARS") {
        if let Ok(n) = v.parse() {
            limits.max_scalars = n;
        }
    }
    limits
}

#[derive(Debug, sqlx::FromRow)]
#[allow(dead_code)]
struct ContentRow {
    id: Uuid,
    platform: String,
    kind: String,
    authorship: String,
    body: Option<String>,
    content_hmac: Option<Vec<u8>>,
    source_logical_id: Option<String>,
    source_revision_id: Option<String>, // loaded for stable order / future use
    total_eligible: i64,
}

pub async fn mark_terminal_failure(pool: &PgPool, item: &WorkItem) -> AppResult<()> {
    let payload: ScanPostsPayload = serde_json::from_value(item.payload.clone())
        .map_err(|e| worker_err(format!("invalid scan_posts payload: {e}")))?;
    persist::update_scan_failure(pool, item.tenant_id, payload.scan_id).await?;
    Ok(())
}

pub async fn handle(
    pool: &PgPool,
    item: &WorkItem,
    provider: Arc<dyn ScanLlmProvider>,
) -> AppResult<()> {
    let payload: ScanPostsPayload = serde_json::from_value(item.payload.clone())
        .map_err(|e| worker_err(format!("invalid scan_posts payload: {e}")))?;
    let scan_id = payload.scan_id;
    let tenant_id = item.tenant_id;

    let scan = scans::get_scan(pool, tenant_id, scan_id)
        .await?
        .ok_or_else(|| worker_err("scan not found"))?;
    if scan.status == "succeeded" {
        return Ok(());
    }

    if scan.cancel_requested_at.is_some() {
        persist::update_scan_progress(
            pool,
            tenant_id,
            scan_id,
            "cancelled",
            "complete",
            scan.progress,
            None,
        )
        .await?;
        return Ok(());
    }

    let user_id = scan.user_id;
    // A retry after a crash re-runs from a clean slate; selection below is
    // deterministic from the scan's post_limit snapshot.
    let mut cleanup = pool.begin().await?;
    let locked: Option<(String, Option<chrono::DateTime<chrono::Utc>>)> = sqlx::query_as(
        "SELECT status, cancel_requested_at FROM scans WHERE tenant_id = $1 AND id = $2 FOR UPDATE",
    )
    .bind(tenant_id)
    .bind(scan_id)
    .fetch_optional(&mut *cleanup)
    .await?;
    let Some((status, cancel_requested_at)) = locked else {
        return Err(worker_err("scan not found"));
    };
    if status == "succeeded" {
        cleanup.commit().await?;
        return Ok(());
    }
    if let Some(owner) = item.lease_owner.as_deref() {
        let held: Option<bool> = sqlx::query_scalar(
            "SELECT true FROM work_items WHERE tenant_id = $1 AND id = $2 AND lease_owner = $3 AND status = 'running' AND (lease_expires_at IS NULL OR lease_expires_at > now()) FOR SHARE",
        )
        .bind(item.tenant_id)
        .bind(item.id)
        .bind(owner)
        .fetch_optional(&mut *cleanup)
        .await?;
        if held.is_none() {
            return Err(worker_err("lost scan lease"));
        }
    }
    if cancel_requested_at.is_some() {
        cleanup.commit().await?;
        persist::update_scan_progress(
            pool,
            tenant_id,
            scan_id,
            "cancelled",
            "complete",
            scan.progress,
            None,
        )
        .await?;
        return Ok(());
    }
    sqlx::query("DELETE FROM flagged_posts WHERE tenant_id = $1 AND scan_id = $2")
        .bind(tenant_id)
        .bind(scan_id)
        .execute(&mut *cleanup)
        .await?;
    cleanup.commit().await?;
    persist::update_scan_progress(pool, tenant_id, scan_id, "running", "scanning", 5, None).await?;

    let mut import_ids = payload.archive_import_ids.clone();
    import_ids.extend(payload.import_ids.iter().copied());
    import_ids.sort();
    import_ids.dedup();
    let enabled_platforms: Vec<String> = crate::auth::catalog::ARCHIVE_ENABLED_PLATFORMS
        .iter()
        .map(|platform| (*platform).to_owned())
        .collect();
    let import_filter: Option<Vec<Uuid>> = (!import_ids.is_empty()).then(|| import_ids.clone());
    let limit: Option<i64> = scan.post_limit.map(i64::from);

    let rows: Vec<ContentRow> = sqlx::query_as(&format!(
        r#"
WITH eligible AS (
  SELECT c.id, c.platform, c.kind, c.authorship, c.content_hmac,
         c.source_logical_id, c.source_revision_id, c.content_created_at,
         count(*) OVER() AS total_eligible
  FROM content_items c
  WHERE c.tenant_id = $1
    AND c.user_id = $2
    AND c.platform = ANY($5::text[])
    AND {SCAN_ELIGIBLE_CONTENT_SQL}
    AND EXISTS (
      SELECT 1
      FROM archive_import_content_items l
      JOIN archive_imports a
        ON a.tenant_id = l.tenant_id AND a.id = l.import_id
      WHERE l.tenant_id = c.tenant_id
        AND l.content_item_id = c.id
        AND a.status = 'ready'
        AND ($3::uuid[] IS NULL OR l.import_id = ANY($3))
    )
),
selected AS (
  SELECT id, platform, kind, authorship, content_hmac,
         source_logical_id, source_revision_id, content_created_at, total_eligible
  FROM eligible
  ORDER BY content_created_at DESC NULLS LAST, source_logical_id ASC NULLS LAST, id ASC
  LIMIT $4
)
SELECT s.id, s.platform, s.kind, s.authorship, c.body, s.content_hmac,
       s.source_logical_id, s.source_revision_id, s.total_eligible
FROM selected s
JOIN content_items c
  ON c.tenant_id = $1 AND c.id = s.id
ORDER BY s.content_created_at DESC NULLS LAST, s.source_logical_id ASC NULLS LAST, s.id ASC
"#
    ))
    .bind(tenant_id)
    .bind(user_id)
    .bind(import_filter)
    .bind(limit)
    .bind(&enabled_platforms)
    .fetch_all(pool)
    .await?;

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
    let context = match snapshot {
        Some((Some(concerns), Some(coming_up))) => RankingContext::new(&concerns, &coming_up),
        _ => {
            let profile = crate::repository::onboarding::get(pool, tenant_id, user_id)
                .await?
                .ok_or_else(|| worker_err("onboarding profile required for scan"))?;
            let context = RankingContext::new(&profile.concerns, &profile.coming_up);
            sqlx::query(
                r#"
UPDATE scans
SET ranking_concerns = $3, ranking_coming_up = $4
WHERE tenant_id = $1 AND id = $2
"#,
            )
            .bind(tenant_id)
            .bind(scan_id)
            .bind(&context.concerns)
            .bind(&context.coming_up)
            .execute(pool)
            .await?;
            context
        }
    };
    let concerns = context.concerns.clone();
    let coming_up = context.coming_up.clone();
    if concerns.is_empty() {
        return Err(worker_err("onboarding concerns empty"));
    }

    let total_eligible = rows.first().map(|row| row.total_eligible).unwrap_or(0);
    let mut normalized = Vec::new();
    for (order, r) in rows.into_iter().enumerate() {
        let Some(auth) = map_authorship(&r.authorship) else {
            continue;
        };
        let text = r.body.unwrap_or_default();
        if text.trim().is_empty() {
            continue;
        }
        let hmac = r.content_hmac.unwrap_or_else(|| {
            let h = sha2::Sha256::digest(text.as_bytes()).to_vec();
            h
        });
        normalized.push(NormalizedRow {
            content_item_id: r.id,
            platform: r.platform,
            kind: if r.kind.is_empty() {
                "post".into()
            } else {
                r.kind
            },
            authorship: auth,
            text,
            content_hmac: hmac,
            source_logical_id: r.source_logical_id.unwrap_or_else(|| r.id.to_string()),
            source_order: order as u64,
        });
    }

    let scanned_post_count = normalized.len() as i64;
    sqlx::query(
        r#"
UPDATE scans
SET scanned_post_count = $3, total_eligible_post_count = $4, updated_at = now()
WHERE tenant_id = $1 AND id = $2
"#,
    )
    .bind(tenant_id)
    .bind(scan_id)
    .bind(scanned_post_count)
    .bind(total_eligible)
    .execute(pool)
    .await?;

    let keys = load_batch_keys()?;
    let key = keys.last().expect("non-empty keys");
    let prompt_hash = provider.prompt_sha256();
    let limits = batch_limits_from_env();
    let batches = pack_batches(&normalized, scan_id, &prompt_hash, key, &limits);

    if batches.is_empty() {
        finish_scan(pool, item, tenant_id, scan_id, user_id, &[]).await?;
        return Ok(());
    }

    let mut all_segments: Vec<SegmentResult> = Vec::new();
    let total = batches.len().max(1);

    for (bi, batch) in batches.iter().enumerate() {
        // cancel check
        let cancel: Option<chrono::DateTime<chrono::Utc>> = sqlx::query_scalar(
            r#"SELECT cancel_requested_at FROM scans WHERE tenant_id = $1 AND id = $2"#,
        )
        .bind(tenant_id)
        .bind(scan_id)
        .fetch_one(pool)
        .await?;
        if cancel.is_some() {
            persist::update_scan_progress(
                pool,
                tenant_id,
                scan_id,
                "cancelled",
                "complete",
                ((bi * 100) / total) as i32,
                None,
            )
            .await?;
            return Ok(());
        }

        let input = ScanBatchInput {
            schema_version: "scan-input.v1".into(),
            policy: ScanPolicy {
                coming_up: coming_up.clone(),
                concerns: concerns.clone(),
            },
            items: batch
                .items
                .iter()
                .map(|it| ScanInputItem {
                    item_index: it.item_index,
                    platform: it.platform.clone(),
                    kind: it.kind.clone(),
                    authorship: it.authorship.as_str().to_string(),
                    text: it.text.clone(),
                })
                .collect(),
        };
        let payload_json = input
            .canonical_json()
            .map_err(|e| worker_err(format!("serialize input: {e}")))?;

        let batch_db_id = persist::insert_batch(
            pool,
            tenant_id,
            scan_id,
            batch.batch_ordinal as i32,
            batch.items.len() as i32,
            Some(&batch.batch_key_id),
            Some(&batch.batch_id),
        )
        .await?;

        match run_batch_with_budget(
            pool,
            tenant_id,
            scan_id,
            batch_db_id,
            provider.as_ref(),
            &input,
            &payload_json,
        )
        .await
        {
            Ok(output) => {
                persist::finish_batch(pool, tenant_id, batch_db_id, "succeeded").await?;
                let by_idx: HashMap<u32, _> =
                    batch.items.iter().map(|i| (i.item_index, i)).collect();
                for r in output.results {
                    let packed = by_idx
                        .get(&r.item_index)
                        .ok_or_else(|| worker_err("internal itemIndex map miss"))?;
                    all_segments.push(SegmentResult {
                        content_item_id: packed.content_item_id,
                        segment_ordinal: packed.segment_ordinal,
                        decision: r.decision.clone(),
                        risk: r.risk.clone(),
                        category: r.category.clone(),
                        confidence: r.confidence,
                        reasons: r
                            .reasons
                            .iter()
                            .map(|x| AggregateReason {
                                code: x.code.clone(),
                                summary: x.summary.clone(),
                            })
                            .collect(),
                        evidence: r
                            .evidence
                            .iter()
                            .map(|x| AggregateEvidence {
                                text: x.text.clone(),
                                supports_reason_code: x.supports_reason_code.clone(),
                            })
                            .collect(),
                    });
                }
            }
            Err(code) => {
                persist::finish_batch(pool, tenant_id, batch_db_id, "failed").await?;
                // Keep the scan running while the work item has retries left;
                // mark_terminal_failure sets failed once the budget is spent.
                persist::update_scan_progress(
                    pool,
                    tenant_id,
                    scan_id,
                    "running",
                    "scanning",
                    ((bi * 100) / total) as i32,
                    Some(&code),
                )
                .await?;
                return Err(worker_err(code));
            }
        }

        let progress = (((bi + 1) * 90) / total) as i32 + 5;
        persist::update_scan_progress(
            pool,
            tenant_id,
            scan_id,
            "running",
            "scanning",
            progress.min(95),
            None,
        )
        .await?;
    }

    persist::update_scan_progress(pool, tenant_id, scan_id, "running", "flagging", 96, None)
        .await?;

    let aggregates = aggregate_source_results(&all_segments);
    let mut flags = Vec::new();
    for a in aggregates {
        if a.decision != "flag" {
            continue;
        }
        let Some(cat) = a.category.clone() else {
            continue;
        };
        let risk = match a.risk.as_str() {
            "high" | "medium" | "low" => a.risk.clone(),
            _ => continue,
        };
        let rank_score = ranking::score(&cat, &context);
        flags.push(FlagInsert {
            content_item_id: a.content_item_id,
            risk_level: risk,
            category: cat,
            rank_score,
            reasons: a
                .reasons
                .into_iter()
                .map(|r| crate::scan::dto::ScanReason {
                    code: r.code,
                    summary: r.summary,
                })
                .collect(),
            evidence: a
                .evidence
                .into_iter()
                .map(|e| crate::scan::dto::ScanEvidence {
                    text: e.text,
                    supports_reason_code: e.supports_reason_code,
                })
                .collect(),
        });
    }

    finish_scan(pool, item, tenant_id, scan_id, user_id, &flags).await?;

    info!(
        %scan_id,
        flags = flags.len(),
        provider = provider.provider_id(),
        "scan_posts completed"
    );
    Ok(())
}

async fn run_batch_with_budget(
    pool: &PgPool,
    tenant_id: Uuid,
    scan_id: Uuid,
    batch_id: Uuid,
    provider: &dyn ScanLlmProvider,
    input: &ScanBatchInput,
    payload_json: &str,
) -> Result<crate::scan::dto::ScanBatchOutput, String> {
    let prompt_version = provider.prompt_version();
    let prompt_hash = provider.prompt_sha256();
    let mut http_calls = 0u32;
    let mut valid_responses = 0u32;
    let mut attempt_no = 0i32;
    let mut backoff_idx = 0usize;
    const BACKOFF_MS: &[u64] = &[1000, 2000, 4000];
    let transport_failure = |attempt_no: i32, code: &str| {
        ModelAttemptRecord::from_failure(
            attempt_no,
            prompt_version,
            &prompt_hash,
            provider.provider_id(),
            provider.provider_id(),
            payload_json,
            code,
            None,
            None,
            None,
            None,
            None,
        )
    };

    loop {
        if http_calls >= MAX_HTTP_CALLS {
            return Err("SCAN_RETRY_EXHAUSTED".into());
        }
        if valid_responses >= MAX_VALID_RESPONSES {
            return Err("SCAN_RETRY_EXHAUSTED".into());
        }

        attempt_no += 1;
        http_calls += 1;
        let request_id = Uuid::new_v4();
        let req = ScanCompletionRequest {
            user_payload_json: payload_json.to_string(),
            request_id,
        };

        match provider.complete(req).await {
            Ok(resp) => {
                valid_responses += 1;
                match parse_and_validate(input, &resp.content_json) {
                    Ok(out) => {
                        let rec = ModelAttemptRecord::from_success(
                            attempt_no,
                            prompt_version,
                            &prompt_hash,
                            &resp.model_id,
                            resp.provider,
                            payload_json,
                            &out,
                            resp.input_tokens,
                            resp.output_tokens,
                            resp.latency_ms,
                            resp.provider_request_id,
                            resp.cost_usd,
                        );
                        persist::record_attempt(pool, tenant_id, scan_id, batch_id, &rec)
                            .await
                            .map_err(|e| e.to_string())?;
                        return Ok(out);
                    }
                    Err(ve) => {
                        let rec = ModelAttemptRecord::from_failure(
                            attempt_no,
                            prompt_version,
                            &prompt_hash,
                            &resp.model_id,
                            resp.provider,
                            payload_json,
                            ve.code,
                            Some(resp.input_tokens),
                            Some(resp.output_tokens),
                            Some(resp.latency_ms),
                            resp.provider_request_id,
                            Some(resp.cost_usd),
                        );
                        persist::record_attempt(pool, tenant_id, scan_id, batch_id, &rec)
                            .await
                            .map_err(|e| e.to_string())?;
                        // One retry if the budget allows another valid response.
                        if valid_responses < MAX_VALID_RESPONSES && http_calls < MAX_HTTP_CALLS {
                            continue;
                        }
                        return Err(ve.code.to_string());
                    }
                }
            }
            Err(err) => {
                let _ = persist::record_attempt(
                    pool,
                    tenant_id,
                    scan_id,
                    batch_id,
                    &transport_failure(attempt_no, err.code()),
                )
                .await;
                if err.is_retryable_transport() && http_calls < MAX_HTTP_CALLS {
                    let mut delay = BACKOFF_MS.get(backoff_idx).copied().unwrap_or(4000);
                    if let ScanLlmError::RateLimited {
                        retry_after_ms: Some(ms),
                    } = &err
                    {
                        delay = (*ms).min(delay.saturating_mul(2)).max(1);
                    }
                    // jitter up to 250ms
                    delay += (request_id.as_u128() % 250) as u64;
                    backoff_idx = (backoff_idx + 1).min(BACKOFF_MS.len().saturating_sub(1));
                    tokio::time::sleep(Duration::from_millis(delay)).await;
                    continue;
                }
                // terminal 4xx or exhausted
                return Err(err.code().into());
            }
        }
    }
}

/// Build the configured scan provider for the worker.
pub fn build_scan_provider() -> AppResult<Arc<dyn ScanLlmProvider>> {
    llm::build_provider_from_env().map_err(|e| worker_err(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_keys_ok() {
        let raw = r#"[{"id":"local_v1","secret":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="}]"#;
        let keys = parse_batch_keys(raw).unwrap();
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0].secret.len(), 32);
    }

    #[test]
    fn parse_keys_reject_dup() {
        let raw = r#"[{"id":"a","secret":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="},{"id":"a","secret":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="}]"#;
        assert!(parse_batch_keys(raw).is_err());
    }
}
