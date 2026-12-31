//! CRO-57: free-beta scan limits, paid unlimited scans, and legacy scans.
mod common;

use async_trait::async_trait;
use axum::http::{Method, StatusCode};
use chrono::{DateTime, Utc};
use common::*;
use ghostpost_backend::error::AppResult;
use ghostpost_backend::jobs::scan_posts;
use ghostpost_backend::scan::llm::stub::StubDeterministicProvider;
use ghostpost_backend::scan::llm::{
    ScanCompletionRequest, ScanCompletionResponse, ScanLlmError, ScanLlmProvider,
};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use uuid::Uuid;

fn scan_worker_env() {
    std::env::set_var(
        "SCAN_BATCH_HMAC_KEYS",
        r#"[{"id":"local_v1","secret":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="}]"#,
    );
    // Keep deterministic bodies tied to one batch per scan in these tests.
    std::env::set_var("SCAN_BATCH_MAX_ITEMS", "1000");
    std::env::set_var("SCAN_BATCH_MAX_TOKENS", "1000000");
    std::env::set_var("SCAN_BATCH_MAX_SCALARS", "100000");
}

struct FlagAllProvider;

#[async_trait]
impl ScanLlmProvider for FlagAllProvider {
    fn provider_id(&self) -> &'static str {
        "flag-all"
    }

    fn prompt_version(&self) -> &'static str {
        "flag-all-v1"
    }

    fn prompt_sha256(&self) -> [u8; 32] {
        [7; 32]
    }

    async fn complete(
        &self,
        req: ScanCompletionRequest,
    ) -> Result<ScanCompletionResponse, ScanLlmError> {
        let value: serde_json::Value =
            serde_json::from_str(&req.user_payload_json).map_err(|_| ScanLlmError::Rejected)?;
        let items = value
            .get("items")
            .and_then(|items| items.as_array())
            .ok_or(ScanLlmError::Rejected)?;
        let results: Vec<serde_json::Value> = items
            .iter()
            .map(|item| {
                let index = item
                    .get("itemIndex")
                    .and_then(|index| index.as_u64())
                    .unwrap_or(0);
                let text = item
                    .get("text")
                    .and_then(|text| text.as_str())
                    .unwrap_or("");
                let evidence: String = text.chars().take(8).collect();
                json!({
                    "itemIndex": index,
                    "decision": "flag",
                    "risk": "low",
                    "category": "negativity",
                    "confidence": 0.75,
                    "reasons": [{"code": "sustained_hostility", "summary": "test flag"}],
                    "evidence": [{"text": evidence, "supportsReasonCode": "sustained_hostility"}]
                })
            })
            .collect();
        let body = json!({"schemaVersion": "scan-output.v1", "results": results});
        let content_json = serde_json::to_string(&body).map_err(|_| ScanLlmError::Rejected)?;
        Ok(ScanCompletionResponse {
            content_json,
            input_tokens: 1,
            output_tokens: 1,
            model_id: "flag-all".into(),
            provider: "flag-all",
            provider_request_id: Some(req.request_id.to_string()),
            latency_ms: 1,
            cost_usd: 0.0,
        })
    }
}

struct FailOnceProvider {
    failed: AtomicBool,
    inner: FlagAllProvider,
}

impl FailOnceProvider {
    fn new() -> Self {
        Self {
            failed: AtomicBool::new(false),
            inner: FlagAllProvider,
        }
    }
}

#[async_trait]
impl ScanLlmProvider for FailOnceProvider {
    fn provider_id(&self) -> &'static str {
        self.inner.provider_id()
    }

    fn prompt_version(&self) -> &'static str {
        self.inner.prompt_version()
    }

    fn prompt_sha256(&self) -> [u8; 32] {
        self.inner.prompt_sha256()
    }

    async fn complete(
        &self,
        req: ScanCompletionRequest,
    ) -> Result<ScanCompletionResponse, ScanLlmError> {
        if !self.failed.swap(true, Ordering::SeqCst) {
            return Err(ScanLlmError::Rejected);
        }
        self.inner.complete(req).await
    }
}

async fn ready_import(pool: &sqlx::PgPool, tenant_id: Uuid, user_id: Uuid, platform: &str) -> Uuid {
    sqlx::query_scalar(
        r#"
INSERT INTO archive_imports (tenant_id, user_id, platform, status)
VALUES ($1, $2, $3, 'ready')
RETURNING id
"#,
    )
    .bind(tenant_id)
    .bind(user_id)
    .bind(platform)
    .fetch_one(pool)
    .await
    .expect("ready import")
}

async fn link_item(pool: &sqlx::PgPool, tenant_id: Uuid, import_id: Uuid, id: Uuid) {
    sqlx::query(
        "INSERT INTO archive_import_content_items(tenant_id, import_id, content_item_id) VALUES ($1, $2, $3)",
    )
    .bind(tenant_id)
    .bind(import_id)
    .bind(id)
    .execute(pool)
    .await
    .expect("link content item");
}

