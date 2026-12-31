mod common;

use axum::http::{Method, StatusCode};
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use common::blob::{reserved_key, BlobCall, InMemoryBlobStore};
use common::fixtures;
use common::*;
use ghostpost_backend::r#import::limits::MAX_ARCHIVE_BYTES;
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

fn with_idempotency<'a>(mut headers: Vec<(&'a str, String)>, key: &str) -> Vec<(&'a str, String)> {
    headers.push(("idempotency-key", key.into()));
    headers
}

fn assert_archive_response_is_sanitized(body: &Value, expected_id: &str) {
    assert_eq!(body["id"], expected_id);
    assert!(matches!(body["platform"].as_str(), Some("reddit" | "x")));
    assert!(matches!(
        body["status"].as_str(),
        Some(
            "awaiting_upload"
                | "uploaded"
                | "queued"
                | "parsing"
                | "normalizing"
                | "ready"
                | "failed"
                | "rejected"
                | "cancelled"
                | "deleting"
                | "deleted"
        )
    ));
    for forbidden in [
        "rawStorageKey",
        "rawStorageEtag",
        "archiveFingerprint",
        "contentSha256",
        "etag",
        "uploadExpiresAt",
        "rawDeleteAfter",
    ] {
        assert!(
            body.get(forbidden).is_none(),
            "archive DTO leaked server-only field {forbidden}: {body}"
        );
    }
}

#[tokio::test]
async fn archive_routes_authenticate_reads_and_mutations_instead_of_hiding_missing_routes() {
    ensure_migrated().await;
    let pool = app_pool().await;
    let app = build_app(pool, Arc::new(MockWorkos::new()), KEY_K1_JSON);
    let id = Uuid::new_v4();
    let cases = [
        (
            Method::POST,
            "/v1/archive-imports".to_string(),
            Some(json!({
                "platform":"reddit",
                "contentLength":128,
                "contentType":"application/zip"
            })),
        ),
        (Method::GET, "/v1/archive-imports".to_string(), None),
        (Method::GET, format!("/v1/archive-imports/{id}"), None),
        (
            Method::POST,
            format!("/v1/archive-imports/{id}/complete"),
            None,
        ),
        (Method::DELETE, format!("/v1/archive-imports/{id}"), None),
    ];

    let mut wrong_statuses = Vec::new();
    for (method, path, body) in cases {
        let response = call(&app, method.clone(), &path, None, &[], body).await;
        if response.status != StatusCode::UNAUTHORIZED {
            wrong_statuses.push(format!("{method} {path}: {}", response.status));
        }
    }
    assert!(
        wrong_statuses.is_empty(),
        "every archive route exists and requires authentication; wrong statuses: {wrong_statuses:?}"
    );
}

#[tokio::test]
async fn web_archive_mutations_require_origin_csrf_and_idempotency_key() {
    ensure_migrated().await;
    let pool = app_pool().await;
    let mock = Arc::new(MockWorkos::new());
    let app = build_app(pool, mock.clone(), KEY_K1_JSON);
    let mut jar = CookieJar::new();
    login_web(
        &app,
        &mock,
        &mut jar,
        &unique_workos_id("archive-web-guards"),
    )
    .await;
    let csrf = fetch_csrf(&app, &mut jar).await;
    let body = json!({
        "platform":"reddit",
        "contentLength":128,
        "contentType":"application/zip"
    });

    let no_csrf = call(
        &app,
        Method::POST,
        "/v1/archive-imports",
        Some(&mut jar),
        &[("idempotency-key", "archive-no-csrf".into())],
        Some(body.clone()),
    )
    .await;
    assert_eq!(no_csrf.status, StatusCode::FORBIDDEN, "{}", no_csrf.text());

    let no_idempotency = call(
        &app,
        Method::POST,
        "/v1/archive-imports",
        Some(&mut jar),
        &web_mutation_headers(&csrf),
        Some(body),
    )
    .await;
    assert_eq!(
        no_idempotency.status,
        StatusCode::BAD_REQUEST,
        "{}",
        no_idempotency.text()
    );
    no_idempotency.assert_problem_json();

    let cross_site_headers = vec![
        ("origin", "https://attacker.invalid".into()),
        ("sec-fetch-site", "cross-site".into()),
        ("sec-fetch-mode", "cors".into()),
        ("x-csrf-token", csrf),
        ("idempotency-key", "archive-cross-site".into()),
    ];
    let cross_site = call(
        &app,
        Method::DELETE,
        &format!("/v1/archive-imports/{}", Uuid::new_v4()),
        Some(&mut jar),
        &cross_site_headers,
        None,
    )
    .await;
    assert_eq!(
        cross_site.status,
        StatusCode::FORBIDDEN,
        "{}",
        cross_site.text()
    );
}

