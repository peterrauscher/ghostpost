//! Retention sweeper + soft-deleted flags hidden from reads.
mod common;

use axum::http::{Method, StatusCode};
use common::*;
use std::sync::Arc;
use uuid::Uuid;

/// `sweep_once` is table-wide, so tests in this binary must not sweep while
/// another test has seeded rows it is about to assert on.
static SWEEP_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[tokio::test]
async fn purge_retention_hides_and_sweeps() {
    std::env::set_var(
        "ARCHIVE_FINGERPRINT_KEYS",
        r#"[{"version":7,"secret":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="}]"#,
    );
    ensure_migrated().await;
    let pool = app_pool().await;
    let mock = Arc::new(MockWorkos::new());
    let app = build_app(pool.clone(), mock.clone(), KEY_K1_JSON);

    let mut jar = CookieJar::new();
    let user = unique_workos_id("purge_ret");
    login_web(&app, &mock, &mut jar, &user).await;

    let tenant_id =
        sqlx::query_scalar::<_, Uuid>("SELECT tenant_id FROM users WHERE workos_user_id = $1")
            .bind(&user)
            .fetch_one(&pool)
            .await
            .unwrap();
    let user_id = sqlx::query_scalar::<_, Uuid>("SELECT id FROM users WHERE workos_user_id = $1")
        .bind(&user)
        .fetch_one(&pool)
        .await
        .unwrap();

    let scan_id: Uuid = sqlx::query_scalar(
        r#"
INSERT INTO scans (tenant_id, user_id, status, phase, progress, finished_at)
VALUES ($1, $2, 'succeeded', 'complete', 100, now())
RETURNING id
"#,
    )
    .bind(tenant_id)
    .bind(user_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    let content_id: Uuid = sqlx::query_scalar(
        r#"
INSERT INTO content_items (
  tenant_id, user_id, platform, kind, authorship, body,
  source_logical_id, source_revision_id, content_state,
  source_url, deletion_pending_at
)
VALUES (
  $1, $2, 'x', 'tweet', 'owner_authored', 'hidden',
  '123', '123', 'active',
  'https://x.com/i/web/status/123', now() - interval '25 hours'
)
RETURNING id
"#,
    )
    .bind(tenant_id)
    .bind(user_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    let flag_id: Uuid = sqlx::query_scalar(
        r#"
INSERT INTO flagged_posts (tenant_id, scan_id, content_item_id, user_id, risk_level, hidden_at)
VALUES ($1, $2, $3, $4, 'high', now())
RETURNING id
"#,
    )
    .bind(tenant_id)
    .bind(scan_id)
    .bind(content_id)
    .bind(user_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    let res = call(
        &app,
        Method::GET,
        &format!("/v1/flags/{flag_id}"),
        Some(&mut jar),
        &[],
        None,
    )
    .await;
    assert_eq!(
        res.status,
        StatusCode::NOT_FOUND,
        "hidden flag not readable"
    );

    let doomed_tenant = common::fixtures::create_tenant(&pool).await.unwrap();
    let doomed_user =
        common::fixtures::create_user(&pool, doomed_tenant.id, None, None, Some("Deleted User"))
            .await
            .unwrap();
    sqlx::query("UPDATE users SET deleted_at=now() WHERE tenant_id=$1 AND id=$2")
        .bind(doomed_tenant.id)
        .bind(doomed_user.id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO deleted_content_keys(tenant_id,user_id,platform,key_version,identifier) VALUES($1,$2,'x',7,$3)",
    )
    .bind(doomed_tenant.id)
    .bind(doomed_user.id)
    .bind([0xDD_u8; 32].as_slice())
    .execute(&pool)
    .await
    .unwrap();

    // Seed expired idempotency row and sweep.
    let _sweep_guard = SWEEP_LOCK.lock().await;
    sqlx::query(
        r#"
INSERT INTO idempotency_keys (tenant_id, scope, key, created_at, updated_at)
VALUES ($1, 'test', $2, now() - interval '48 hours', now() - interval '48 hours')
"#,
    )
    .bind(tenant_id)
    .bind(format!("old-{}", Uuid::new_v4()))
    .execute(&pool)
    .await
    .unwrap();

    let n1 = ghostpost_backend::jobs::purge_retention::sweep_once(&pool)
        .await
        .expect("sweep");
    let n2 = ghostpost_backend::jobs::purge_retention::sweep_once(&pool)
        .await
        .expect("sweep again");
    assert!(n1 >= 1);
    assert_eq!(n2, 0, "idempotent second sweep");

    let remaining: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM content_items WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant_id)
    .bind(content_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(remaining, 0, "retention finishes the full content purge");
    let flags: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM flagged_posts WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant_id)
    .bind(flag_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(flags, 0, "flags and their evidence are purged");
    let identifiers: Vec<(i16, Vec<u8>)> = sqlx::query_as(
        "SELECT key_version, identifier FROM deleted_content_keys WHERE tenant_id = $1",
    )
    .bind(tenant_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(identifiers.len(), 1, "one keyed identifier is retained");
    assert_eq!(identifiers[0].0, 7);
    assert_eq!(identifiers[0].1.len(), 32);
    let stored_raw: i64 = sqlx::query_scalar(
        r#"
SELECT count(*)::bigint
FROM information_schema.columns
WHERE table_schema = current_schema()
  AND table_name = 'deleted_content_keys'
  AND column_name IN ('source_logical_id', 'source_revision_id', 'body', 'source_url')
"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        stored_raw, 0,
        "deleted-content identity stores no text, URL or raw ID"
    );
    let doomed_identifiers: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM deleted_content_keys WHERE tenant_id=$1 AND user_id=$2",
    )
    .bind(doomed_tenant.id)
    .bind(doomed_user.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        doomed_identifiers, 0,
        "the sweep removes identifiers for tombstoned accounts"
    );
}

#[tokio::test]
async fn purge_retention_sweeps_expired_auth_flows_and_stale_webhook_events() {
    std::env::set_var(
        "ARCHIVE_FINGERPRINT_KEYS",
        r#"[{"version":7,"secret":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="}]"#,
    );
    ensure_migrated().await;
    let pool = app_pool().await;
    let _sweep_guard = SWEEP_LOCK.lock().await;

    let expired_unconsumed = format!("expired-unconsumed-{}", Uuid::new_v4());
    let expired_consumed = format!("expired-consumed-{}", Uuid::new_v4());
    let live_unconsumed = format!("live-unconsumed-{}", Uuid::new_v4());
    let live_consumed = format!("live-consumed-{}", Uuid::new_v4());

    // Only rows past `expires_at` are retention candidates, regardless of
    // whether they were consumed.
    sqlx::query(
        r#"
INSERT INTO auth_flows (state, exchange_secret_hash, client, email, expires_at)
VALUES ($1, $2, 'web', $3, now() - interval '2 hours')
"#,
    )
    .bind(&expired_unconsumed)
    .bind(vec![0u8; 32])
    .bind(format!("{expired_unconsumed}@example.com"))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"
INSERT INTO auth_flows (state, exchange_secret_hash, client, email, expires_at, consumed_at)
VALUES ($1, $2, 'web', $3, now() - interval '2 hours', now() - interval '3 hours')
"#,
    )
    .bind(&expired_consumed)
    .bind(vec![0u8; 32])
    .bind(format!("{expired_consumed}@example.com"))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"
INSERT INTO auth_flows (state, exchange_secret_hash, client, email, expires_at)
VALUES ($1, $2, 'web', $3, now() + interval '1 hour')
"#,
    )
    .bind(&live_unconsumed)
    .bind(vec![0u8; 32])
    .bind(format!("{live_unconsumed}@example.com"))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"
INSERT INTO auth_flows (state, exchange_secret_hash, client, email, expires_at, consumed_at)
VALUES ($1, $2, 'web', $3, now() + interval '1 hour', now())
"#,
    )
    .bind(&live_consumed)
    .bind(vec![0u8; 32])
    .bind(format!("{live_consumed}@example.com"))
    .execute(&pool)
    .await
    .unwrap();

    let old_event = format!("evt_old_{}", Uuid::new_v4());
    let recent_event = format!("evt_recent_{}", Uuid::new_v4());
    sqlx::query(
        r#"
INSERT INTO webhook_events (provider, event_id, event_type, payload_hash, processed_at)
VALUES ('workos', $1, 'user.updated', $2, now() - interval '31 days')
"#,
    )
    .bind(&old_event)
    .bind(vec![0u8; 32])
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"
INSERT INTO webhook_events (provider, event_id, event_type, payload_hash, processed_at)
VALUES ('workos', $1, 'user.updated', $2, now() - interval '29 days')
"#,
    )
    .bind(&recent_event)
    .bind(vec![0u8; 32])
    .execute(&pool)
    .await
    .unwrap();

    let seeded_flows: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM auth_flows WHERE state = ANY($1)")
            .bind(vec![
                expired_unconsumed.clone(),
                expired_consumed.clone(),
                live_unconsumed.clone(),
                live_consumed.clone(),
            ])
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(seeded_flows, 4, "all auth flow fixtures inserted");
    let seeded_events: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM webhook_events WHERE event_id = ANY($1)")
            .bind(vec![old_event.clone(), recent_event.clone()])
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(seeded_events, 2, "all webhook fixtures inserted");

    ghostpost_backend::jobs::purge_retention::sweep_once(&pool)
        .await
        .expect("sweep");

    let expired_left: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM auth_flows WHERE state = ANY($1)")
            .bind(vec![expired_unconsumed, expired_consumed])
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(expired_left, 0, "expired auth flows deleted");

    let live_left: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM auth_flows WHERE state = ANY($1)")
            .bind(vec![live_unconsumed, live_consumed])
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        live_left, 2,
        "unexpired auth flows survive, consumed or not"
    );

    let old_left: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM webhook_events WHERE event_id = $1")
            .bind(&old_event)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(old_left, 0, "webhook events past the window deleted");

    let recent_left: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM webhook_events WHERE event_id = $1")
            .bind(&recent_event)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(recent_left, 1, "webhook events inside the window survive");
}
