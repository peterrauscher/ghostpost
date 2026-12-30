//! CRO-19: context ranking changes review order (within risk), pages without
//! gaps or duplicates, drives the dashboard preview, and is visible to clients.
mod common;

use axum::http::{Method, StatusCode};
use common::fixtures;
use common::*;
use ghostpost_backend::scan::ranking::{score, RankingContext};
use serde_json::json;
use std::collections::{HashMap, HashSet};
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

async fn content_item(pool: &sqlx::PgPool, tenant_id: Uuid, user_id: Uuid, body: &str) -> Uuid {
    sqlx::query_scalar(
        r#"
INSERT INTO content_items (tenant_id, user_id, platform, kind, authorship, body)
VALUES ($1, $2, 'x', 'tweet', 'owner_authored', $3)
RETURNING id
"#,
    )
    .bind(tenant_id)
    .bind(user_id)
    .bind(body)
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
    risk: &str,
    category: &str,
    rank_score: i32,
    created_at: &str,
) -> Uuid {
    sqlx::query_scalar(
        r#"
INSERT INTO flagged_posts (
  tenant_id, scan_id, content_item_id, user_id, risk_level, category, rank_score, created_at
)
VALUES ($1, $2, $3, $4, $5, $6, $7, $8::timestamptz)
RETURNING id
"#,
    )
    .bind(tenant_id)
    .bind(scan_id)
    .bind(content_item_id)
    .bind(user_id)
    .bind(risk)
    .bind(category)
    .bind(rank_score)
    .bind(created_at)
    .fetch_one(pool)
    .await
    .unwrap()
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| value.to_string()).collect()
}