#[tokio::test]
async fn reserve_validates_platform_length_type_and_replays_one_server_minted_key() {
    ensure_migrated().await;
    let pool = app_pool().await;
    let mock = Arc::new(MockWorkos::new());
    let app = build_app(pool.clone(), mock.clone(), KEY_K1_JSON);
    let (session, token) = login_native(&app, &mock, &unique_workos_id("archive-reserve")).await;
    let headers = with_idempotency(bearer_headers(&token), "archive-reserve-replay");
    let body = json!({
        "platform":"reddit",
        "contentLength":12_345,
        "contentType":"application/zip"
    });

    let first = call(
        &app,
        Method::POST,
        "/v1/archive-imports",
        None,
        &headers,
        Some(body.clone()),
    )
    .await;
    assert_eq!(first.status, StatusCode::CREATED, "{}", first.text());
    let first_body = first.json();
    let id = first_body["id"].as_str().expect("archive id");
    Uuid::parse_str(id).expect("UUID archive id");
    assert_eq!(first_body["upload"]["method"], "PUT");
    assert_eq!(
        first_body["upload"]["headers"],
        json!({"Content-Type": "application/zip", "If-None-Match": "*"}),
        "the client must send the signed content type and create-once precondition"
    );
    let url = url::Url::parse(first_body["upload"]["url"].as_str().expect("upload URL")).unwrap();
    let signed: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
    assert_eq!(
        signed.get("X-Amz-SignedHeaders").map(String::as_str),
        Some("content-length;content-type;host;if-none-match"),
        "length, type, and the create-once precondition are bound into the signature"
    );
    let key = url.path();
    assert!(key.contains("/archive-imports/"));
    assert!(key.ends_with("/source.zip"));
    assert!(first_body.get("contentSha256").is_none());

    let replay = call(
        &app,
        Method::POST,
        "/v1/archive-imports",
        None,
        &headers,
        Some(body),
    )
    .await;
    assert_eq!(replay.status, StatusCode::CREATED, "{}", replay.text());
    let replay_body = replay.json();
    assert_eq!(
        replay_body["id"], first_body["id"],
        "idempotent replay keeps one import and its upload policy"
    );
    assert_eq!(
        replay_body["upload"]["method"],
        first_body["upload"]["method"]
    );
    assert_eq!(
        replay_body["upload"]["headers"],
        first_body["upload"]["headers"]
    );
    let replay_url =
        url::Url::parse(replay_body["upload"]["url"].as_str().expect("upload URL")).unwrap();
    assert_eq!(
        replay_url.path(),
        url.path(),
        "replay re-signs the same storage key"
    );
    let first_expiry: DateTime<Utc> = first_body["expiresAt"].as_str().unwrap().parse().unwrap();
    let replay_expiry: DateTime<Utc> = replay_body["expiresAt"].as_str().unwrap().parse().unwrap();
    assert!(
        replay_expiry >= first_expiry,
        "replay returns a freshly signed expiry so the upload stays usable"
    );

    let user_id = Uuid::parse_str(session["user"]["id"].as_str().unwrap()).unwrap();
    let imports: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM archive_imports WHERE user_id=$1")
            .bind(user_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(imports, 1, "reserve replay creates no duplicate import");

    for (name, invalid, expected_code) in [
        (
            "disabled facebook",
            json!({"platform":"facebook","contentLength":1,"contentType":"application/zip"}),
            Some("PLATFORM_COMING_SOON"),
        ),
        (
            "disabled instagram",
            json!({"platform":"instagram","contentLength":1,"contentType":"application/zip"}),
            Some("PLATFORM_COMING_SOON"),
        ),
        (
            "unknown platform",
            json!({"platform":"threads","contentLength":1,"contentType":"application/zip"}),
            Some("PLATFORM_COMING_SOON"),
        ),
        (
            "zero bytes",
            json!({"platform":"reddit","contentLength":0,"contentType":"application/zip"}),
            None,
        ),
        (
            "over maximum",
            json!({"platform":"x","contentLength":MAX_ARCHIVE_BYTES + 1,"contentType":"application/zip"}),
            None,
        ),
        (
            "wrong type",
            json!({"platform":"reddit","contentLength":1,"contentType":"text/plain"}),
            None,
        ),
    ] {
        let invalid_headers = with_idempotency(bearer_headers(&token), &format!("invalid-{name}"));
        let response = call(
            &app,
            Method::POST,
            "/v1/archive-imports",
            None,
            &invalid_headers,
            Some(invalid),
        )
        .await;
        assert_eq!(
            response.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "case {name}: {}",
            response.text()
        );
        response.assert_problem_json();
        if let Some(expected_code) = expected_code {
            assert_eq!(
                response.problem_code().as_deref(),
                Some(expected_code),
                "case {name}"
            );
        }
    }
}

#[tokio::test]
async fn reserve_re_signs_an_expired_upload_reservation_and_refuses_a_closed_one() {
    ensure_migrated().await;
    let pool = app_pool().await;
    let workos = Arc::new(MockWorkos::new());
    let blob = Arc::new(InMemoryBlobStore::default());
    let app = build_app_with_blob_store(pool.clone(), workos.clone(), KEY_K1_JSON, blob.clone());
    let (session, token) = login_native(&app, &workos, &unique_workos_id("archive-presign")).await;
    let headers = with_idempotency(bearer_headers(&token), "archive-presign-replay");
    let body = json!({
        "platform": "reddit",
        "contentLength": 12,
        "contentType": "application/zip"
    });

    let first = call(
        &app,
        Method::POST,
        "/v1/archive-imports",
        None,
        &headers,
        Some(body.clone()),
    )
    .await;
    assert_eq!(first.status, StatusCode::CREATED, "{}", first.text());
    let first_body = first.json();
    let import_id = first_body["id"].as_str().expect("archive id").to_string();
    let import_uuid = Uuid::parse_str(&import_id).unwrap();
    let storage_key = reserved_key(&first_body).to_string();
    assert_eq!(
        blob.calls().len(),
        1,
        "the initial reservation presigns once"
    );

    let user_id = Uuid::parse_str(session["user"]["id"].as_str().unwrap()).unwrap();
    let tenant_id: Uuid = sqlx::query_scalar("SELECT tenant_id FROM users WHERE id=$1")
        .bind(user_id)
        .fetch_one(&pool)
        .await
        .unwrap();

    // Simulate the upload window elapsing: both the authoritative column and the
    // stored reservation body now advertise an expiry in the past.
    let stale_at = Utc::now() - ChronoDuration::minutes(5);
    let updated = sqlx::query(
        "UPDATE archive_imports SET upload_expires_at=$3, upload_reservation=jsonb_set(upload_reservation,'{expiresAt}',to_jsonb($4::text)), updated_at=now() WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(import_uuid)
    .bind(stale_at)
    .bind(stale_at.to_rfc3339())
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(updated.rows_affected(), 1);

    let replay = call(
        &app,
        Method::POST,
        "/v1/archive-imports",
        None,
        &headers,
        Some(body.clone()),
    )
    .await;
    assert_eq!(replay.status, StatusCode::CREATED, "{}", replay.text());
    let replay_body = replay.json();
    assert_eq!(
        replay_body["id"], import_id,
        "replay keeps the same import id"
    );
    let expires_at: DateTime<Utc> = replay_body["expiresAt"]
        .as_str()
        .expect("expiresAt")
        .parse()
        .expect("RFC3339 expiresAt");
    assert!(
        expires_at > Utc::now(),
        "an expired reservation replay must return a usable expiry, got {expires_at}"
    );
    let presigns = blob
        .calls()
        .iter()
        .filter(|call| matches!(call, BlobCall::Presign { key, .. } if key == &storage_key))
        .count();
    assert_eq!(
        presigns, 2,
        "an expired replay re-signs the stored key instead of returning the stale body"
    );
    let stored_expiry: DateTime<Utc> = sqlx::query_scalar(
        "SELECT upload_expires_at FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(import_uuid)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(
        (stored_expiry.timestamp_micros() - expires_at.timestamp_micros()).abs() <= 1,
        "the authoritative expiry must match the re-signed body: {stored_expiry} vs {expires_at}"
    );

    // The replayed reservation must get past complete's expiry check. A missing
    // object could still fail later, but UPLOAD_EXPIRED must not appear.
    blob.put(
        &storage_key,
        "\"etag-replayed\"",
        "application/zip",
        &b"PK synthetic"[..],
    );
    let complete = call(
        &app,
        Method::POST,
        &format!("/v1/archive-imports/{import_id}/complete"),
        None,
        &with_idempotency(bearer_headers(&token), "archive-presign-complete"),
        None,
    )
    .await;
    assert_eq!(complete.status, StatusCode::ACCEPTED, "{}", complete.text());
    assert_eq!(complete.json()["status"], "queued");

    // Completion moved the row off awaiting_upload: a reserve replay must not
    // mint another upload URL for it.
    blob.clear_calls();
    let closed = call(
        &app,
        Method::POST,
        "/v1/archive-imports",
        None,
        &headers,
        Some(body),
    )
    .await;
    assert_eq!(closed.status, StatusCode::CONFLICT, "{}", closed.text());
    closed.assert_problem_json();
    assert_eq!(
        closed.problem_code().as_deref(),
        Some("UPLOAD_RESERVATION_CLOSED")
    );
    assert!(
        blob.calls().is_empty(),
        "a closed reservation is rejected before presigning"
    );
    let imports: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM archive_imports WHERE tenant_id=$1 AND user_id=$2",
    )
    .bind(tenant_id)
    .bind(user_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(imports, 1, "replays never create a second import row");
}

#[tokio::test]
async fn archive_cursor_preserves_date_and_uuid_order_across_pages() {
    ensure_migrated().await;
    let pool = app_pool().await;
    let mock = Arc::new(MockWorkos::new());
    let app = build_app(pool.clone(), mock.clone(), KEY_K1_JSON);
    let (session, token) = login_native(&app, &mock, &unique_workos_id("archive-cursor")).await;
    let user = Uuid::parse_str(session["user"]["id"].as_str().unwrap()).unwrap();
    let oldest = Uuid::from_u128(4);
    let tied_first = Uuid::from_u128(1);
    let tied_second = Uuid::from_u128(2);
    let newest = Uuid::from_u128(3);
    let now = Utc::now();
    for (id, date, status) in [
        (oldest, now - ChronoDuration::days(1), "deleted"),
        (tied_second, now, "parsing"),
        (tied_first, now, "ready"),
        (newest, now + ChronoDuration::days(1), "rejected"),
    ] {
        sqlx::query(
            "INSERT INTO archive_imports (tenant_id, user_id, id, platform, created_at, status, raw_storage_key)
             SELECT tenant_id, id, $2, 'x', $3, $4, $2::uuid::text FROM users WHERE id=$1",
        )
        .bind(user)
        .bind(id)
        .bind(date)
        .bind(status)
        .execute(&pool)
        .await
        .unwrap();
    }

    let headers = bearer_headers(&token);
    for (filter, expected) in [
        ("", vec![oldest, tied_first, tied_second, newest]),
        ("&scanRelevant=true", vec![tied_first, tied_second, newest]),
    ] {
        let mut cursor = String::new();
        let mut actual = Vec::new();
        loop {
            let page = call(
                &app,
                Method::GET,
                &format!("/v1/archive-imports?limit=1{filter}{cursor}"),
                None,
                &headers,
                None,
            )
            .await;
            assert_eq!(page.status, StatusCode::OK, "{}", page.text());
            let body = page.json();
            let items = body["items"].as_array().unwrap();
            assert_eq!(items.len(), 1);
            actual.push(Uuid::parse_str(items[0]["id"].as_str().unwrap()).unwrap());
            let Some(next) = body["nextCursor"].as_str() else {
                break;
            };
            assert!(
                actual.len() < expected.len(),
                "pagination did not terminate"
            );
            cursor = format!("&cursor={next}");
        }
        assert_eq!(actual, expected);
    }
}

#[tokio::test]
async fn list_get_and_delete_are_tenant_scoped_sanitized_and_preserve_shared_content() {
    ensure_migrated().await;
    let pool = app_pool().await;
    let mock = Arc::new(MockWorkos::new());
    let app = build_app(pool.clone(), mock.clone(), KEY_K1_JSON);
    let (owner_session, owner_token) =
        login_native(&app, &mock, &unique_workos_id("archive-owner")).await;
    let (_other_session, other_token) =
        login_native(&app, &mock, &unique_workos_id("archive-other")).await;
    let create_headers = with_idempotency(bearer_headers(&owner_token), "archive-owner-create");
    let create = call(
        &app,
        Method::POST,
        "/v1/archive-imports",
        None,
        &create_headers,
        Some(json!({
            "platform":"x",
            "contentLength":64,
            "contentType":"application/octet-stream"
        })),
    )
    .await;
    assert_eq!(create.status, StatusCode::CREATED, "{}", create.text());
    let import_id = create.json()["id"].as_str().unwrap().to_string();
    let import_uuid = Uuid::parse_str(&import_id).unwrap();
    let owner_user_id =
        Uuid::parse_str(owner_session["user"]["id"].as_str().expect("owner user id")).unwrap();
    let tenant_id: Uuid = sqlx::query_scalar("SELECT tenant_id FROM users WHERE id=$1")
        .bind(owner_user_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let second_import = fixtures::create_import(&pool, tenant_id, owner_user_id, "x")
        .await
        .expect("second import sharing canonical content");
    let shared_item = fixtures::insert_content_item(
        &pool,
        tenant_id,
        owner_user_id,
        "x",
        "post",
        "owner_authored",
        Some("synthetic shared canonical content"),
    )
    .await
    .unwrap();
    for linked_import in [import_uuid, second_import.id] {
        sqlx::query(
            "INSERT INTO archive_import_content_items(tenant_id,import_id,content_item_id) VALUES($1,$2,$3)",
        )
        .bind(tenant_id)
        .bind(linked_import)
        .bind(shared_item.id)
        .execute(&pool)
        .await
        .unwrap();
    }

    let get = call(
        &app,
        Method::GET,
        &format!("/v1/archive-imports/{import_id}"),
        None,
        &bearer_headers(&owner_token),
        None,
    )
    .await;
    assert_eq!(get.status, StatusCode::OK, "{}", get.text());
    assert_archive_response_is_sanitized(&get.json(), &import_id);

    let list = call(
        &app,
        Method::GET,
        "/v1/archive-imports?platform=x&status=awaiting_upload&limit=1",
        None,
        &bearer_headers(&owner_token),
        None,
    )
    .await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.text());
    assert_eq!(list.json()["items"].as_array().unwrap().len(), 1);
    assert_archive_response_is_sanitized(&list.json()["items"][0], &import_id);
    assert_eq!(list.json()["nextCursor"], Value::Null);

    let wrong_tenant = call(
        &app,
        Method::GET,
        &format!("/v1/archive-imports/{import_id}"),
        None,
        &bearer_headers(&other_token),
        None,
    )
    .await;
    assert_eq!(wrong_tenant.status, StatusCode::NOT_FOUND);
    let wrong_delete_headers =
        with_idempotency(bearer_headers(&other_token), "archive-other-delete");
    let wrong_delete = call(
        &app,
        Method::DELETE,
        &format!("/v1/archive-imports/{import_id}"),
        None,
        &wrong_delete_headers,
        None,
    )
    .await;
    assert_eq!(wrong_delete.status, StatusCode::NOT_FOUND);
    let wrong_complete_headers =
        with_idempotency(bearer_headers(&other_token), "archive-other-complete");
    let wrong_complete = call(
        &app,
        Method::POST,
        &format!("/v1/archive-imports/{import_id}/complete"),
        None,
        &wrong_complete_headers,
        None,
    )
    .await;
    assert_eq!(wrong_complete.status, StatusCode::NOT_FOUND);

    let delete_headers = with_idempotency(bearer_headers(&owner_token), "archive-owner-delete");
    let delete = call(
        &app,
        Method::DELETE,
        &format!("/v1/archive-imports/{import_id}"),
        None,
        &delete_headers,
        None,
    )
    .await;
    assert_eq!(delete.status, StatusCode::ACCEPTED, "{}", delete.text());
    assert_eq!(delete.json(), json!({"id":import_id,"status":"deleting"}));
    let deleting_status: String =
        sqlx::query_scalar("SELECT status FROM archive_imports WHERE tenant_id=$1 AND id=$2")
            .bind(tenant_id)
            .bind(import_uuid)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(deleting_status, "deleting");
    let purge_jobs: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM work_items WHERE tenant_id=$1 AND kind='import.purge_raw' AND payload->>'import_id'=$2",
    )
    .bind(tenant_id)
    .bind(import_id.clone())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(purge_jobs, 1, "DELETE enqueues one raw/staging purge");
    let delete_replay = call(
        &app,
        Method::DELETE,
        &format!("/v1/archive-imports/{import_id}"),
        None,
        &delete_headers,
        None,
    )
    .await;
    assert_eq!(delete_replay.status, StatusCode::ACCEPTED);
    assert_eq!(delete_replay.json(), delete.json());
    let purge_jobs_after_replay: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM work_items WHERE tenant_id=$1 AND kind='import.purge_raw' AND payload->>'import_id'=$2",
    )
    .bind(tenant_id)
    .bind(import_id.clone())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        purge_jobs_after_replay, 1,
        "DELETE replay does not enqueue twice"
    );
    let shared_survives: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM content_items c JOIN archive_import_content_items l ON l.tenant_id=c.tenant_id AND l.content_item_id=c.id WHERE c.tenant_id=$1 AND c.id=$2 AND l.import_id=$3",
    )
    .bind(tenant_id)
    .bind(shared_item.id)
    .bind(second_import.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        shared_survives, 1,
        "deleting one import preserves canonical content referenced by another import"
    );
}