async fn seed_dated_item(
    pool: &sqlx::PgPool,
    tenant_id: Uuid,
    user_id: Uuid,
    platform: &str,
    import_id: Uuid,
    source_id: String,
    body: &str,
    offset_minutes: i32,
) -> Uuid {
    let id: Uuid = sqlx::query_scalar(
        r#"
INSERT INTO content_items (
  tenant_id, user_id, platform, kind, authorship, body,
  source_logical_id, content_created_at
)
VALUES ($1, $2, $3, 'post', 'owner_authored', $4, $5,
        TIMESTAMPTZ '2026-01-01 00:00:00+00' - make_interval(mins => $6))
RETURNING id
"#,
    )
    .bind(tenant_id)
    .bind(user_id)
    .bind(platform)
    .bind(body)
    .bind(source_id)
    .bind(offset_minutes)
    .fetch_one(pool)
    .await
    .expect("dated content item");
    link_item(pool, tenant_id, import_id, id).await;
    id
}

async fn seed_undated_item(
    pool: &sqlx::PgPool,
    tenant_id: Uuid,
    user_id: Uuid,
    platform: &str,
    import_id: Uuid,
    source_id: String,
    body: &str,
) -> Uuid {
    let id: Uuid = sqlx::query_scalar(
        r#"
INSERT INTO content_items (
  tenant_id, user_id, platform, kind, authorship, body,
  source_logical_id, content_created_at
)
VALUES ($1, $2, $3, 'post', 'owner_authored', $4, $5, NULL)
RETURNING id
"#,
    )
    .bind(tenant_id)
    .bind(user_id)
    .bind(platform)
    .bind(body)
    .bind(source_id)
    .fetch_one(pool)
    .await
    .expect("undated content item");
    link_item(pool, tenant_id, import_id, id).await;
    id
}

async fn seed_items(
    pool: &sqlx::PgPool,
    tenant_id: Uuid,
    user_id: Uuid,
    platform: &str,
    import_id: Uuid,
    count: usize,
    start_offset: i32,
    body: &str,
) -> Vec<Uuid> {
    let mut ids = Vec::with_capacity(count);
    for index in 0..count {
        let offset = start_offset + index as i32;
        let id = seed_dated_item(
            pool,
            tenant_id,
            user_id,
            platform,
            import_id,
            format!("logical-{platform}-{offset}"),
            body,
            offset,
        )
        .await;
        ids.push(id);
    }
    ids
}

async fn scan_work_item(
    pool: &sqlx::PgPool,
    tenant_id: Uuid,
    scan_id: Uuid,
) -> ghostpost_backend::repository::work_items::WorkItem {
    let work_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM work_items WHERE tenant_id = $1 AND kind = 'scan_posts' AND dedupe_key = $2",
    )
    .bind(tenant_id)
    .bind(format!("scan_posts:{scan_id}"))
    .fetch_one(pool)
    .await
    .expect("scan work item");
    fixtures::get(pool, tenant_id, work_id)
        .await
        .expect("load scan work item")
        .expect("scan work item exists")
}

async fn run_scan_with_provider_result(
    pool: &sqlx::PgPool,
    tenant_id: Uuid,
    scan_id: Uuid,
    provider: Arc<dyn ScanLlmProvider>,
) -> AppResult<()> {
    let work = scan_work_item(pool, tenant_id, scan_id).await;
    scan_posts::handle(pool, &work, provider).await
}

async fn run_scan_with_provider(
    pool: &sqlx::PgPool,
    tenant_id: Uuid,
    scan_id: Uuid,
    provider: Arc<dyn ScanLlmProvider>,
) {
    run_scan_with_provider_result(pool, tenant_id, scan_id, provider)
        .await
        .expect("scan worker");
}

async fn run_scan(pool: &sqlx::PgPool, tenant_id: Uuid, scan_id: Uuid) {
    run_scan_with_provider(
        pool,
        tenant_id,
        scan_id,
        Arc::new(StubDeterministicProvider),
    )
    .await;
}

async fn tenant_user(pool: &sqlx::PgPool, workos: &str) -> (Uuid, Uuid) {
    let tenant_id: Uuid =
        sqlx::query_scalar("SELECT tenant_id FROM users WHERE workos_user_id = $1")
            .bind(workos)
            .fetch_one(pool)
            .await
            .expect("tenant");
    let user_id: Uuid = sqlx::query_scalar("SELECT id FROM users WHERE workos_user_id = $1")
        .bind(workos)
        .fetch_one(pool)
        .await
        .expect("user");
    (tenant_id, user_id)
}

async fn create_scan_via_api(
    app: &axum::Router,
    jar: &mut CookieJar,
    csrf: &str,
    import_ids: &[Uuid],
) -> (StatusCode, serde_json::Value) {
    let mut headers = web_mutation_headers(csrf);
    headers.push(("idempotency-key", format!("scan-{}", Uuid::new_v4())));
    let response = call(
        app,
        Method::POST,
        "/v1/scans",
        Some(jar),
        &headers,
        Some(json!({ "archiveImportIds": import_ids })),
    )
    .await;
    (response.status, response.json())
}

