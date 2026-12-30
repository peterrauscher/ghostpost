//! `GET /v1/flags` pages the review list by risk rank, then created_at desc,
//! then id asc. The cursor must match that sort order.
mod common;

use axum::http::{Method, StatusCode};
use base64::Engine;
use common::fixtures;
use common::*;
use std::collections::HashSet;
use std::sync::Arc;
use uuid::Uuid;

#[tokio::test]
async fn flag_list_pages_follow_risk_created_at_id_order() {
    ensure_migrated().await;
    let pool = app_pool().await;
    let mock = Arc::new(MockWorkos::new());
    let app = build_app(pool.clone(), mock.clone(), KEY_K1_JSON);

    let mut jar = CookieJar::new();
    let user = unique_workos_id("flag_page");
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
    fixtures::grant_free_beta(&pool, tenant_id, user_id)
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
INSERT INTO content_items (tenant_id, user_id, platform, kind, authorship, body)
VALUES ($1, $2, 'x', 'tweet', 'owner_authored', 'flag pagination')
RETURNING id
"#,
    )
    .bind(tenant_id)
    .bind(user_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    // UUID order deliberately disagrees with risk order: the first page's id is
    // the largest, so an `id > cursor` filter stops after page one.
    let high_newest = Uuid::parse_str("ffffffff-ffff-ffff-ffff-ffffffffffff").unwrap();
    let high_older = Uuid::parse_str("eeeeeeee-eeee-eeee-eeee-eeeeeeeeeeee").unwrap();
    let medium = Uuid::parse_str("11111111-1111-1111-1111-111111111111").unwrap();
    let low_tie_first = Uuid::parse_str("22222222-2222-2222-2222-222222222222").unwrap();
    let low_tie_second = Uuid::parse_str("33333333-3333-3333-3333-333333333333").unwrap();

    // The two low rows share a created_at with subsecond precision so a cursor
    // that drops microseconds also skips a row.
    let flags: [(Uuid, &str, &str); 5] = [
        (high_newest, "high", "2026-01-01T00:00:03.500000Z"),
        (high_older, "high", "2026-01-01T00:00:02.250000Z"),
        (medium, "medium", "2026-01-01T00:00:09.000000Z"),
        (low_tie_first, "low", "2026-01-01T00:00:05.123456Z"),
        (low_tie_second, "low", "2026-01-01T00:00:05.123456Z"),
    ];
    for (id, risk, created_at) in flags {
        sqlx::query(
            r#"
INSERT INTO flagged_posts (tenant_id, id, scan_id, content_item_id, user_id, risk_level, created_at)
VALUES ($1, $2, $3, $4, $5, $6, $7::timestamptz)
"#,
        )
        .bind(tenant_id)
        .bind(id)
        .bind(scan_id)
        .bind(content_id)
        .bind(user_id)
        .bind(risk)
        .bind(created_at)
        .execute(&pool)
        .await
        .unwrap();
    }

    let expected: Vec<String> = [
        high_newest,
        high_older,
        medium,
        low_tie_first,
        low_tie_second,
    ]
    .iter()
    .map(Uuid::to_string)
    .collect();

    let mut seen: Vec<String> = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..10 {
        let mut uri = format!("/v1/flags?scanId={scan_id}&limit=1");
        if let Some(cursor) = &cursor {
            uri.push_str("&cursor=");
            uri.push_str(cursor);
        }
        let res = call(&app, Method::GET, &uri, Some(&mut jar), &[], None).await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.text());
        let body = res.json();
        let posts = body["posts"].as_array().expect("posts array");
        assert!(posts.len() <= 1, "limit=1 returned {}", posts.len());
        for post in posts {
            seen.push(post["id"].as_str().unwrap().to_string());
        }
        if body["hasMore"] == true {
            cursor = Some(
                body["nextCursor"]
                    .as_str()
                    .expect("nextCursor present when hasMore")
                    .to_string(),
            );
        } else {
            assert!(body["nextCursor"].is_null());
            break;
        }
    }

    assert_eq!(
        seen, expected,
        "concatenated pages must equal the full risk/created_at/id sort order"
    );
    let unique: HashSet<&String> = seen.iter().collect();
    assert_eq!(unique.len(), seen.len(), "pages must not repeat rows");

    let res = call(
        &app,
        Method::GET,
        &format!("/v1/flags?scanId={scan_id}&limit=1&cursor=not-a-cursor"),
        Some(&mut jar),
        &[],
        None,
    )
    .await;
    assert_eq!(
        res.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "malformed cursor must be 422, got {}: {}",
        res.status,
        res.text()
    );
    res.assert_problem_json();

    // A cursor issued before the rolling deploy (v1, no rank_score) still
    // continues the pre-upgrade order because legacy flags have rank_score 0.
    let legacy_cursor = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(format!("v1|0|2026-01-01T00:00:03.500000Z|{high_newest}"));
    let res = call(
        &app,
        Method::GET,
        &format!("/v1/flags?scanId={scan_id}&limit=2&cursor={legacy_cursor}"),
        Some(&mut jar),
        &[],
        None,
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let body = res.json();
    let next_ids: Vec<String> = body["posts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|post| post["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(next_ids, vec![high_older.to_string(), medium.to_string()]);

    // A ranked scan must reject a legacy cursor so it can never skip scored
    // flags by treating them as rank_score 0.
    sqlx::query(
        "UPDATE scans SET ranking_concerns = ARRAY['negativity'], ranking_coming_up = ARRAY[]::text[] WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(scan_id)
    .execute(&pool)
    .await
    .unwrap();
    let res = call(
        &app,
        Method::GET,
        &format!("/v1/flags?scanId={scan_id}&limit=2&cursor={legacy_cursor}"),
        Some(&mut jar),
        &[],
        None,
    )
    .await;
    assert_eq!(
        res.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "v1 cursor on a ranked scan must be rejected: {}",
        res.text()
    );
    res.assert_problem_json();
}
