//! CRO-31: coverage counts readable ready items, dates and tenant isolation;
//! review dates never fall back to the import timestamp.
mod common;

use axum::http::{Method, StatusCode};
use common::fixtures;
use common::*;
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

async fn user_ids(pool: &sqlx::PgPool, workos: &str) -> (Uuid, Uuid) {
    let tenant_id =
        sqlx::query_scalar::<_, Uuid>("SELECT tenant_id FROM users WHERE workos_user_id = $1")
            .bind(workos)
            .fetch_one(pool)
            .await
            .unwrap();
    let user_id = sqlx::query_scalar::<_, Uuid>("SELECT id FROM users WHERE workos_user_id = $1")
        .bind(workos)
        .fetch_one(pool)
        .await
        .unwrap();
    (tenant_id, user_id)
}

async fn insert_import(
    pool: &sqlx::PgPool,
    tenant_id: Uuid,
    user_id: Uuid,
    platform: &str,
    status: &str,
) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO archive_imports(tenant_id,user_id,platform,status) VALUES($1,$2,$3,$4) RETURNING id",
    )
    .bind(tenant_id)
    .bind(user_id)
    .bind(platform)
    .bind(status)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[allow(clippy::too_many_arguments)]
async fn insert_content(
    pool: &sqlx::PgPool,
    tenant_id: Uuid,
    user_id: Uuid,
    platform: &str,
    body: Option<&str>,
    state: Option<&str>,
    content_created_at: Option<&str>,
    purged_at: Option<&str>,
    deletion_pending_at: Option<&str>,
) -> Uuid {
    sqlx::query_scalar(
        r#"
INSERT INTO content_items (
  tenant_id, user_id, platform, kind, authorship, body,
  source_logical_id, source_revision_id, content_state,
  content_created_at, purged_at, deletion_pending_at
)
VALUES ($1, $2, $3, 'post', 'owner_authored', $4, $5, $5, $6, $7::timestamptz, $8::timestamptz, $9::timestamptz)
RETURNING id
"#,
    )
    .bind(tenant_id)
    .bind(user_id)
    .bind(platform)
    .bind(body)
    .bind(format!("item-{}", Uuid::new_v4()))
    .bind(state)
    .bind(content_created_at)
    .bind(purged_at)
    .bind(deletion_pending_at)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn link(pool: &sqlx::PgPool, tenant_id: Uuid, import_id: Uuid, content_id: Uuid) {
    sqlx::query(
        "INSERT INTO archive_import_content_items(tenant_id,import_id,content_item_id) VALUES($1,$2,$3)",
    )
    .bind(tenant_id)
    .bind(import_id)
    .bind(content_id)
    .execute(pool)
    .await
    .unwrap();
}

fn platform<'a>(body: &'a serde_json::Value, id: &str) -> &'a serde_json::Value {
    body["platforms"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["platform"] == id)
        .unwrap_or_else(|| panic!("missing platform {id} in {body}"))
}