#[tokio::test]
#[ignore = "requires migrated local Postgres"]
async fn free_beta_scan_checks_100_most_recent_and_surfaces_partial_counts() {
    ensure_migrated().await;
    scan_worker_env();
    let pool = app_pool().await;
    let mock = Arc::new(MockWorkos::new());
    let app = build_app(pool.clone(), mock.clone(), KEY_K1_JSON);

    let mut jar = CookieJar::new();
    let workos = unique_workos_id("scan_limit_free");
    login_web(&app, &mock, &mut jar, &workos).await;
    let (tenant_id, user_id) = tenant_user(&pool, &workos).await;
    fixtures::upsert(
        &pool,
        tenant_id,
        user_id,
        &["college_apps".into()],
        &["negativity".into()],
        &["x".into(), "reddit".into()],
    )
    .await
    .expect("onboarding");

    let x_import = ready_import(&pool, tenant_id, user_id, "x").await;
    let reddit_import = ready_import(&pool, tenant_id, user_id, "reddit").await;
    // 150 eligible items across both imports; newest 100 are offsets 0..99.
    seed_items(
        &pool,
        tenant_id,
        user_id,
        "x",
        x_import,
        90,
        0,
        "flagged candidate post body",
    )
    .await;
    seed_items(
        &pool,
        tenant_id,
        user_id,
        "reddit",
        reddit_import,
        60,
        90,
        "flagged candidate post body",
    )
    .await;

    let csrf = fetch_csrf(&app, &mut jar).await;
    let (status, created) =
        create_scan_via_api(&app, &mut jar, &csrf, &[x_import, reddit_import]).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{created}");
    assert_eq!(created["postLimit"], 100);
    assert!(created["scannedPostCount"].is_null());
    assert!(created["totalEligiblePostCount"].is_null());
    let scan_id = Uuid::parse_str(created["id"].as_str().expect("scan id")).expect("uuid");

    // The scan snapshot stays authoritative even if the plan changes before
    // the worker runs.
    sqlx::query(
        r#"
INSERT INTO entitlement_grants (
  tenant_id, user_id, product_key, grant_source, review_access,
  rescan_limit, platform_limit, post_limit
)
VALUES ($1, $2, 'single', 'test', true, 1, NULL, NULL)
"#,
    )
    .bind(tenant_id)
    .bind(user_id)
    .execute(&pool)
    .await
    .expect("paid grant after scan create");

    run_scan(&pool, tenant_id, scan_id).await;

    sqlx::query(
        "UPDATE entitlement_grants SET revoked_at=now() WHERE tenant_id=$1 AND user_id=$2 AND product_key='single'",
    )
    .bind(tenant_id)
    .bind(user_id)
    .execute(&pool)
    .await
    .expect("revoke paid grant");

    let row: (String, Option<i64>, Option<i64>, Option<i32>) = sqlx::query_as(
        "SELECT status, scanned_post_count, total_eligible_post_count, post_limit FROM scans WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(scan_id)
    .fetch_one(&pool)
    .await
    .expect("scan row");
    assert_eq!(row.0, "succeeded");
    assert_eq!(row.1, Some(100));
    assert_eq!(row.2, Some(150));
    assert_eq!(row.3, Some(100));

    let cutoff: DateTime<Utc> = sqlx::query_scalar(
        r#"
SELECT content_created_at
FROM content_items
WHERE tenant_id = $1
ORDER BY content_created_at DESC
OFFSET 99
LIMIT 1
"#,
    )
    .bind(tenant_id)
    .fetch_one(&pool)
    .await
    .expect("cutoff");
    let flagged_dates: Vec<DateTime<Utc>> = sqlx::query_scalar(
        r#"
SELECT c.content_created_at
FROM flagged_posts f
JOIN content_items c ON c.tenant_id = f.tenant_id AND c.id = f.content_item_id
WHERE f.tenant_id = $1 AND f.scan_id = $2
"#,
    )
    .bind(tenant_id)
    .bind(scan_id)
    .fetch_all(&pool)
    .await
    .expect("flagged dates");
    assert!(
        !flagged_dates.is_empty(),
        "stub should flag some selected posts"
    );
    assert!(
        flagged_dates.iter().all(|date| *date >= cutoff),
        "only the 100 most recent posts may be classified"
    );

    let poll = call(
        &app,
        Method::GET,
        &format!("/v1/scans/{scan_id}"),
        Some(&mut jar),
        &[],
        None,
    )
    .await;
    assert_eq!(poll.status, StatusCode::OK, "{}", poll.text());
    let poll = poll.json();
    assert_eq!(poll["postLimit"], 100);
    assert_eq!(poll["scannedPostCount"], 100);
    assert_eq!(poll["totalEligiblePostCount"], 150);

    let dashboard = call(
        &app,
        Method::GET,
        &format!("/v1/dashboard?scanId={scan_id}"),
        Some(&mut jar),
        &[],
        None,
    )
    .await;
    assert_eq!(dashboard.status, StatusCode::OK, "{}", dashboard.text());
    let dashboard = dashboard.json();
    assert_eq!(dashboard["scannedPostCount"], 100);
    assert_eq!(dashboard["totalEligiblePostCount"], 150);
    let headline = dashboard["auditHeadline"].as_str().expect("headline");
    assert!(
        headline.contains("in the 100 we checked"),
        "partial dashboard headline must describe the checked slice: {headline}"
    );

    let review = call(
        &app,
        Method::GET,
        &format!("/v1/flags?scanId={scan_id}"),
        Some(&mut jar),
        &[],
        None,
    )
    .await;
    assert_eq!(review.status, StatusCode::OK, "{}", review.text());
    let review = review.json();
    assert_eq!(review["scannedPostCount"], 100);
    assert_eq!(review["totalEligiblePostCount"], 150);
    assert_eq!(review["filters"]["all"], flagged_dates.len() as i64);

    // Third platform is rejected with the plan limit explanation.
    let facebook_import = ready_import(&pool, tenant_id, user_id, "facebook").await;
    let (too_many, body) = create_scan_via_api(
        &app,
        &mut jar,
        &csrf,
        &[x_import, reddit_import, facebook_import],
    )
    .await;
    assert_eq!(too_many, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["code"], "PLATFORM_LIMIT_EXCEEDED");
}

#[tokio::test]
#[ignore = "requires migrated local Postgres"]
async fn paid_plan_scans_all_eligible_posts_and_all_platforms() {
    ensure_migrated().await;
    scan_worker_env();
    let pool = app_pool().await;
    let mock = Arc::new(MockWorkos::new());
    let app = build_app(pool.clone(), mock.clone(), KEY_K1_JSON);

    let mut jar = CookieJar::new();
    let workos = unique_workos_id("scan_limit_paid");
    login_web(&app, &mock, &mut jar, &workos).await;
    let (tenant_id, user_id) = tenant_user(&pool, &workos).await;
    fixtures::upsert(
        &pool,
        tenant_id,
        user_id,
        &["college_apps".into()],
        &["negativity".into()],
        &["x".into(), "reddit".into(), "facebook".into()],
    )
    .await
    .expect("onboarding");

    sqlx::query(
        r#"
INSERT INTO entitlement_grants (
  tenant_id, user_id, product_key, grant_source, review_access,
  rescan_limit, platform_limit, post_limit
)
VALUES ($1, $2, 'single', 'test', true, 1, NULL, NULL)
"#,
    )
    .bind(tenant_id)
    .bind(user_id)
    .execute(&pool)
    .await
    .expect("paid grant");

    let ent = call(
        &app,
        Method::GET,
        "/v1/me/entitlement",
        Some(&mut jar),
        &[],
        None,
    )
    .await;
    assert_eq!(ent.status, StatusCode::OK, "{}", ent.text());
    let ent = ent.json();
    assert_eq!(ent["productId"], "single");
    assert!(ent["capabilities"]["platformLimit"].is_null());
    assert!(ent["capabilities"]["postLimit"].is_null());

    let x_import = ready_import(&pool, tenant_id, user_id, "x").await;
    let reddit_import = ready_import(&pool, tenant_id, user_id, "reddit").await;
    let facebook_import = ready_import(&pool, tenant_id, user_id, "facebook").await;
    seed_items(
        &pool,
        tenant_id,
        user_id,
        "x",
        x_import,
        100,
        0,
        "flagged candidate post body",
    )
    .await;
    seed_items(
        &pool,
        tenant_id,
        user_id,
        "reddit",
        reddit_import,
        50,
        100,
        "flagged candidate post body",
    )
    .await;

    let csrf = fetch_csrf(&app, &mut jar).await;
    let (status, created) = create_scan_via_api(
        &app,
        &mut jar,
        &csrf,
        &[x_import, reddit_import, facebook_import],
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{created}");
    assert!(created["postLimit"].is_null());
    let scan_id = Uuid::parse_str(created["id"].as_str().expect("scan id")).expect("uuid");

    run_scan(&pool, tenant_id, scan_id).await;

    let row: (String, Option<i64>, Option<i64>, Option<i32>) = sqlx::query_as(
        "SELECT status, scanned_post_count, total_eligible_post_count, post_limit FROM scans WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(scan_id)
    .fetch_one(&pool)
    .await
    .expect("scan row");
    assert_eq!(row.0, "succeeded");
    assert_eq!(row.1, Some(150));
    assert_eq!(row.2, Some(150));
    assert_eq!(row.3, None);

    let dashboard = call(
        &app,
        Method::GET,
        &format!("/v1/dashboard?scanId={scan_id}"),
        Some(&mut jar),
        &[],
        None,
    )
    .await;
    assert_eq!(dashboard.status, StatusCode::OK, "{}", dashboard.text());
    let dashboard = dashboard.json();
    assert_eq!(dashboard["scannedPostCount"], 150);
    assert_eq!(dashboard["totalEligiblePostCount"], 150);
    let headline = dashboard["auditHeadline"].as_str().expect("headline");
    assert!(
        !headline.contains("we checked"),
        "a complete scan must not read as partial: {headline}"
    );

    let review = call(
        &app,
        Method::GET,
        &format!("/v1/flags?scanId={scan_id}"),
        Some(&mut jar),
        &[],
        None,
    )
    .await;
    assert_eq!(review.status, StatusCode::OK, "{}", review.text());
    let review = review.json();
    assert_eq!(review["scannedPostCount"], 150);
    assert_eq!(review["totalEligiblePostCount"], 150);

    // The single-scan grant is now exhausted; the user keeps free beta access.
    let fallback = call(
        &app,
        Method::GET,
        "/v1/me/entitlement",
        Some(&mut jar),
        &[],
        None,
    )
    .await;
    assert_eq!(fallback.status, StatusCode::OK, "{}", fallback.text());
    let fallback = fallback.json();
    assert_eq!(fallback["productId"], "free_beta");
    assert_eq!(fallback["capabilities"]["platformLimit"], 2);
    assert_eq!(fallback["capabilities"]["postLimit"], 100);

    // An unused paid grant still takes precedence over free beta.
    sqlx::query(
        r#"
INSERT INTO entitlement_grants (
  tenant_id, user_id, product_key, grant_source, review_access,
  rescan_limit, platform_limit, post_limit
)
VALUES ($1, $2, 'thirtyDay', 'test', true, 1, NULL, NULL)
"#,
    )
    .bind(tenant_id)
    .bind(user_id)
    .execute(&pool)
    .await
    .expect("thirty day grant");
    let paid = call(
        &app,
        Method::GET,
        "/v1/me/entitlement",
        Some(&mut jar),
        &[],
        None,
    )
    .await;
    assert_eq!(paid.status, StatusCode::OK, "{}", paid.text());
    let paid = paid.json();
    assert_eq!(paid["productId"], "thirtyDay");
    assert!(paid["capabilities"]["platformLimit"].is_null());
    assert!(paid["capabilities"]["postLimit"].is_null());
}

async fn flag_ids(pool: &sqlx::PgPool, tenant_id: Uuid, scan_id: Uuid) -> HashSet<Uuid> {
    sqlx::query_scalar(
        "SELECT content_item_id FROM flagged_posts WHERE tenant_id=$1 AND scan_id=$2",
    )
    .bind(tenant_id)
    .bind(scan_id)
    .fetch_all(pool)
    .await
    .expect("flagged ids")
    .into_iter()
    .collect()
}

async fn create_free_beta_scan(
    pool: &sqlx::PgPool,
    app: &axum::Router,
    jar: &mut CookieJar,
    workos: &str,
) -> (Uuid, Uuid, String) {
    let (tenant_id, user_id) = tenant_user(pool, workos).await;
    fixtures::upsert(
        pool,
        tenant_id,
        user_id,
        &["college_apps".into()],
        &["negativity".into()],
        &["x".into(), "reddit".into()],
    )
    .await
    .expect("onboarding");
    let csrf = fetch_csrf(app, jar).await;
    (tenant_id, user_id, csrf)
}

#[tokio::test]
#[ignore = "requires migrated local Postgres"]
async fn free_beta_boundary_at_100_and_101_posts_with_no_flags() {
    ensure_migrated().await;
    scan_worker_env();
    let pool = app_pool().await;
    let mock = Arc::new(MockWorkos::new());
    let app = build_app(pool.clone(), mock.clone(), KEY_K1_JSON);

    let mut jar = CookieJar::new();
    let workos = unique_workos_id("scan_limit_boundary");
    login_web(&app, &mock, &mut jar, &workos).await;
    let (tenant_id, user_id, csrf) = create_free_beta_scan(&pool, &app, &mut jar, &workos).await;

    let x_import = ready_import(&pool, tenant_id, user_id, "x").await;
    seed_items(&pool, tenant_id, user_id, "x", x_import, 100, 0, "ok").await;

    let (status, created) = create_scan_via_api(&app, &mut jar, &csrf, &[x_import]).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{created}");
    let first_scan = Uuid::parse_str(created["id"].as_str().expect("scan id")).expect("uuid");
    run_scan(&pool, tenant_id, first_scan).await;

    let first = call(
        &app,
        Method::GET,
        &format!("/v1/dashboard?scanId={first_scan}"),
        Some(&mut jar),
        &[],
        None,
    )
    .await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.text());
    let first = first.json();
    assert_eq!(first["scannedPostCount"], 100);
    assert_eq!(first["totalEligiblePostCount"], 100);
    assert!(!first["auditHeadline"]
        .as_str()
        .expect("headline")
        .contains("we checked"));
    assert_eq!(first["risk"]["level"], "none");
    assert!(first["flaggedPreview"].as_array().unwrap().is_empty());

    let first_review = call(
        &app,
        Method::GET,
        &format!("/v1/flags?scanId={first_scan}"),
        Some(&mut jar),
        &[],
        None,
    )
    .await;
    assert_eq!(
        first_review.status,
        StatusCode::OK,
        "{}",
        first_review.text()
    );
    let first_review = first_review.json();
    assert_eq!(first_review["scannedPostCount"], 100);
    assert_eq!(first_review["totalEligiblePostCount"], 100);
    assert!(first_review["posts"].as_array().unwrap().is_empty());

    let reddit_import = ready_import(&pool, tenant_id, user_id, "reddit").await;
    seed_items(
        &pool,
        tenant_id,
        user_id,
        "reddit",
        reddit_import,
        1,
        100,
        "ok",
    )
    .await;

    let (status, created) =
        create_scan_via_api(&app, &mut jar, &csrf, &[x_import, reddit_import]).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{created}");
    assert_eq!(created["postLimit"], 100);
    let second_scan = Uuid::parse_str(created["id"].as_str().expect("scan id")).expect("uuid");
    run_scan(&pool, tenant_id, second_scan).await;

    let second = call(
        &app,
        Method::GET,
        &format!("/v1/dashboard?scanId={second_scan}"),
        Some(&mut jar),
        &[],
        None,
    )
    .await;
    assert_eq!(second.status, StatusCode::OK, "{}", second.text());
    let second = second.json();
    assert_eq!(second["scannedPostCount"], 100);
    assert_eq!(second["totalEligiblePostCount"], 101);
    let headline = second["auditHeadline"].as_str().expect("headline");
    assert_eq!(headline, "no flagged posts in the 100 we checked");
    assert_eq!(second["risk"]["level"], "none");
    assert!(second["flaggedPreview"].as_array().unwrap().is_empty());

    let second_review = call(
        &app,
        Method::GET,
        &format!("/v1/flags?scanId={second_scan}"),
        Some(&mut jar),
        &[],
        None,
    )
    .await;
    assert_eq!(
        second_review.status,
        StatusCode::OK,
        "{}",
        second_review.text()
    );
    let second_review = second_review.json();
    assert_eq!(second_review["scannedPostCount"], 100);
    assert_eq!(second_review["totalEligiblePostCount"], 101);
    assert!(second_review["posts"].as_array().unwrap().is_empty());

    // The capped rescan becomes the default dashboard scan.
    let default_dashboard = call(
        &app,
        Method::GET,
        "/v1/dashboard",
        Some(&mut jar),
        &[],
        None,
    )
    .await;
    assert_eq!(
        default_dashboard.status,
        StatusCode::OK,
        "{}",
        default_dashboard.text()
    );
    let default_dashboard = default_dashboard.json();
    assert_eq!(default_dashboard["scannedPostCount"], 100);
    assert_eq!(default_dashboard["totalEligiblePostCount"], 101);
}

#[tokio::test]
#[ignore = "requires migrated local Postgres"]
async fn undated_posts_sort_last_and_retry_and_rescan_pick_same_posts() {
    ensure_migrated().await;
    scan_worker_env();
    let pool = app_pool().await;
    let mock = Arc::new(MockWorkos::new());
    let app = build_app(pool.clone(), mock.clone(), KEY_K1_JSON);

    let mut jar = CookieJar::new();
    let workos = unique_workos_id("scan_limit_undated");
    login_web(&app, &mock, &mut jar, &workos).await;
    let (tenant_id, user_id, csrf) = create_free_beta_scan(&pool, &app, &mut jar, &workos).await;
    let import = ready_import(&pool, tenant_id, user_id, "x").await;

    // 50 dated posts occupy orders 0..49; the newest 50 of 60 undated posts
    // occupy orders 50..99 by source_logical_id, and the last 10 are excluded.
    let mut expected = HashSet::new();
    for index in 0..50 {
        let id = seed_dated_item(
            &pool,
            tenant_id,
            user_id,
            "x",
            import,
            format!("dated-{index:03}"),
            "selected post candidate",
            index,
        )
        .await;
        expected.insert(id);
    }

    let mut undated = HashMap::new();
    for index in (0..60).rev() {
        let id = seed_undated_item(
            &pool,
            tenant_id,
            user_id,
            "x",
            import,
            format!("undated-{index:03}"),
            "selected post candidate",
        )
        .await;
        undated.insert(index, id);
    }
    for index in 0..50 {
        expected.insert(undated[&index]);
    }

    let (status, created) = create_scan_via_api(&app, &mut jar, &csrf, &[import]).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{created}");
    let first_scan = Uuid::parse_str(created["id"].as_str().expect("scan id")).expect("uuid");
    let provider: Arc<dyn ScanLlmProvider> = Arc::new(FailOnceProvider::new());
    assert!(
        run_scan_with_provider_result(&pool, tenant_id, first_scan, provider.clone())
            .await
            .is_err()
    );
    let failed_state: (String, Option<String>) =
        sqlx::query_as("SELECT status, error_code FROM scans WHERE tenant_id=$1 AND id=$2")
            .bind(tenant_id)
            .bind(first_scan)
            .fetch_one(&pool)
            .await
            .expect("failed scan state");
    assert_eq!(failed_state.0, "running");
    assert!(failed_state.1.is_some());
    assert!(flag_ids(&pool, tenant_id, first_scan).await.is_empty());

    // Retry after the partial failure uses the same snapshot and selection.
    run_scan_with_provider(&pool, tenant_id, first_scan, provider.clone()).await;
    assert_eq!(flag_ids(&pool, tenant_id, first_scan).await, expected);
    let counts: (String, Option<i64>, Option<i64>) = sqlx::query_as(
        "SELECT status, scanned_post_count, total_eligible_post_count FROM scans WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(first_scan)
    .fetch_one(&pool)
    .await
    .expect("retry counts");
    assert_eq!(counts, ("succeeded".into(), Some(100), Some(110)));
    let attempts: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM model_attempts WHERE tenant_id=$1 AND scan_id=$2",
    )
    .bind(tenant_id)
    .bind(first_scan)
    .fetch_one(&pool)
    .await
    .expect("attempt history");
    assert!(attempts >= 2);
    assert_eq!(flag_ids(&pool, tenant_id, first_scan).await.len(), 100);

    // Rescanning the same archives picks the same posts and keeps the old flags.
    let (status, created) = create_scan_via_api(&app, &mut jar, &csrf, &[import]).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{created}");
    let second_scan = Uuid::parse_str(created["id"].as_str().expect("scan id")).expect("uuid");
    run_scan_with_provider(&pool, tenant_id, second_scan, provider.clone()).await;
    assert_eq!(flag_ids(&pool, tenant_id, second_scan).await, expected);
    assert_eq!(flag_ids(&pool, tenant_id, first_scan).await.len(), 100);
}

#[tokio::test]
#[ignore = "requires migrated local Postgres"]
async fn expired_or_revoked_paid_grants_and_null_free_beta_limits_fall_back_to_free_beta() {
    ensure_migrated().await;
    let pool = app_pool().await;
    let mock = Arc::new(MockWorkos::new());
    let app = build_app(pool.clone(), mock.clone(), KEY_K1_JSON);

    let mut jar = CookieJar::new();
    let workos = unique_workos_id("scan_limit_fallback");
    login_web(&app, &mock, &mut jar, &workos).await;
    let (tenant_id, user_id) = tenant_user(&pool, &workos).await;

    sqlx::query(
        "UPDATE entitlement_grants SET platform_limit=NULL, post_limit=NULL WHERE tenant_id=$1 AND user_id=$2 AND product_key='free_beta'",
    )
    .bind(tenant_id)
    .bind(user_id)
    .execute(&pool)
    .await
    .expect("null free beta limits");
    sqlx::query(
        r#"
INSERT INTO entitlement_grants (
  tenant_id, user_id, product_key, grant_source, review_access,
  rescan_limit, platform_limit, post_limit, valid_from, valid_until
)
VALUES ($1, $2, 'single', 'test', true, 1, NULL, NULL, now() - interval '2 days', now() - interval '1 hour')
"#,
    )
    .bind(tenant_id)
    .bind(user_id)
    .execute(&pool)
    .await
    .expect("expired paid grant");
    sqlx::query(
        r#"
INSERT INTO entitlement_grants (
  tenant_id, user_id, product_key, grant_source, review_access,
  rescan_limit, platform_limit, post_limit, valid_from, revoked_at
)
VALUES ($1, $2, 'sevenDay', 'test', true, 1, NULL, NULL, now() - interval '2 days', now())
"#,
    )
    .bind(tenant_id)
    .bind(user_id)
    .execute(&pool)
    .await
    .expect("revoked paid grant");

    let ent = call(
        &app,
        Method::GET,
        "/v1/me/entitlement",
        Some(&mut jar),
        &[],
        None,
    )
    .await;
    assert_eq!(ent.status, StatusCode::OK, "{}", ent.text());
    let ent = ent.json();
    assert_eq!(ent["productId"], "free_beta");
    assert_eq!(ent["capabilities"]["platformLimit"], 2);
    assert_eq!(ent["capabilities"]["postLimit"], 100);

    let import = ready_import(&pool, tenant_id, user_id, "x").await;
    let csrf = fetch_csrf(&app, &mut jar).await;
    let (status, created) = create_scan_via_api(&app, &mut jar, &csrf, &[import]).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{created}");
    assert_eq!(created["postLimit"], 100);
}

async fn x_coverage(app: &axum::Router, jar: &mut CookieJar) -> Value {
    let response = call(app, Method::GET, "/v1/coverage", Some(jar), &[], None).await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.text());
    response.json()["platforms"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["platform"] == "x")
        .cloned()
        .expect("x coverage")
}

#[tokio::test]
#[ignore = "requires migrated local Postgres"]
async fn scan_and_coverage_share_eligibility_and_skipped_rows_do_not_count() {
    ensure_migrated().await;
    scan_worker_env();
    let pool = app_pool().await;
    let mock = Arc::new(MockWorkos::new());
    let app = build_app(pool.clone(), mock.clone(), KEY_K1_JSON);

    // Paid scan: 10 real posts plus 5 whitespace-only rows that Rust trim()
    // would skip. The skipped rows must not count or use a slot.
    let mut paid_jar = CookieJar::new();
    let paid_workos = unique_workos_id("scan_limit_eligible_paid");
    login_web(&app, &mock, &mut paid_jar, &paid_workos).await;
    let (paid_tenant, paid_user) = tenant_user(&pool, &paid_workos).await;
    fixtures::upsert(
        &pool,
        paid_tenant,
        paid_user,
        &["college_apps".into()],
        &["negativity".into()],
        &["x".into()],
    )
    .await
    .expect("paid onboarding");
    sqlx::query(
        r#"
INSERT INTO entitlement_grants (
  tenant_id, user_id, product_key, grant_source, review_access,
  rescan_limit, platform_limit, post_limit
)
VALUES ($1, $2, 'single', 'test', true, 1, NULL, NULL)
"#,
    )
    .bind(paid_tenant)
    .bind(paid_user)
    .execute(&pool)
    .await
    .expect("paid grant");
    let paid_import = ready_import(&pool, paid_tenant, paid_user, "x").await;
    for index in 0..10 {
        seed_dated_item(
            &pool,
            paid_tenant,
            paid_user,
            "x",
            paid_import,
            format!("paid-valid-{index:03}"),
            "ok",
            index,
        )
        .await;
    }
    for (index, body) in ["", "   ", "\t\n", "\u{00A0}", "\u{2003}"]
        .iter()
        .enumerate()
    {
        seed_dated_item(
            &pool,
            paid_tenant,
            paid_user,
            "x",
            paid_import,
            format!("paid-skipped-{index:03}"),
            body,
            -1 - index as i32,
        )
        .await;
    }
    let paid_coverage = x_coverage(&app, &mut paid_jar).await;
    assert_eq!(paid_coverage["itemCount"], 15);
    assert_eq!(paid_coverage["eligibleCount"], 10);

    let paid_csrf = fetch_csrf(&app, &mut paid_jar).await;
    let (status, created) =
        create_scan_via_api(&app, &mut paid_jar, &paid_csrf, &[paid_import]).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{created}");
    assert!(created["postLimit"].is_null());
    let paid_scan = Uuid::parse_str(created["id"].as_str().expect("scan id")).expect("uuid");
    run_scan(&pool, paid_tenant, paid_scan).await;
    let paid_counts: (Option<i64>, Option<i64>) = sqlx::query_as(
        "SELECT scanned_post_count, total_eligible_post_count FROM scans WHERE tenant_id=$1 AND id=$2",
    )
    .bind(paid_tenant)
    .bind(paid_scan)
    .fetch_one(&pool)
    .await
    .expect("paid scan counts");
    assert_eq!(paid_counts, (Some(10), Some(10)));
    assert_eq!(paid_coverage["eligibleCount"], 10);
    let paid_dashboard = call(
        &app,
        Method::GET,
        &format!("/v1/dashboard?scanId={paid_scan}"),
        Some(&mut paid_jar),
        &[],
        None,
    )
    .await;
    assert_eq!(
        paid_dashboard.status,
        StatusCode::OK,
        "{}",
        paid_dashboard.text()
    );
    let paid_dashboard = paid_dashboard.json();
    let paid_headline = paid_dashboard["auditHeadline"].as_str().expect("headline");
    assert!(!paid_headline.contains("we checked"), "{paid_headline}");
    assert_eq!(paid_dashboard["risk"]["level"], "none");
    let paid_review = call(
        &app,
        Method::GET,
        &format!("/v1/flags?scanId={paid_scan}"),
        Some(&mut paid_jar),
        &[],
        None,
    )
    .await;
    assert_eq!(paid_review.status, StatusCode::OK, "{}", paid_review.text());
    let paid_review = paid_review.json();
    assert_eq!(paid_review["scannedPostCount"], 10);
    assert_eq!(paid_review["totalEligiblePostCount"], 10);

    // Free scan: 105 real posts plus 5 skipped rows. It checks 100 real posts
    // and reports 105 eligible, matching coverage's eligibleCount.
    let mut free_jar = CookieJar::new();
    let free_workos = unique_workos_id("scan_limit_eligible_free");
    login_web(&app, &mock, &mut free_jar, &free_workos).await;
    let (free_tenant, free_user, free_csrf) =
        create_free_beta_scan(&pool, &app, &mut free_jar, &free_workos).await;
    let free_import = ready_import(&pool, free_tenant, free_user, "x").await;
    for index in 0..105 {
        seed_dated_item(
            &pool,
            free_tenant,
            free_user,
            "x",
            free_import,
            format!("free-valid-{index:03}"),
            "ok",
            index,
        )
        .await;
    }
    for (index, body) in ["", "   ", "\t\n", "\u{00A0}", "\u{2003}"]
        .iter()
        .enumerate()
    {
        seed_dated_item(
            &pool,
            free_tenant,
            free_user,
            "x",
            free_import,
            format!("free-skipped-{index:03}"),
            body,
            -1 - index as i32,
        )
        .await;
    }
    let free_coverage = x_coverage(&app, &mut free_jar).await;
    assert_eq!(free_coverage["itemCount"], 110);
    assert_eq!(free_coverage["eligibleCount"], 105);
    let (status, created) =
        create_scan_via_api(&app, &mut free_jar, &free_csrf, &[free_import]).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{created}");
    assert_eq!(created["postLimit"], 100);
    let free_scan = Uuid::parse_str(created["id"].as_str().expect("scan id")).expect("uuid");
    run_scan(&pool, free_tenant, free_scan).await;
    let free_counts: (Option<i64>, Option<i64>) = sqlx::query_as(
        "SELECT scanned_post_count, total_eligible_post_count FROM scans WHERE tenant_id=$1 AND id=$2",
    )
    .bind(free_tenant)
    .bind(free_scan)
    .fetch_one(&pool)
    .await
    .expect("free scan counts");
    assert_eq!(free_counts, (Some(100), Some(105)));
    assert_eq!(free_coverage["eligibleCount"], 105);
}
