//! CRO-23: flag responses expose only canonical allowlisted HTTPS source links
//! and explicitly report missing links; malformed or hostile stored values are
//! never returned.
mod common;

use axum::http::{Method, StatusCode};
use common::fixtures;
use common::*;
use std::collections::HashMap;
use std::sync::Arc;
use uuid::Uuid;

struct SourceCase<'a> {
    platform: &'a str,
    source_url: Option<&'a str>,
    revision: Option<&'a str>,
    expected: Option<&'a str>,
}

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

async fn content_item(
    pool: &sqlx::PgPool,
    tenant_id: Uuid,
    user_id: Uuid,
    platform: &str,
    source_url: Option<&str>,
    source_revision_id: Option<&str>,
) -> Uuid {
    sqlx::query_scalar(
        r#"
INSERT INTO content_items (
  tenant_id, user_id, platform, kind, authorship, body, source_url, source_revision_id
)
VALUES ($1, $2, $3, 'post', 'owner_authored', 'live post body', $4, $5)
RETURNING id
"#,
    )
    .bind(tenant_id)
    .bind(user_id)
    .bind(platform)
    .bind(source_url)
    .bind(source_revision_id)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn insert_flag(
    pool: &sqlx::PgPool,
    tenant_id: Uuid,
    scan_id: Uuid,
    content_item_id: Uuid,
    user_id: Uuid,
) -> Uuid {
    sqlx::query_scalar(
        r#"
INSERT INTO flagged_posts (
  tenant_id, scan_id, content_item_id, user_id, risk_level, category, reason_summary
)
VALUES ($1, $2, $3, $4, 'low', 'public_image', 'note')
RETURNING id
"#,
    )
    .bind(tenant_id)
    .bind(scan_id)
    .bind(content_item_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn flag_detail_and_list_return_only_canonical_live_post_links() {
    ensure_migrated().await;
    let pool = app_pool().await;
    let mock = Arc::new(MockWorkos::new());
    let app = build_app(pool.clone(), mock.clone(), KEY_K1_JSON);

    let mut jar = CookieJar::new();
    let user = unique_workos_id("source_links");
    login_web(&app, &mock, &mut jar, &user).await;
    let (tenant_id, user_id) = user_ids(&pool, &user).await;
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

    let valid_x = "https://x.com/i/web/status/1234567890123456789";
    let valid_reddit_post = "https://www.reddit.com/r/synthetic/comments/p1/";
    let valid_reddit_comment = "https://www.reddit.com/r/synthetic/comments/p1/comment/c2/";
    let cases = [
        SourceCase {
            platform: "x",
            source_url: Some(valid_x),
            revision: Some("1234567890123456789"),
            expected: Some(valid_x),
        },
        SourceCase {
            platform: "reddit",
            source_url: Some(valid_reddit_post),
            revision: Some("p1"),
            expected: Some(valid_reddit_post),
        },
        SourceCase {
            platform: "reddit",
            source_url: Some(valid_reddit_comment),
            revision: Some("c2"),
            expected: Some(valid_reddit_comment),
        },
        SourceCase {
            platform: "reddit",
            source_url: None,
            revision: Some("c3"),
            expected: None,
        },
        // Older X rows without a stored link derive one from the numeric id.
        SourceCase {
            platform: "x",
            source_url: None,
            revision: Some("42"),
            expected: Some("https://x.com/i/web/status/42"),
        },
        // Hostile or non-canonical stored values must never become links.
        SourceCase {
            platform: "x",
            source_url: Some("javascript:alert(1)"),
            revision: Some("42"),
            expected: None,
        },
        SourceCase {
            platform: "x",
            source_url: Some("http://x.com/i/web/status/123"),
            revision: Some("42"),
            expected: None,
        },
        SourceCase {
            platform: "x",
            source_url: Some("https://x.com/i/web/status/123?ref=1"),
            revision: Some("42"),
            expected: None,
        },
        SourceCase {
            platform: "x",
            source_url: Some("https://x.com@evil.example/i/web/status/123"),
            revision: Some("42"),
            expected: None,
        },
        SourceCase {
            platform: "reddit",
            source_url: Some("https://evil.example/r/synthetic/comments/p1/"),
            revision: Some("p1"),
            expected: None,
        },
        SourceCase {
            platform: "reddit",
            source_url: Some("https://www.reddit.com.evil.example/r/synthetic/comments/p1/"),
            revision: Some("p1"),
            expected: None,
        },
        SourceCase {
            platform: "reddit",
            source_url: Some("http://www.reddit.com/r/synthetic/comments/p1/"),
            revision: Some("p1"),
            expected: None,
        },
        SourceCase {
            platform: "reddit",
            source_url: Some("https://www.reddit.com/r/synthetic/comments/p1/../evil/"),
            revision: Some("p1"),
            expected: None,
        },
        SourceCase {
            platform: "reddit",
            source_url: Some("https://www.reddit.com/r/synthetic/comments/p1/hello_world//"),
            revision: Some("p1"),
            expected: None,
        },
        SourceCase {
            platform: "reddit",
            source_url: Some("https://www.reddit.com/r/synthetic/comments/p1/hello_world/"),
            revision: Some("p1"),
            expected: None,
        },
        SourceCase {
            platform: "reddit",
            source_url: Some("https://www.reddit.com/r/synthetic/comments/p1/hello_world/c2/"),
            revision: Some("c2"),
            expected: None,
        },
    ];

    let mut flags = Vec::new();
    let mut expected_by_flag = HashMap::new();
    for case in &cases {
        let content_id = content_item(
            &pool,
            tenant_id,
            user_id,
            case.platform,
            case.source_url,
            case.revision,
        )
        .await;
        let flag_id = insert_flag(&pool, tenant_id, scan_id, content_id, user_id).await;
        expected_by_flag.insert(flag_id.to_string(), case.expected);
        flags.push(flag_id);
    }

    for flag_id in &flags {
        let res = call(
            &app,
            Method::GET,
            &format!("/v1/flags/{flag_id}"),
            Some(&mut jar),
            &[],
            None,
        )
        .await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.text());
        let value = res.json();
        let key = flag_id.to_string();
        let expected = expected_by_flag[&key];
        match expected {
            Some(url) => assert_eq!(
                value["sourceUrl"].as_str(),
                Some(url),
                "flag {key} should expose {url}"
            ),
            None => assert!(
                value.get("sourceUrl").is_some() && value["sourceUrl"].is_null(),
                "flag {key} must explicitly say sourceUrl is null: {value}"
            ),
        }
        let body = res.text();
        for hostile in [
            "javascript:",
            "evil.example",
            "http://x.com",
            "http://www.reddit.com",
            "../evil",
        ] {
            assert!(
                !body.contains(hostile),
                "response leaked hostile source {hostile:?}: {body}"
            );
        }
    }

    let list = call(
        &app,
        Method::GET,
        &format!("/v1/flags?scanId={scan_id}&limit=100"),
        Some(&mut jar),
        &[],
        None,
    )
    .await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.text());
    let body = list.json();
    let posts = body["posts"].as_array().unwrap();
    assert_eq!(posts.len(), flags.len());
    for post in posts {
        let id = post["id"].as_str().unwrap();
        let expected: Option<&str> = expected_by_flag[id];
        match expected {
            Some(url) => assert_eq!(post["sourceUrl"].as_str(), Some(url)),
            None => assert!(post["sourceUrl"].is_null()),
        }
    }
    let text = list.text();
    for hostile in ["javascript:", "evil.example", "http://x.com"] {
        assert!(!text.contains(hostile), "list leaked {hostile:?}");
    }
    assert!(body.get("ranking").is_some_and(serde_json::Value::is_null));
}