#[tokio::test]
async fn policy_permutations_rank_flags_with_stable_pagination_and_preview() {
    ensure_migrated().await;
    let pool = app_pool().await;
    let mock = Arc::new(MockWorkos::new());
    let app = build_app(pool.clone(), mock.clone(), KEY_K1_JSON);

    let mut jar = CookieJar::new();
    let user = unique_workos_id("rank_context");
    login_web(&app, &mock, &mut jar, &user).await;
    let (tenant_id, user_id) = user_ids(&pool, &user).await;
    fixtures::grant_free_beta(&pool, tenant_id, user_id)
        .await
        .unwrap();

    let categories = [
        "negativity",
        "public_image",
        "political_takes",
        "underage_drinking",
    ];
    let mut content = HashMap::new();
    for category in categories {
        content.insert(
            category,
            content_item(&pool, tenant_id, user_id, &format!("post about {category}")).await,
        );
    }
    let high_political = content_item(&pool, tenant_id, user_id, "high risk political post").await;
    let timestamps = [
        ("negativity", "2026-01-01T00:00:00Z"),
        ("underage_drinking", "2026-01-01T01:00:00Z"),
        ("public_image", "2026-01-01T02:00:00Z"),
        ("political_takes", "2026-01-01T03:00:00Z"),
    ];

    // Rows 1-4 vary only coming_up with the same concerns, flags and
    // timestamps. Rows 5-6 share neutral coming_up and differ only by adding
    // drug_use, so concern selection changes rank beyond inclusion.
    let base_concerns = vec![
        "negativity",
        "hate",
        "public_image",
        "political_takes",
        "underage_drinking",
    ];
    let mut expanded_concerns = base_concerns.clone();
    expanded_concerns.push("drug_use");
    let policies: Vec<(Vec<&str>, Vec<&str>, [&str; 4])> = vec![
        (
            base_concerns.clone(),
            vec!["job_interviews"],
            [
                "public_image",
                "underage_drinking",
                "negativity",
                "political_takes",
            ],
        ),
        (
            base_concerns.clone(),
            vec!["college_apps"],
            [
                "underage_drinking",
                "public_image",
                "negativity",
                "political_takes",
            ],
        ),
        (
            base_concerns.clone(),
            vec!["rush"],
            [
                "underage_drinking",
                "negativity",
                "public_image",
                "political_takes",
            ],
        ),
        (
            base_concerns.clone(),
            vec!["friends_family"],
            [
                "political_takes",
                "negativity",
                "public_image",
                "underage_drinking",
            ],
        ),
        (
            base_concerns.clone(),
            vec!["just_concerned"],
            [
                "negativity",
                "political_takes",
                "public_image",
                "underage_drinking",
            ],
        ),
        (
            expanded_concerns,
            vec!["just_concerned"],
            [
                "underage_drinking",
                "negativity",
                "political_takes",
                "public_image",
            ],
        ),
    ];

    for (index, (concern_list, coming_up, expected_medium)) in policies.iter().enumerate() {
        let context = RankingContext::new(&strings(concern_list), &strings(coming_up));
        let scan_id: Uuid = sqlx::query_scalar(
            r#"
INSERT INTO scans (
  tenant_id, user_id, status, phase, progress, finished_at,
  ranking_concerns, ranking_coming_up
)
VALUES ($1, $2, 'succeeded', 'complete', 100, now(), $3, $4)
RETURNING id
"#,
        )
        .bind(tenant_id)
        .bind(user_id)
        .bind(&context.concerns)
        .bind(&context.coming_up)
        .fetch_one(&pool)
        .await
        .unwrap();

        let high_id = insert_flag(
            &pool,
            tenant_id,
            scan_id,
            high_political,
            user_id,
            "high",
            "political_takes",
            score("political_takes", &context),
            "2026-01-01T04:00:00Z",
        )
        .await;
        let mut medium_ids = HashMap::new();
        for (category, created_at) in &timestamps {
            let id = insert_flag(
                &pool,
                tenant_id,
                scan_id,
                content[category],
                user_id,
                "medium",
                category,
                score(category, &context),
                created_at,
            )
            .await;
            medium_ids.insert(*category, id);
        }
        let expected_ids: Vec<String> = std::iter::once(high_id)
            .chain(expected_medium.iter().map(|category| medium_ids[category]))
            .map(|id| id.to_string())
            .collect();
        let expected_risks = ["high", "medium", "medium", "medium", "medium"];

        let mut seen_ids = Vec::new();
        let mut seen_risks = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..10 {
            let mut uri = format!("/v1/flags?scanId={scan_id}&limit=1");
            if let Some(cursor) = &cursor {
                uri.push_str("&cursor=");
                uri.push_str(cursor);
            }
            let res = call(&app, Method::GET, &uri, Some(&mut jar), &[], None).await;
            assert_eq!(res.status, StatusCode::OK, "policy {index}: {}", res.text());
            let body = res.json();
            assert_eq!(
                body["ranking"]["concerns"],
                json!(context.concerns),
                "policy {index} exposes stored concerns"
            );
            assert_eq!(
                body["ranking"]["comingUp"],
                json!(context.coming_up),
                "policy {index} exposes stored coming-up context"
            );
            let posts = body["posts"].as_array().expect("posts array");
            assert!(posts.len() <= 1, "limit=1 returned {}", posts.len());
            for post in posts {
                seen_ids.push(post["id"].as_str().unwrap().to_string());
                seen_risks.push(post["risk"].as_str().unwrap().to_string());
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
            seen_ids, expected_ids,
            "policy {index} paged review order must follow context rank with no gaps or repeats"
        );
        assert_eq!(seen_risks, expected_risks, "risk labels remain primary");
        let unique: HashSet<&String> = seen_ids.iter().collect();
        assert_eq!(unique.len(), seen_ids.len(), "pages must not repeat rows");

        let dashboard = call(
            &app,
            Method::GET,
            &format!("/v1/dashboard?scanId={scan_id}"),
            Some(&mut jar),
            &[],
            None,
        )
        .await;
        assert_eq!(
            dashboard.status,
            StatusCode::OK,
            "policy {index}: {}",
            dashboard.text()
        );
        let body = dashboard.json();
        let preview_ids: Vec<String> = body["flaggedPreview"]
            .as_array()
            .unwrap()
            .iter()
            .map(|post| post["id"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            preview_ids,
            expected_ids[..3],
            "policy {index} dashboard preview matches ranked review order"
        );
        assert!(body.get("ranking").is_none());
        assert_eq!(body["risk"]["level"], "high");
    }
}

#[tokio::test]
async fn create_scan_snapshots_canonical_context_and_keeps_it_after_onboarding_changes() {
    ensure_migrated().await;
    let pool = app_pool().await;
    let mock = Arc::new(MockWorkos::new());
    let app = build_app(pool.clone(), mock.clone(), KEY_K1_JSON);

    let mut jar = CookieJar::new();
    let user = unique_workos_id("rank_snapshot");
    login_web(&app, &mock, &mut jar, &user).await;
    let (tenant_id, user_id) = user_ids(&pool, &user).await;
    fixtures::grant_free_beta(&pool, tenant_id, user_id)
        .await
        .unwrap();

    fixtures::upsert(
        &pool,
        tenant_id,
        user_id,
        &strings(&["job_interviews", "college_apps", "job_interviews"]),
        &strings(&["negativity", "public_image", "other", "negativity"]),
        &strings(&["x"]),
    )
    .await
    .unwrap();

    let import_id: Uuid = sqlx::query_scalar(
        r#"
INSERT INTO archive_imports (tenant_id, user_id, platform, status)
VALUES ($1, $2, 'x', 'ready')
RETURNING id
"#,
    )
    .bind(tenant_id)
    .bind(user_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    let csrf = fetch_csrf(&app, &mut jar).await;
    let mut headers = web_mutation_headers(&csrf);
    headers.push((
        "idempotency-key",
        format!("rank-snapshot-{}", Uuid::new_v4()),
    ));
    let res = call(
        &app,
        Method::POST,
        "/v1/scans",
        Some(&mut jar),
        &headers,
        Some(json!({ "archiveImportIds": [import_id] })),
    )
    .await;
    assert_eq!(res.status, StatusCode::ACCEPTED, "{}", res.text());
    let scan_id = Uuid::parse_str(res.json()["id"].as_str().unwrap()).unwrap();

    let stored: (Option<Vec<String>>, Option<Vec<String>>) = sqlx::query_as(
        "SELECT ranking_concerns, ranking_coming_up FROM scans WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(scan_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        stored.0.as_deref(),
        Some(&strings(&["negativity", "public_image", "other"])[..])
    );
    assert_eq!(
        stored.1.as_deref(),
        Some(&strings(&["college_apps", "job_interviews"])[..])
    );

    // Changing onboarding later must not rewrite the scan's stored context.
    fixtures::upsert(
        &pool,
        tenant_id,
        user_id,
        &strings(&["rush"]),
        &strings(&["hate"]),
        &strings(&["x"]),
    )
    .await
    .unwrap();

    let flags = call(
        &app,
        Method::GET,
        &format!("/v1/flags?scanId={scan_id}"),
        Some(&mut jar),
        &[],
        None,
    )
    .await;
    assert_eq!(flags.status, StatusCode::OK, "{}", flags.text());
    let body = flags.json();
    assert_eq!(
        body["ranking"]["concerns"],
        json!(["negativity", "public_image", "other"])
    );
    assert_eq!(
        body["ranking"]["comingUp"],
        json!(["college_apps", "job_interviews"])
    );
}
