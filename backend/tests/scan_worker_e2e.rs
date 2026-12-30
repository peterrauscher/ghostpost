//! Scan worker e2e with stub provider (requires DATABASE_URL).
mod common;

use common::fixtures;
use ghostpost_backend::config::Config;
use ghostpost_backend::db::migrate;
use ghostpost_backend::jobs::scan_posts;
use ghostpost_backend::scan::llm::stub::StubDeterministicProvider;
use ghostpost_backend::scan::llm::ScanLlmProvider;
use ghostpost_backend::scan::ranking::{self, RankingContext};
use serde_json::json;
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use std::sync::Arc;
use uuid::Uuid;

fn test_env() {
    let _ = dotenvy::from_filename(".env");
    if std::env::var("DATABASE_URL").is_err() {
        std::env::set_var(
            "DATABASE_URL",
            "postgres://ghostpost_migrator:ghostpost_migrator@127.0.0.1:5432/ghostpost",
        );
    }
    if std::env::var("DATABASE_URL_APP").is_err() {
        std::env::set_var(
            "DATABASE_URL_APP",
            "postgres://ghostpost_app:ghostpost_app@127.0.0.1:5432/ghostpost",
        );
    }
    if std::env::var("DATABASE_APP_ROLE").is_err() {
        std::env::set_var("DATABASE_APP_ROLE", "ghostpost_app");
    }
    if std::env::var("GHOSTPOST_ENV").is_err() {
        std::env::set_var("GHOSTPOST_ENV", "development");
    }
    if std::env::var("SCAN_BATCH_HMAC_KEYS").is_err() {
        std::env::set_var(
            "SCAN_BATCH_HMAC_KEYS",
            r#"[{"id":"local_v1","secret":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="}]"#,
        );
    }
    std::env::set_var("SCAN_LLM_PROVIDER", "stub-deterministic");
}

async fn app_pool() -> PgPool {
    test_env();
    let url = std::env::var("DATABASE_URL_APP").expect("DATABASE_URL_APP");
    PgPoolOptions::new()
        .max_connections(5)
        .connect(&url)
        .await
        .expect("connect app pool")
}

async fn ensure_migrated() {
    test_env();
    let config = Config::load_for_migrate().expect("config");
    migrate::run(&config, false).await.expect("migrate");
}

