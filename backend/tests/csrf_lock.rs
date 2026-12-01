//! CSRF validation must read the session row without taking a row lock.
//!
//! `validate_csrf` only compares the token against the stored hash; holding a
//! `FOR UPDATE` lock while doing so serializes unrelated requests and makes
//! them wait on any transaction that already touches the session row.

mod common;

use axum::http::StatusCode;
use chrono::{Duration as ChronoDuration, Utc};
use common::*;
use ghostpost_backend::auth::{AppSession, AuthClient, AuthService};
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

/// Pool whose connections fail a lock wait quickly instead of hanging the test.
async fn pool_with_lock_timeout() -> PgPool {
    test_env();
    let url = std::env::var("DATABASE_URL_APP").expect("DATABASE_URL_APP");
    PgPoolOptions::new()
        .max_connections(2)
        .after_connect(|conn, _meta| {
            Box::pin(async move {
                sqlx::query("SET lock_timeout = '400ms'")
                    .execute(conn)
                    .await?;
                Ok(())
            })
        })
        .connect(&url)
        .await
        .expect("connect app pool with lock_timeout")
}

#[tokio::test]
async fn validate_csrf_does_not_wait_on_session_row_lock() {
    ensure_migrated().await;
    let mock = Arc::new(MockWorkos::new());
    let pool = pool_with_lock_timeout().await;
    let app = build_app(pool.clone(), mock.clone(), KEY_K1_JSON);

    let mut jar = CookieJar::new();
    let workos_user_id = unique_workos_id("csrflock");
    login_web(&app, &mock, &mut jar, &workos_user_id).await;

    let (tenant_id, user_id, session_id): (Uuid, Uuid, Uuid) = sqlx::query_as(
        r#"
SELECT s.tenant_id, s.user_id, s.id
FROM auth_sessions s
JOIN users u ON u.tenant_id = s.tenant_id AND u.id = s.user_id
WHERE u.workos_user_id = $1 AND s.revoked_at IS NULL
ORDER BY s.created_at DESC
LIMIT 1
"#,
    )
    .bind(&workos_user_id)
    .fetch_one(&pool)
    .await
    .expect("logged-in session row");

    let auth = AuthService::new(
        pool.clone(),
        auth_config_with_keys(KEY_K1_JSON),
        mock.clone(),
    );
    let session = AppSession {
        tenant_id,
        user_id,
        session_id,
        client: AuthClient::Web,
        key_id: "k1".into(),
        workos_session_row_id: None,
        expires_at: Utc::now() + ChronoDuration::hours(1),
    };
    let token = auth.issue_csrf(&session).await.expect("issue csrf").token;

    // A second transaction holds the session row lock for the duration of the
    // validation call. A plain read must not wait for it.
    let mut holder = pool.begin().await.expect("holder transaction");
    sqlx::query("SELECT id FROM auth_sessions WHERE tenant_id = $1 AND id = $2 FOR UPDATE")
        .bind(tenant_id)
        .bind(session_id)
        .execute(&mut *holder)
        .await
        .expect("lock session row");

    let outcome =
        tokio::time::timeout(Duration::from_secs(1), auth.validate_csrf(&session, &token)).await;
    holder.rollback().await.expect("release session row lock");

    match outcome {
        Ok(Ok(())) => {}
        Ok(Err(err)) => panic!(
            "validate_csrf failed while another transaction held the session row lock: {err:?}"
        ),
        Err(_) => panic!("validate_csrf blocked on the session row lock"),
    }

    // Wrong token still rejected.
    let wrong = auth
        .validate_csrf(&session, "not-the-issued-token")
        .await
        .expect_err("wrong CSRF token must be forbidden");
    assert_eq!(wrong.status, StatusCode::FORBIDDEN, "{wrong:?}");

    // Expired CSRF state still rejected.
    sqlx::query(
        "UPDATE auth_sessions SET csrf_rotated_at = now() - interval '2 hours' \
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant_id)
    .bind(session_id)
    .execute(&pool)
    .await
    .expect("age csrf rotation");
    let expired = auth
        .validate_csrf(&session, &token)
        .await
        .expect_err("expired CSRF token must be forbidden");
    assert_eq!(expired.status, StatusCode::FORBIDDEN, "{expired:?}");
}