#[tokio::test]
async fn coverage_counts_distinct_readable_ready_items_and_isolates_tenants() {
    ensure_migrated().await;
    let pool = app_pool().await;
    let mock = Arc::new(MockWorkos::new());
    let app = build_app(pool.clone(), mock.clone(), KEY_K1_JSON);

    let workos_a = unique_workos_id("coverage-a");
    let workos_b = unique_workos_id("coverage-b");
    let (_, token_a) = login_native(&app, &mock, &workos_a).await;
    let (_, token_b) = login_native(&app, &mock, &workos_b).await;
    let (tenant_a, user_a) = user_ids(&pool, &workos_a).await;
    let (tenant_b, user_b) = user_ids(&pool, &workos_b).await;

    let a_x1 = insert_import(&pool, tenant_a, user_a, "x", "ready").await;
    let a_x2 = insert_import(&pool, tenant_a, user_a, "x", "ready").await;
    let a_r1 = insert_import(&pool, tenant_a, user_a, "reddit", "ready").await;
    let a_deleted = insert_import(&pool, tenant_a, user_a, "x", "deleted").await;
    let a_cancelled = insert_import(&pool, tenant_a, user_a, "x", "cancelled").await;
    sqlx::query("UPDATE archive_imports SET coverage_gaps=ARRAY['x_notes_missing'] WHERE tenant_id=$1 AND id=$2")
        .bind(tenant_a)
        .bind(a_x1)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE archive_imports SET coverage_gaps=ARRAY[]::text[] WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_a)
    .bind(a_x2)
    .execute(&pool)
    .await
    .unwrap();

    let shared = insert_content(
        &pool,
        tenant_a,
        user_a,
        "x",
        Some("shared readable"),
        Some("active"),
        Some("2014-05-01T00:00:00Z"),
        None,
        None,
    )
    .await;
    link(&pool, tenant_a, a_x1, shared).await;
    link(&pool, tenant_a, a_x2, shared).await;
    let undated = insert_content(
        &pool,
        tenant_a,
        user_a,
        "x",
        Some("undated readable"),
        Some("active"),
        None,
        None,
        None,
    )
    .await;
    link(&pool, tenant_a, a_x1, undated).await;
    let tombstone = insert_content(
        &pool,
        tenant_a,
        user_a,
        "x",
        None,
        Some("deleted"),
        Some("2015-01-01T00:00:00Z"),
        None,
        None,
    )
    .await;
    link(&pool, tenant_a, a_x1, tombstone).await;
    let deleted_only = insert_content(
        &pool,
        tenant_a,
        user_a,
        "x",
        Some("deleted import"),
        Some("active"),
        Some("2016-01-01T00:00:00Z"),
        None,
        None,
    )
    .await;
    link(&pool, tenant_a, a_deleted, deleted_only).await;
    let cancelled_only = insert_content(
        &pool,
        tenant_a,
        user_a,
        "x",
        Some("cancelled import"),
        Some("active"),
        Some("2016-01-01T00:00:00Z"),
        None,
        None,
    )
    .await;
    link(&pool, tenant_a, a_cancelled, cancelled_only).await;
    let purged = insert_content(
        &pool,
        tenant_a,
        user_a,
        "x",
        Some("purged"),
        Some("active"),
        Some("2017-01-01T00:00:00Z"),
        Some("2026-01-01T00:00:00Z"),
        None,
    )
    .await;
    link(&pool, tenant_a, a_x1, purged).await;
    let pending = insert_content(
        &pool,
        tenant_a,
        user_a,
        "x",
        Some("pending delete"),
        Some("active"),
        Some("2017-01-01T00:00:00Z"),
        None,
        Some("2026-01-01T00:00:00Z"),
    )
    .await;
    link(&pool, tenant_a, a_x1, pending).await;
    let reddit = insert_content(
        &pool,
        tenant_a,
        user_a,
        "reddit",
        Some("reddit readable"),
        Some("active"),
        Some("2020-01-02T03:04:05Z"),
        None,
        None,
    )
    .await;
    link(&pool, tenant_a, a_r1, reddit).await;
    let _unlinked = insert_content(
        &pool,
        tenant_a,
        user_a,
        "x",
        Some("no ready link"),
        Some("active"),
        Some("2018-01-01T00:00:00Z"),
        None,
        None,
    )
    .await;

    let b_x = insert_import(&pool, tenant_b, user_b, "x", "ready").await;
    let b_item = insert_content(
        &pool,
        tenant_b,
        user_b,
        "x",
        Some("other tenant"),
        Some("active"),
        Some("2021-06-01T00:00:00Z"),
        None,
        None,
    )
    .await;
    link(&pool, tenant_b, b_x, b_item).await;

    let unauth = call(&app, Method::GET, "/v1/coverage", None, &[], None).await;
    assert_eq!(unauth.status, StatusCode::UNAUTHORIZED);

    let a = call(
        &app,
        Method::GET,
        "/v1/coverage",
        None,
        &bearer_headers(&token_a),
        None,
    )
    .await;
    assert_eq!(a.status, StatusCode::OK, "{}", a.text());
    let a_body = a.json();
    assert_eq!(a_body["platforms"].as_array().unwrap().len(), 2);
    let a_x = platform(&a_body, "x");
    assert_eq!(a_x["itemCount"], 2, "distinct readable ready items only");
    assert_eq!(a_x["eligibleCount"], 2);
    assert_eq!(a_x["undatedCount"], 1);
    assert_eq!(a_x["earliest"], "2014-05-01T00:00:00Z");
    assert_eq!(a_x["latest"], "2014-05-01T00:00:00Z");
    let a_gaps: Vec<&str> = a_x["gaps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap())
        .collect();
    assert!(
        a_gaps.is_empty(),
        "a complete ready import closes the earlier partial import's gap"
    );
    let a_reddit = platform(&a_body, "reddit");
    assert_eq!(a_reddit["itemCount"], 1);
    assert_eq!(a_reddit["eligibleCount"], 1);
    assert_eq!(a_reddit["undatedCount"], 0);
    assert_eq!(a_reddit["earliest"], "2020-01-02T03:04:05Z");
    let _ = (tombstone, deleted_only, cancelled_only, purged, pending);

    let archive = call(
        &app,
        Method::GET,
        &format!("/v1/archive-imports/{a_x1}"),
        None,
        &bearer_headers(&token_a),
        None,
    )
    .await;
    assert_eq!(archive.status, StatusCode::OK, "{}", archive.text());
    assert_eq!(archive.json()["coverageGaps"], json!(["x_notes_missing"]));

    let b = call(
        &app,
        Method::GET,
        "/v1/coverage",
        None,
        &bearer_headers(&token_b),
        None,
    )
    .await;
    assert_eq!(b.status, StatusCode::OK, "{}", b.text());
    let b_body = b.json();
    assert_eq!(b_body["platforms"].as_array().unwrap().len(), 1);
    let b_x = platform(&b_body, "x");
    assert_eq!(b_x["itemCount"], 1);
    assert_eq!(b_x["eligibleCount"], 1);
    assert_eq!(b_x["earliest"], "2021-06-01T00:00:00Z");
}