#[tokio::test]
#[ignore]
async fn scan_worker_stub_e2e() {
    ensure_migrated().await;
    let pool = app_pool().await;

    let tenant = fixtures::create_tenant(&pool).await.expect("tenant");
    let user = fixtures::create_user(&pool, tenant.id, None, Some("scan@example.com"), Some("S"))
        .await
        .expect("user");

    fixtures::upsert(
        &pool,
        tenant.id,
        user.id,
        &["college_apps".into()],
        &["negativity".into(), "inappropriate_language".into()],
        &["x".into()],
    )
    .await
    .expect("onboarding");

    let import_id: Uuid = sqlx::query_scalar(
        r#"
INSERT INTO archive_imports (tenant_id, user_id, platform, status)
VALUES ($1, $2, 'x', 'ready')
RETURNING id
"#,
    )
    .bind(tenant.id)
    .bind(user.id)
    .fetch_one(&pool)
    .await
    .expect("import");

    let content_id: Uuid = sqlx::query_scalar(
        r#"
INSERT INTO content_items (
  tenant_id, user_id, platform, kind, authorship, body,
  source_logical_id, source_revision_id, content_hmac
)
VALUES ($1, $2, 'x', 'tweet', 'owner_authored', $3, $4, $4, $5)
RETURNING id
"#,
    )
    .bind(tenant.id)
    .bind(user.id)
    .bind("these people are so dumb and worthless honestly")
    .bind(format!("logical-{}", Uuid::new_v4()))
    .bind(vec![7u8; 32])
    .fetch_one(&pool)
    .await
    .expect("content");

    sqlx::query(
        "INSERT INTO archive_import_content_items(tenant_id,import_id,content_item_id) VALUES($1,$2,$3)",
    )
    .bind(tenant.id)
    .bind(import_id)
    .bind(content_id)
    .execute(&pool)
    .await
    .expect("link");

    let scan = fixtures::create_scan(&pool, tenant.id, user.id)
        .await
        .expect("scan");

    let work = fixtures::enqueue(
        &pool,
        tenant.id,
        Some(user.id),
        "scan_posts",
        json!({"scanId": scan.id, "archiveImportIds": [import_id]}),
        None,
        0,
        3,
    )
    .await
    .expect("enqueue");

    let provider: Arc<dyn ScanLlmProvider> = Arc::new(StubDeterministicProvider);
    scan_posts::handle(&pool, &work, provider)
        .await
        .expect("handle");

    let status: String =
        sqlx::query_scalar("SELECT status FROM scans WHERE tenant_id=$1 AND id=$2")
            .bind(tenant.id)
            .bind(scan.id)
            .fetch_one(&pool)
            .await
            .expect("status");
    assert_eq!(status, "succeeded");

    let stored: (Option<Vec<String>>, Option<Vec<String>>) = sqlx::query_as(
        "SELECT ranking_concerns, ranking_coming_up FROM scans WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant.id)
    .bind(scan.id)
    .fetch_one(&pool)
    .await
    .expect("ranking snapshot");
    assert_eq!(
        stored.0,
        Some(vec![
            "inappropriate_language".to_string(),
            "negativity".to_string()
        ])
    );
    assert_eq!(stored.1, Some(vec!["college_apps".to_string()]));

    let flags: Vec<(String, i32)> = sqlx::query_as(
        "SELECT category, rank_score FROM flagged_posts WHERE tenant_id=$1 AND scan_id=$2",
    )
    .bind(tenant.id)
    .bind(scan.id)
    .fetch_all(&pool)
    .await
    .expect("flags");
    assert!(!flags.is_empty());
    let context = RankingContext::new(&stored.0.unwrap(), &stored.1.unwrap());
    for (category, rank_score) in &flags {
        assert_eq!(
            *rank_score,
            ranking::score(category, &context),
            "stored rank score must use the scan-time context"
        );
    }

    // model_attempts fenced only
    let attempts: Vec<(Option<String>, Option<String>, Option<String>)> = sqlx::query_as(
        r#"
SELECT outcome, request_sha256, result_sha256
FROM model_attempts
WHERE tenant_id=$1 AND scan_id=$2
"#,
    )
    .bind(tenant.id)
    .bind(scan.id)
    .fetch_all(&pool)
    .await
    .expect("attempts");
    assert!(!attempts.is_empty());
    for (outcome, req, res) in &attempts {
        assert!(outcome.is_some());
        assert!(req.as_ref().map(|s| s.len() == 64).unwrap_or(false));
        let _ = res;
    }

    // Ensure no raw prompt columns accidentally populated — just check table columns via attempt row shape
    let cols: Vec<String> = sqlx::query_scalar(
        r#"
SELECT column_name::text FROM information_schema.columns
WHERE table_name='model_attempts'
"#,
    )
    .fetch_all(&pool)
    .await
    .expect("cols");
    for bad in [
        "raw_prompt",
        "raw_completion",
        "prompt_text",
        "completion_text",
    ] {
        assert!(!cols.iter().any(|c| c == bad), "found forbidden col {bad}");
    }
}

#[tokio::test]
#[ignore]
async fn scan_worker_honors_scan_time_context_when_onboarding_changes() {
    ensure_migrated().await;
    let pool = app_pool().await;

    let tenant = fixtures::create_tenant(&pool).await.expect("tenant");
    let user = fixtures::create_user(&pool, tenant.id, None, Some("rank@example.com"), Some("R"))
        .await
        .expect("user");

    // Onboarding changes after the scan was created; the scan snapshot is the
    // context used for classification and persisted rank.
    fixtures::upsert(
        &pool,
        tenant.id,
        user.id,
        &["college_apps".into()],
        &["negativity".into()],
        &["x".into()],
    )
    .await
    .expect("later onboarding");

    let import_id: Uuid = sqlx::query_scalar(
        r#"
INSERT INTO archive_imports (tenant_id, user_id, platform, status)
VALUES ($1, $2, 'x', 'ready')
RETURNING id
"#,
    )
    .bind(tenant.id)
    .bind(user.id)
    .fetch_one(&pool)
    .await
    .expect("import");

    let content_id: Uuid = sqlx::query_scalar(
        r#"
INSERT INTO content_items (
  tenant_id, user_id, platform, kind, authorship, body,
  source_logical_id, source_revision_id, content_hmac
)
VALUES ($1, $2, 'x', 'tweet', 'owner_authored', $3, $4, $4, $5)
RETURNING id
"#,
    )
    .bind(tenant.id)
    .bind(user.id)
    .bind("these people are so dumb and worthless honestly")
    .bind(format!("logical-{}", Uuid::new_v4()))
    .bind(vec![7u8; 32])
    .fetch_one(&pool)
    .await
    .expect("content");

    sqlx::query(
        "INSERT INTO archive_import_content_items(tenant_id,import_id,content_item_id) VALUES($1,$2,$3)",
    )
    .bind(tenant.id)
    .bind(import_id)
    .bind(content_id)
    .execute(&pool)
    .await
    .expect("link");

    let scan = fixtures::create_scan(&pool, tenant.id, user.id)
        .await
        .expect("scan");
    let scan_concerns = vec!["public_image".to_string()];
    let scan_coming_up = vec!["rush".to_string()];
    sqlx::query(
        "UPDATE scans SET ranking_concerns=$3, ranking_coming_up=$4 WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant.id)
    .bind(scan.id)
    .bind(&scan_concerns)
    .bind(&scan_coming_up)
    .execute(&pool)
    .await
    .expect("snapshot");

    let work = fixtures::enqueue(
        &pool,
        tenant.id,
        Some(user.id),
        "scan_posts",
        json!({"scanId": scan.id, "archiveImportIds": [import_id]}),
        None,
        0,
        3,
    )
    .await
    .expect("enqueue");

    let provider: Arc<dyn ScanLlmProvider> = Arc::new(StubDeterministicProvider);
    scan_posts::handle(&pool, &work, provider)
        .await
        .expect("handle");

    let flag: (String, i32) = sqlx::query_as(
        "SELECT category, rank_score FROM flagged_posts WHERE tenant_id=$1 AND scan_id=$2",
    )
    .bind(tenant.id)
    .bind(scan.id)
    .fetch_one(&pool)
    .await
    .expect("flag");
    let context = RankingContext::new(&scan_concerns, &scan_coming_up);
    assert_eq!(flag.0, "public_image");
    assert_eq!(flag.1, ranking::score("public_image", &context));

    let stored: (Option<Vec<String>>, Option<Vec<String>>) = sqlx::query_as(
        "SELECT ranking_concerns, ranking_coming_up FROM scans WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant.id)
    .bind(scan.id)
    .fetch_one(&pool)
    .await
    .expect("stored snapshot");
    assert_eq!(stored, (Some(scan_concerns), Some(scan_coming_up)));
}