#[tokio::test]
async fn complete_verifies_uploaded_object_once_pins_its_etag_and_replays_without_reheading() {
    ensure_migrated().await;
    let pool = app_pool().await;
    let workos = Arc::new(MockWorkos::new());
    let blob = Arc::new(InMemoryBlobStore::default());
    let app = build_app_with_blob_store(pool.clone(), workos.clone(), KEY_K1_JSON, blob.clone());
    let (session, token) = login_native(&app, &workos, &unique_workos_id("archive-complete")).await;
    let reserve = call(
        &app,
        Method::POST,
        "/v1/archive-imports",
        None,
        &with_idempotency(bearer_headers(&token), "archive-complete-reserve"),
        Some(json!({
            "platform": "reddit",
            "contentLength": 12,
            "contentType": "application/zip"
        })),
    )
    .await;
    assert_eq!(reserve.status, StatusCode::CREATED, "{}", reserve.text());
    let reservation = reserve.json();
    let import_id = reservation["id"].as_str().unwrap();
    let storage_key = reserved_key(&reservation);
    blob.put(
        storage_key,
        "\"etag-a\"",
        "application/zip",
        &b"PK synthetic"[..],
    );
    blob.clear_calls();

    let mut nonempty_headers = with_idempotency(bearer_headers(&token), "archive-complete-body");
    nonempty_headers.push(("content-length", "1".into()));
    let nonempty = call(
        &app,
        Method::POST,
        &format!("/v1/archive-imports/{import_id}/complete"),
        None,
        &nonempty_headers,
        Some(json!({"clientVersion": "must-not-be-trusted"})),
    )
    .await;
    assert_eq!(
        nonempty.status,
        StatusCode::BAD_REQUEST,
        "{}",
        nonempty.text()
    );
    assert!(
        blob.calls().is_empty(),
        "a nonempty completion body is rejected before object storage is consulted"
    );

    let complete_headers = with_idempotency(bearer_headers(&token), "archive-complete-empty");
    let first = call(
        &app,
        Method::POST,
        &format!("/v1/archive-imports/{import_id}/complete"),
        None,
        &complete_headers,
        None,
    )
    .await;
    assert_eq!(first.status, StatusCode::ACCEPTED, "{}", first.text());
    assert_eq!(first.json()["status"], "queued");
    assert_eq!(
        blob.calls(),
        vec![BlobCall::Head {
            key: storage_key.into()
        }],
        "completion verifies the uploaded object exactly once before pinning its ETag"
    );

    let import_uuid = Uuid::parse_str(import_id).unwrap();
    let user_id = Uuid::parse_str(session["user"]["id"].as_str().unwrap()).unwrap();
    let tenant_id: Uuid = sqlx::query_scalar("SELECT tenant_id FROM users WHERE id=$1")
        .bind(user_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let pinned: (String, Option<String>, bool) = sqlx::query_as(
        "SELECT status,raw_storage_etag,raw_delete_after IS NOT NULL FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(import_uuid)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(pinned, ("queued".into(), Some("\"etag-a\"".into()), true));
    let jobs: Vec<(String, serde_json::Value)> = sqlx::query_as(
        "SELECT kind,payload FROM work_items WHERE tenant_id=$1 AND payload->>'import_id'=$2",
    )
    .bind(tenant_id)
    .bind(import_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        jobs,
        vec![(
            "import.normalize".into(),
            json!({
                "import_id": import_id,
                "key": storage_key,
                "etag": "\"etag-a\""
            })
        )],
        "the queued worker payload contains only the server-pinned key and ETag"
    );

    blob.put(
        storage_key,
        "\"etag-b\"",
        "application/zip",
        &b"PK replacement"[..],
    );
    let replay = call(
        &app,
        Method::POST,
        &format!("/v1/archive-imports/{import_id}/complete"),
        None,
        &complete_headers,
        None,
    )
    .await;
    assert_eq!(replay.status, StatusCode::ACCEPTED, "{}", replay.text());
    assert_eq!(replay.json(), first.json());
    assert_eq!(
        blob.calls(),
        vec![BlobCall::Head {
            key: storage_key.into()
        }],
        "completion replay never replaces the pin with a newer object"
    );
    let job_count: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM work_items WHERE tenant_id=$1 AND kind='import.normalize' AND payload->>'import_id'=$2",
    )
    .bind(tenant_id)
    .bind(import_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(job_count, 1, "completion replay cannot enqueue twice");
}