#[tokio::test]
async fn review_and_coverage_never_use_import_date_as_post_date() {
    ensure_migrated().await;
    let pool = app_pool().await;
    let mock = Arc::new(MockWorkos::new());
    let app = build_app(pool.clone(), mock.clone(), KEY_K1_JSON);
    let (session, token) = login_native(&app, &mock, &unique_workos_id("coverage-dates")).await;
    let user_id = Uuid::parse_str(session["user"]["id"].as_str().unwrap()).unwrap();
    let tenant_id: Uuid = sqlx::query_scalar("SELECT tenant_id FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    fixtures::grant_free_beta(&pool, tenant_id, user_id)
        .await
        .unwrap();

    let import_id = insert_import(&pool, tenant_id, user_id, "x", "ready").await;
    let content_id = insert_content(
        &pool,
        tenant_id,
        user_id,
        "x",
        Some("post body"),
        Some("active"),
        None,
        None,
        None,
    )
    .await;
    link(&pool, tenant_id, import_id, content_id).await;
    let scan_id: Uuid = sqlx::query_scalar(
        "INSERT INTO scans(tenant_id,user_id,status,phase,progress,finished_at) VALUES($1,$2,'succeeded','complete',100,now()) RETURNING id",
    )
    .bind(tenant_id)
    .bind(user_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let flag_id: Uuid = sqlx::query_scalar(
        "INSERT INTO flagged_posts(tenant_id,scan_id,content_item_id,user_id,risk_level,category,reason_summary) VALUES($1,$2,$3,$4,'high','public_image','note') RETURNING id",
    )
    .bind(tenant_id)
    .bind(scan_id)
    .bind(content_id)
    .bind(user_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    let missing_flag = call(
        &app,
        Method::GET,
        &format!("/v1/flags/{flag_id}"),
        None,
        &bearer_headers(&token),
        None,
    )
    .await;
    assert_eq!(
        missing_flag.status,
        StatusCode::OK,
        "{}",
        missing_flag.text()
    );
    assert!(
        missing_flag.json()["date"].is_null(),
        "missing post date is explicit null, not the import timestamp"
    );
    let missing_coverage = call(
        &app,
        Method::GET,
        "/v1/coverage",
        None,
        &bearer_headers(&token),
        None,
    )
    .await;
    assert_eq!(
        missing_coverage.status,
        StatusCode::OK,
        "{}",
        missing_coverage.text()
    );
    let missing_body = missing_coverage.json();
    let x_missing = platform(&missing_body, "x");
    assert_eq!(x_missing["itemCount"], 1);
    assert_eq!(x_missing["eligibleCount"], 1);
    assert_eq!(x_missing["undatedCount"], 1);
    assert!(x_missing["earliest"].is_null());
    assert!(x_missing["latest"].is_null());

    sqlx::query("UPDATE content_items SET content_created_at='2018-03-04T05:06:07Z' WHERE tenant_id=$1 AND id=$2")
        .bind(tenant_id)
        .bind(content_id)
        .execute(&pool)
        .await
        .unwrap();
    let dated_flag = call(
        &app,
        Method::GET,
        &format!("/v1/flags/{flag_id}"),
        None,
        &bearer_headers(&token),
        None,
    )
    .await;
    assert_eq!(dated_flag.status, StatusCode::OK, "{}", dated_flag.text());
    let date = dated_flag.json()["date"]
        .as_str()
        .expect("known post date")
        .to_owned();
    assert!(date.contains("2018"), "post date is shown: {date}");
    let dated_coverage = call(
        &app,
        Method::GET,
        "/v1/coverage",
        None,
        &bearer_headers(&token),
        None,
    )
    .await;
    let dated_body = dated_coverage.json();
    let x_dated = platform(&dated_body, "x");
    assert_eq!(x_dated["itemCount"], 1);
    assert_eq!(x_dated["eligibleCount"], 1);
    assert_eq!(x_dated["undatedCount"], 0);
    assert_eq!(x_dated["earliest"], "2018-03-04T05:06:07Z");
    assert_eq!(x_dated["latest"], "2018-03-04T05:06:07Z");
}