#[tokio::test]
async fn complete_rejects_missing_length_and_type_mismatches_without_pinning_or_enqueuing() {
    ensure_migrated().await;
    let pool = app_pool().await;
    let workos = Arc::new(MockWorkos::new());
    let blob = Arc::new(InMemoryBlobStore::default());
    let app = build_app_with_blob_store(pool.clone(), workos.clone(), KEY_K1_JSON, blob.clone());
    let (session, token) = login_native(&app, &workos, &unique_workos_id("archive-mismatch")).await;
    let user_id = Uuid::parse_str(session["user"]["id"].as_str().unwrap()).unwrap();
    let tenant_id: Uuid = sqlx::query_scalar("SELECT tenant_id FROM users WHERE id=$1")
        .bind(user_id)
        .fetch_one(&pool)
        .await
        .unwrap();

    for (name, stored, stored_type, expected_code) in [
        ("missing", None, "application/zip", "UPLOAD_NOT_FOUND"),
        (
            "wrong-length",
            Some(&b"PK short"[..]),
            "application/zip",
            "INTEGRITY_MISMATCH",
        ),
        (
            "wrong-type",
            Some(&b"PK exact!!"[..]),
            "application/octet-stream",
            "INTEGRITY_MISMATCH",
        ),
    ] {
        let reserve = call(
            &app,
            Method::POST,
            "/v1/archive-imports",
            None,
            &with_idempotency(
                bearer_headers(&token),
                &format!("archive-mismatch-reserve-{name}"),
            ),
            Some(json!({
                "platform": "reddit",
                "contentLength": 10,
                "contentType": "application/zip"
            })),
        )
        .await;
        assert_eq!(
            reserve.status,
            StatusCode::CREATED,
            "case {name}: {}",
            reserve.text()
        );
        let body = reserve.json();
        let import_id = body["id"].as_str().unwrap();
        let storage_key = reserved_key(&body);
        if let Some(bytes) = stored {
            blob.put(storage_key, format!("\"etag-{name}\""), stored_type, bytes);
        }

        let response = call(
            &app,
            Method::POST,
            &format!("/v1/archive-imports/{import_id}/complete"),
            None,
            &with_idempotency(
                bearer_headers(&token),
                &format!("archive-mismatch-complete-{name}"),
            ),
            None,
        )
        .await;
        assert_eq!(
            response.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "case {name}: {}",
            response.text()
        );
        assert_eq!(
            response.problem_code().as_deref(),
            Some(expected_code),
            "case {name}"
        );
        let state: (String, Option<String>) = sqlx::query_as(
            "SELECT status,raw_storage_etag FROM archive_imports WHERE tenant_id=$1 AND id=$2",
        )
        .bind(tenant_id)
        .bind(Uuid::parse_str(import_id).unwrap())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            state,
            ("awaiting_upload".into(), None),
            "case {name}: a failed completion cannot pin or advance the import"
        );
        let jobs: i64 = sqlx::query_scalar(
            "SELECT count(*)::bigint FROM work_items WHERE tenant_id=$1 AND kind='import.normalize' AND payload->>'import_id'=$2",
        )
        .bind(tenant_id)
        .bind(import_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            jobs, 0,
            "case {name}: mismatch cannot enqueue normalization"
        );
    }
}
