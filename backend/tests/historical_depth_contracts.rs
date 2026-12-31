//! CRO-31: backfill, ordering, deleted-content identity, gaps and dates.
//! Requires migrated local Postgres:
//! `cargo test --locked --test historical_depth_contracts -- --ignored --test-threads=1`
mod common;

use axum::http::{Method, StatusCode};
use common::blob::InMemoryBlobStore;
use common::fixtures;
use common::*;
use ghostpost_backend::domain::content_identity::{self, ArchiveKey};
use ghostpost_backend::jobs::archive_import::{
    fail_terminal, normalize, reject_if_deterministic, NormalizeOutcome,
};
use ghostpost_backend::jobs::{cancel, purge_content};
use ghostpost_backend::repository::work_items::WorkItem;
use hmac::{Hmac, Mac};
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use std::ffi::OsString;
use std::io::{Cursor, Write};
use std::sync::Arc;
use std::time::{Duration, Instant};
use uuid::Uuid;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

const KEY_V7: &str = r#"[{"version":7,"secret":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="}]"#;
const KEY_V8: &str = r#"[{"version":8,"secret":"AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE="}]"#;
const KEYS_V7_V8: &str = r#"[{"version":7,"secret":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="},{"version":8,"secret":"AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE="}]"#;

struct EnvRestore {
    name: &'static str,
    previous: Option<OsString>,
}

impl EnvRestore {
    fn set(name: &'static str, value: &str) -> Self {
        let previous = std::env::var_os(name);
        std::env::set_var(name, value);
        Self { name, previous }
    }
}

impl Drop for EnvRestore {
    fn drop(&mut self) {
        if let Some(previous) = self.previous.take() {
            std::env::set_var(self.name, previous);
        } else {
            std::env::remove_var(self.name);
        }
    }
}

/// Tests in this binary mutate `ARCHIVE_FINGERPRINT_KEYS`; keep them serial.
static ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn env_guard() -> tokio::sync::MutexGuard<'static, ()> {
    ENV_LOCK.lock().await
}

async fn migrated_pool() -> PgPool {
    ensure_migrated().await;
    app_pool().await
}

fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in entries {
        writer
            .start_file(
                *name,
                SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
            )
            .expect("start synthetic ZIP entry");
        writer.write_all(bytes).expect("write synthetic ZIP entry");
    }
    writer.finish().expect("finish synthetic ZIP").into_inner()
}

fn x_zip(tweets: &str) -> Vec<u8> {
    zip(&[("data/tweets.js", tweets.as_bytes())])
}

/// Builds a complete X edit chain whose only surviving revision is `ids.last()`.
fn x_edit_archive(ids: &[&str], deleted: bool) -> Vec<u8> {
    let chain = serde_json::to_string(ids).unwrap();
    let records: Vec<String> = ids
        .iter()
        .map(|id| {
            if deleted {
                format!(
                    r#"{{"tweet":{{"id_str":"{id}","created_at":"Thu Jul 23 12:00:00 +0000 2026","edit_control":{{"edit_tweet_ids":{chain}}}}}}}"#
                )
            } else {
                format!(
                    r#"{{"tweet":{{"id_str":"{id}","full_text":"body {id}","created_at":"Thu Jul 23 12:00:00 +0000 2026","edit_control":{{"edit_tweet_ids":{chain}}}}}}}"#
                )
            }
        })
        .collect();
    let body = records.join(",\n");
    if deleted {
        zip(&[(
            "data/deleted-tweets.js",
            format!("window.YTD.deleted_tweets.part0 = [{body}]").as_bytes(),
        )])
    } else {
        x_zip(&format!("window.YTD.tweets.part0 = [{body}]"))
    }
}

fn reddit_zip(entries: &[(&str, &str)]) -> Vec<u8> {
    let owned: Vec<(&str, &[u8])> = entries
        .iter()
        .map(|(name, body)| (*name, body.as_bytes()))
        .collect();
    zip(&owned)
}

fn fingerprint(tenant_id: Uuid, user_id: Uuid, bytes: &[u8]) -> Vec<u8> {
    let mut mac = Hmac::<Sha256>::new_from_slice(&[0u8; 32]).unwrap();
    mac.update(tenant_id.as_bytes());
    mac.update(user_id.as_bytes());
    mac.update(&Sha256::digest(bytes));
    mac.finalize().into_bytes().to_vec()
}

async fn new_user(pool: &PgPool) -> (Uuid, Uuid) {
    let tenant = fixtures::create_tenant(pool).await.expect("tenant");
    let user = fixtures::create_user(pool, tenant.id, None, None, Some("Synthetic Depth User"))
        .await
        .expect("user");
    (tenant.id, user.id)
}

async fn queued_import(
    pool: &PgPool,
    tenant_id: Uuid,
    user_id: Uuid,
    platform: &str,
    bytes: &[u8],
    etag: &str,
    lease_owner: &str,
) -> (Uuid, String, WorkItem) {
    let import = fixtures::create_import(pool, tenant_id, user_id, platform)
        .await
        .expect("import");
    let key = format!("archive-imports/{}/source.zip", import.id);
    sqlx::query("UPDATE archive_imports SET status='queued',raw_storage_key=$3,raw_storage_etag=$4,byte_size=$5,content_type='application/zip',raw_delete_after=now()+interval '24 hours' WHERE tenant_id=$1 AND id=$2")
        .bind(tenant_id).bind(import.id).bind(&key).bind(etag).bind(bytes.len() as i64)
        .execute(pool).await.expect("pin import");
    let id: Uuid = sqlx::query_scalar("INSERT INTO work_items(tenant_id,subject_user_id,kind,payload,status,attempt_count,lease_owner,lease_expires_at,heartbeat_at) VALUES($1,$2,'import.normalize',$3,'running',1,$4,now()+interval '30 minutes',now()) RETURNING id")
        .bind(tenant_id).bind(user_id).bind(json!({"import_id": import.id, "key": key, "etag": etag})).bind(lease_owner)
        .fetch_one(pool).await.expect("running job");
    let item = fixtures::get(pool, tenant_id, id).await.unwrap().unwrap();
    (import.id, key, item)
}

async fn normalize_archive(
    pool: &PgPool,
    blob: &Arc<InMemoryBlobStore>,
    tenant_id: Uuid,
    user_id: Uuid,
    platform: &str,
    archive: Vec<u8>,
    etag: &str,
) -> Uuid {
    let (import_id, key, job) =
        queued_import(pool, tenant_id, user_id, platform, &archive, etag, "owner").await;
    blob.put(key, etag, "application/zip", archive.clone());
    assert_eq!(
        normalize(pool, blob.clone(), &job, "owner")
            .await
            .expect("normalize archive"),
        NormalizeOutcome::Completed
    );
    import_id
}

async fn ready_import(pool: &PgPool, tenant_id: Uuid, user_id: Uuid, platform: &str) -> Uuid {
    let import = fixtures::create_import(pool, tenant_id, user_id, platform)
        .await
        .expect("ready import");
    sqlx::query(
        "UPDATE archive_imports SET status='ready',finished_at=now(),updated_at=now() WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(import.id)
    .execute(pool)
    .await
    .expect("mark ready");
    import.id
}

async fn seed_content(
    pool: &PgPool,
    tenant_id: Uuid,
    user_id: Uuid,
    platform: &str,
    logical_id: &str,
    revision_id: &str,
    body: &str,
    content_created_at: Option<&str>,
) -> Uuid {
    sqlx::query_scalar(
        r#"
INSERT INTO content_items (
  tenant_id, user_id, platform, kind, authorship, body,
  source_logical_id, source_revision_id, content_state, content_created_at
)
VALUES ($1, $2, $3, 'post', 'owner_authored', $4, $5, $6, 'active', $7::timestamptz)
RETURNING id
"#,
    )
    .bind(tenant_id)
    .bind(user_id)
    .bind(platform)
    .bind(body)
    .bind(logical_id)
    .bind(revision_id)
    .bind(content_created_at)
    .fetch_one(pool)
    .await
    .expect("content item")
}

async fn link_import(pool: &PgPool, tenant_id: Uuid, import_id: Uuid, content_id: Uuid) {
    sqlx::query(
        "INSERT INTO archive_import_content_items(tenant_id,import_id,content_item_id) VALUES($1,$2,$3)",
    )
    .bind(tenant_id)
    .bind(import_id)
    .bind(content_id)
    .execute(pool)
    .await
    .expect("link content");
}

/// A legacy ready holder with two comments: `c1` still exists without a date,
/// while `c2` was purged before deleted-content identifiers existed.
async fn legacy_holder_with_purged_missing_post(
    pool: &PgPool,
    tenant_id: Uuid,
    user_id: Uuid,
) -> (Uuid, Vec<u8>, Uuid) {
    let archive = reddit_zip(&[(
        "comments.csv",
        "id,permalink,date,subreddit,parent,body\n\
         c1,/r/s/comments/p1/title/c1,2025-12-05 22:34:00 UTC,s,t3_p1,existing body\n\
         c2,/r/s/comments/p1/title/c2,2025-12-05 22:35:00 UTC,s,t3_p1,purged body\n",
    )]);
    let holder = ready_import(pool, tenant_id, user_id, "reddit").await;
    let existing = seed_content(
        pool,
        tenant_id,
        user_id,
        "reddit",
        "c1",
        "c1",
        "existing body",
        None,
    )
    .await;
    link_import(pool, tenant_id, holder, existing).await;
    let fp = fingerprint(tenant_id, user_id, &archive);
    sqlx::query(
        "UPDATE archive_imports SET archive_fingerprint=$3,fingerprint_key_version=7,coverage_gaps=NULL WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(holder)
    .bind(&fp)
    .execute(pool)
    .await
    .unwrap();
    (holder, archive, existing)
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires migrated local Postgres"]
async fn small_then_larger_archive_backfills_union_without_duplicates_and_updates_newer_revision() {
    let _env = env_guard().await;
    let _keys = EnvRestore::set("ARCHIVE_FINGERPRINT_KEYS", KEY_V7);
    let pool = migrated_pool().await;
    let (tenant_id, user_id) = new_user(&pool).await;
    let blob = Arc::new(InMemoryBlobStore::default());

    let small = x_zip(
        r#"window.YTD.tweets.part0 = [
          {"tweet":{"id_str":"10","full_text":"first body","created_at":"Thu Jul 23 12:00:00 +0000 2026"}},
          {"tweet":{"id_str":"20","full_text":"second body","created_at":"Thu Jul 23 12:02:00 +0000 2026"}}
        ]"#,
    );
    let larger = x_zip(
        r#"window.YTD.tweets.part0 = [
          {"tweet":{"id_str":"10","full_text":"first body","created_at":"Thu Jul 23 12:00:00 +0000 2026","edit_control":{"edit_tweet_ids":["10","11","12"]}}},
          {"tweet":{"id_str":"11","full_text":"middle body","created_at":"Thu Jul 23 12:00:30 +0000 2026","edit_control":{"edit_tweet_ids":["10","11","12"]}}},
          {"tweet":{"id_str":"12","full_text":"first revised","created_at":"Thu Jul 23 12:01:00 +0000 2026","edit_control":{"edit_tweet_ids":["10","11","12"]}}},
          {"tweet":{"id_str":"20","full_text":"second body","created_at":"Thu Jul 23 12:02:00 +0000 2026"}},
          {"tweet":{"id_str":"5","full_text":"older body","created_at":"Thu Jul 23 11:00:00 +0000 2026"}}
        ]"#,
    );

    let first = normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "x",
        small,
        "\"etag-small\"",
    )
    .await;
    let second = normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "x",
        larger,
        "\"etag-larger\"",
    )
    .await;

    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT source_logical_id, source_revision_id, body FROM content_items WHERE tenant_id=$1 AND user_id=$2 ORDER BY source_logical_id",
    )
    .bind(tenant_id)
    .bind(user_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        rows,
        vec![
            ("10".into(), "12".into(), "first revised".into()),
            ("20".into(), "20".into(), "second body".into()),
            ("5".into(), "5".into(), "older body".into()),
        ],
        "a larger re-import inserts older items and updates overlapping revisions without duplicates"
    );
    let links: Vec<(Uuid, i64, Option<i32>)> = sqlx::query_as(
        r#"
SELECT a.id, (SELECT count(*) FROM archive_import_content_items l WHERE l.tenant_id=a.tenant_id AND l.import_id=a.id), a.item_count
FROM archive_imports a WHERE a.tenant_id=$1 AND a.id = ANY($2) ORDER BY a.created_at, a.id
"#,
    )
    .bind(tenant_id)
    .bind(vec![first, second])
    .fetch_all(&pool)
    .await
    .unwrap();
    let first_state = links.iter().find(|(id, _, _)| *id == first).unwrap();
    let second_state = links.iter().find(|(id, _, _)| *id == second).unwrap();
    assert_eq!((first_state.1, first_state.2), (2, Some(2)));
    assert_eq!((second_state.1, second_state.2), (3, Some(3)));
    let scans: i64 = sqlx::query_scalar("SELECT count(*)::bigint FROM scans WHERE tenant_id=$1")
        .bind(tenant_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(scans, 0, "backfill never starts a scan");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires migrated local Postgres"]
async fn older_archive_after_newer_keeps_newer_x_revision_and_unknown_order_keeps_existing() {
    let _env = env_guard().await;
    let _keys = EnvRestore::set("ARCHIVE_FINGERPRINT_KEYS", KEY_V7);
    let pool = migrated_pool().await;
    let (tenant_id, user_id) = new_user(&pool).await;
    let blob = Arc::new(InMemoryBlobStore::default());

    let newer = x_zip(
        r#"window.YTD.tweets.part0 = [
          {"tweet":{"id_str":"10","full_text":"older text","created_at":"Thu Jul 23 12:00:00 +0000 2026","edit_control":{"edit_tweet_ids":["10","11","12"]}}},
          {"tweet":{"id_str":"11","full_text":"middle text","created_at":"Thu Jul 23 12:00:30 +0000 2026","edit_control":{"edit_tweet_ids":["10","11","12"]}}},
          {"tweet":{"id_str":"12","full_text":"newer text","created_at":"Thu Jul 23 12:01:00 +0000 2026","edit_control":{"edit_tweet_ids":["10","11","12"]}}}
        ]"#,
    );
    let older = x_zip(
        r#"window.YTD.tweets.part0 = [
          {"tweet":{"id_str":"10","full_text":"stale text","created_at":"Thu Jul 23 12:00:00 +0000 2026"}}
        ]"#,
    );
    normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "x",
        newer,
        "\"etag-newer\"",
    )
    .await;
    let older_import = normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "x",
        older,
        "\"etag-older\"",
    )
    .await;

    let x_row: (String, String) = sqlx::query_as(
        "SELECT source_revision_id, body FROM content_items WHERE tenant_id=$1 AND source_logical_id='10'",
    )
    .bind(tenant_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        x_row,
        ("12".into(), "newer text".into()),
        "an older X archive uploaded later cannot replace a newer revision"
    );
    let x_links: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM archive_import_content_items WHERE tenant_id=$1 AND import_id=$2",
    )
    .bind(tenant_id)
    .bind(older_import)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        x_links, 1,
        "the older import still links the canonical item"
    );

    let first_reddit = reddit_zip(&[(
        "comments.csv",
        "id,permalink,date,subreddit,parent,body\nc1,/r/s/comments/p1/title/c1,2026-07-23T12:01:00Z,s,t3_p1,first body\n",
    )]);
    let second_reddit = reddit_zip(&[(
        "comments.csv",
        "id,permalink,date,subreddit,parent,body\nc1,/r/s/comments/p1/title/c1,2026-07-23T12:01:00Z,s,t3_p1,second body\n",
    )]);
    normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "reddit",
        first_reddit,
        "\"etag-reddit-1\"",
    )
    .await;
    normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "reddit",
        second_reddit,
        "\"etag-reddit-2\"",
    )
    .await;
    let reddit_body: String = sqlx::query_scalar(
        "SELECT body FROM content_items WHERE tenant_id=$1 AND source_logical_id='c1'",
    )
    .bind(tenant_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        reddit_body, "first body",
        "when revision ordering cannot be known, existing content wins"
    );
    let reddit_rows: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM content_items WHERE tenant_id=$1 AND source_logical_id='c1'",
    )
    .bind(tenant_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(reddit_rows, 1);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires migrated local Postgres"]
async fn delete_local_then_reimport_stays_gone_with_only_keyed_identifier() {
    let _env = env_guard().await;
    let _keys = EnvRestore::set("ARCHIVE_FINGERPRINT_KEYS", KEY_V7);
    let pool = migrated_pool().await;
    let blob = Arc::new(InMemoryBlobStore::default());
    let mock = Arc::new(MockWorkos::new());
    let app = build_app_with_blob_store(pool.clone(), mock.clone(), KEY_K1_JSON, blob.clone());

    let mut jar = CookieJar::new();
    let workos = unique_workos_id("depth_delete");
    login_web(&app, &mock, &mut jar, &workos).await;
    let tenant_id =
        sqlx::query_scalar::<_, Uuid>("SELECT tenant_id FROM users WHERE workos_user_id=$1")
            .bind(&workos)
            .fetch_one(&pool)
            .await
            .unwrap();
    let user_id = sqlx::query_scalar::<_, Uuid>("SELECT id FROM users WHERE workos_user_id=$1")
        .bind(&workos)
        .fetch_one(&pool)
        .await
        .unwrap();
    fixtures::grant_free_beta(&pool, tenant_id, user_id)
        .await
        .unwrap();

    let import_id = ready_import(&pool, tenant_id, user_id, "x").await;
    let content_id = seed_content(
        &pool,
        tenant_id,
        user_id,
        "x",
        "123",
        "123",
        "secret body",
        Some("2025-12-05T22:34:00Z"),
    )
    .await;
    sqlx::query(
        "UPDATE content_items SET source_url='https://x.com/i/web/status/123' WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(content_id)
    .execute(&pool)
    .await
    .unwrap();
    link_import(&pool, tenant_id, import_id, content_id).await;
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

    let csrf = fetch_csrf(&app, &mut jar).await;
    let mut headers = web_mutation_headers(&csrf);
    headers.push(("idempotency-key", format!("delete-{}", Uuid::new_v4())));
    let deleted = call(
        &app,
        Method::POST,
        &format!("/v1/flags/{flag_id}/review-actions"),
        Some(&mut jar),
        &headers,
        Some(json!({"action":"delete_local","expectedStatus":"open"})),
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK, "{}", deleted.text());

    let purge_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM work_items WHERE tenant_id=$1 AND kind='purge_content' AND dedupe_key=$2::text",
    )
    .bind(tenant_id)
    .bind(content_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let purge_item = fixtures::get(&pool, tenant_id, purge_id)
        .await
        .unwrap()
        .unwrap();
    purge_content::handle(&pool, &purge_item)
        .await
        .expect("purge content");

    let content_left: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM content_items WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(content_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(content_left, 0, "delete_local purges the content row");
    let flags_left: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM flagged_posts WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(flag_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(flags_left, 0, "delete_local purges flags and evidence");
    let retained: Vec<(i16, Vec<u8>)> = sqlx::query_as(
        "SELECT key_version, identifier FROM deleted_content_keys WHERE tenant_id=$1 AND user_id=$2",
    )
    .bind(tenant_id)
    .bind(user_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    let expected = content_identity::deleted_content_identifier(
        &ArchiveKey {
            version: 7,
            secret: [0u8; 32],
        },
        tenant_id,
        "x",
        "123",
    );
    assert_eq!(retained.len(), 1);
    assert_eq!(retained[0].0, 7);
    assert_eq!(retained[0].1.as_slice(), expected.as_slice());

    let reimport = x_zip(
        r#"window.YTD.tweets.part0 = [
          {"tweet":{"id_str":"123","full_text":"secret body again","created_at":"Thu Jul 23 12:00:00 +0000 2026"}}
        ]"#,
    );
    let reimport_id = normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "x",
        reimport,
        "\"etag-reimport\"",
    )
    .await;
    let content_after: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM content_items WHERE tenant_id=$1 AND user_id=$2",
    )
    .bind(tenant_id)
    .bind(user_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        content_after, 0,
        "a later archive cannot restore a deleted post"
    );
    let reimport_links: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM archive_import_content_items WHERE tenant_id=$1 AND import_id=$2",
    )
    .bind(tenant_id)
    .bind(reimport_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(reimport_links, 0);

    let coverage = call(&app, Method::GET, "/v1/coverage", Some(&mut jar), &[], None).await;
    assert_eq!(coverage.status, StatusCode::OK, "{}", coverage.text());
    let platforms = coverage.json()["platforms"].as_array().unwrap().clone();
    let x = platforms
        .iter()
        .find(|p| p["platform"] == "x")
        .expect("ready x import still lists coverage");
    assert_eq!(x["itemCount"], 0);
    assert!(x["earliest"].is_null());
    assert!(x["latest"].is_null());
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires migrated local Postgres"]
async fn deletion_pending_before_import_commit_stays_deleted() {
    let _env = env_guard().await;
    let _keys = EnvRestore::set("ARCHIVE_FINGERPRINT_KEYS", KEY_V7);
    let pool = migrated_pool().await;
    let (tenant_id, user_id) = new_user(&pool).await;
    let blob = Arc::new(InMemoryBlobStore::default());
    let old_import = ready_import(&pool, tenant_id, user_id, "x").await;
    let content_id = seed_content(
        &pool,
        tenant_id,
        user_id,
        "x",
        "123",
        "123",
        "old body",
        Some("2025-12-05T22:34:00Z"),
    )
    .await;
    link_import(&pool, tenant_id, old_import, content_id).await;
    sqlx::query("UPDATE content_items SET deletion_pending_at=now() WHERE tenant_id=$1 AND id=$2")
        .bind(tenant_id)
        .bind(content_id)
        .execute(&pool)
        .await
        .unwrap();

    let archive = x_zip(
        r#"window.YTD.tweets.part0 = [
          {"tweet":{"id_str":"123","full_text":"new body","created_at":"Thu Jul 23 12:00:00 +0000 2026"}}
        ]"#,
    );
    let import_id = normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "x",
        archive,
        "\"etag-pending\"",
    )
    .await;
    let pending: (Option<String>, bool) = sqlx::query_as(
        "SELECT body, deletion_pending_at IS NOT NULL FROM content_items WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(content_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        pending,
        (Some("old body".into()), true),
        "a pending deletion is not overwritten or made readable by an import"
    );
    let links: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM archive_import_content_items WHERE tenant_id=$1 AND import_id=$2",
    )
    .bind(tenant_id)
    .bind(import_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(links, 0);
    let item_count: Option<i32> =
        sqlx::query_scalar("SELECT item_count FROM archive_imports WHERE tenant_id=$1 AND id=$2")
            .bind(tenant_id)
            .bind(import_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(item_count, Some(0));

    let purge_item = fixtures::enqueue(
        &pool,
        tenant_id,
        Some(user_id),
        "purge_content",
        json!({"contentItemId": content_id.to_string()}),
        Some(&content_id.to_string()),
        0,
        5,
    )
    .await
    .unwrap();
    purge_content::handle(&pool, &purge_item)
        .await
        .expect("purge pending content");
    let content_left: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM content_items WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(content_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(content_left, 0);
    let identifiers: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM deleted_content_keys WHERE tenant_id=$1 AND user_id=$2",
    )
    .bind(tenant_id)
    .bind(user_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        identifiers, 1,
        "pending commit and purge keep one identifier"
    );

    let again = x_zip(
        r#"window.YTD.tweets.part0 = [
          {"tweet":{"id_str":"123","full_text":"again body","created_at":"Thu Jul 23 12:00:00 +0000 2026"}}
        ]"#,
    );
    normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "x",
        again,
        "\"etag-again\"",
    )
    .await;
    let content_after: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM content_items WHERE tenant_id=$1 AND user_id=$2",
    )
    .bind(tenant_id)
    .bind(user_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(content_after, 0);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires migrated local Postgres"]
async fn purge_and_import_commit_race_keeps_post_deleted() {
    let _env = env_guard().await;
    let _keys = EnvRestore::set("ARCHIVE_FINGERPRINT_KEYS", KEY_V7);
    let pool = migrated_pool().await;
    let (tenant_id, user_id) = new_user(&pool).await;
    let blob = Arc::new(InMemoryBlobStore::default());
    let old_import = ready_import(&pool, tenant_id, user_id, "x").await;
    let content_id = seed_content(
        &pool,
        tenant_id,
        user_id,
        "x",
        "123",
        "123",
        "old body",
        Some("2025-12-05T22:34:00Z"),
    )
    .await;
    link_import(&pool, tenant_id, old_import, content_id).await;
    let purge_item = fixtures::enqueue(
        &pool,
        tenant_id,
        Some(user_id),
        "purge_content",
        json!({"contentItemId": content_id.to_string()}),
        Some(&content_id.to_string()),
        0,
        5,
    )
    .await
    .unwrap();

    let archive = x_zip(
        r#"window.YTD.tweets.part0 = [
          {"tweet":{"id_str":"123","full_text":"race body","created_at":"Thu Jul 23 12:00:00 +0000 2026"}}
        ]"#,
    );
    let (import_id, key, job) = queued_import(
        &pool,
        tenant_id,
        user_id,
        "x",
        &archive,
        "\"etag-race\"",
        "owner",
    )
    .await;
    blob.put(key, "\"etag-race\"", "application/zip", archive);

    let seeded_logical: Option<String> = sqlx::query_scalar(
        "SELECT source_logical_id FROM content_items WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(content_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(seeded_logical.as_deref(), Some("123"));

    let lock = content_identity::content_lock_key(tenant_id);
    let mut blocker = pool.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(lock)
        .execute(&mut *blocker)
        .await
        .unwrap();
    let high = ((lock as u64) >> 32) as i64;
    let low = (lock as u64 & 0xffff_ffff) as i64;
    let held: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM pg_locks WHERE locktype='advisory' AND granted AND classid::bigint=$1 AND objid::bigint=$2)",
    )
    .bind(high)
    .bind(low)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(held, "blocker must hold the identity lock");

    let waiting_count = |pool: PgPool, high: i64, low: i64| async move {
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*)::bigint FROM pg_locks \
             WHERE locktype='advisory' AND NOT granted \
               AND classid::bigint=$1 AND objid::bigint=$2",
        )
        .bind(high)
        .bind(low)
        .fetch_one(&pool)
        .await
        .unwrap()
    };

    let purge_pool = pool.clone();
    let purge_task =
        tokio::spawn(async move { purge_content::handle(&purge_pool, &purge_item).await });
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if purge_task.is_finished() {
            panic!(
                "purge finished before waiting on identity lock: {:?}",
                purge_task.await.unwrap()
            );
        }
        if waiting_count(pool.clone(), high, low).await >= 1 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "purge must wait on identity lock"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let import_pool = pool.clone();
    let import_blob = blob.clone();
    let import_task =
        tokio::spawn(async move { normalize(&import_pool, import_blob, &job, "owner").await });
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if import_task.is_finished() {
            panic!(
                "import finished before waiting on identity lock: {:?}",
                import_task.await.unwrap()
            );
        }
        if waiting_count(pool.clone(), high, low).await >= 2 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "import must wait on identity lock"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    blocker.commit().await.unwrap();

    assert!(purge_task.await.unwrap().is_ok());
    assert_eq!(
        import_task.await.unwrap().expect("import task"),
        NormalizeOutcome::Completed
    );

    let content_left: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM content_items WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(content_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(content_left, 0, "the raced post stays purged");
    let identifiers: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM deleted_content_keys WHERE tenant_id=$1 AND user_id=$2",
    )
    .bind(tenant_id)
    .bind(user_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(identifiers, 1);
    let links: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM archive_import_content_items WHERE tenant_id=$1 AND content_item_id=$2",
    )
    .bind(tenant_id)
    .bind(content_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(links, 0);
    let import_status: String =
        sqlx::query_scalar("SELECT status FROM archive_imports WHERE tenant_id=$1 AND id=$2")
            .bind(tenant_id)
            .bind(import_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(import_status, "ready");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires migrated local Postgres"]
async fn deleted_identifier_matches_previous_key_versions_and_new_deletes_use_current() {
    let _env = env_guard().await;
    let _keys = EnvRestore::set("ARCHIVE_FINGERPRINT_KEYS", KEY_V7);
    let pool = migrated_pool().await;
    let (tenant_id, user_id) = new_user(&pool).await;
    let blob = Arc::new(InMemoryBlobStore::default());

    let first_import = ready_import(&pool, tenant_id, user_id, "x").await;
    let first_content = seed_content(
        &pool,
        tenant_id,
        user_id,
        "x",
        "500",
        "500",
        "first deleted",
        Some("2025-12-05T22:34:00Z"),
    )
    .await;
    link_import(&pool, tenant_id, first_import, first_content).await;
    let purge_item = fixtures::enqueue(
        &pool,
        tenant_id,
        Some(user_id),
        "purge_content",
        json!({"contentItemId": first_content.to_string()}),
        Some(&first_content.to_string()),
        0,
        5,
    )
    .await
    .unwrap();
    purge_content::handle(&pool, &purge_item).await.unwrap();

    std::env::set_var("ARCHIVE_FINGERPRINT_KEYS", KEYS_V7_V8);
    let archive = x_zip(
        r#"window.YTD.tweets.part0 = [
          {"tweet":{"id_str":"500","full_text":"still deleted","created_at":"Thu Jul 23 12:00:00 +0000 2026"}}
        ]"#,
    );
    normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "x",
        archive,
        "\"etag-old-key\"",
    )
    .await;
    let still_gone: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM content_items WHERE tenant_id=$1 AND source_logical_id='500'",
    )
    .bind(tenant_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        still_gone, 0,
        "a tombstone made with an older configured key still matches"
    );

    let second_import = ready_import(&pool, tenant_id, user_id, "x").await;
    let second_content = seed_content(
        &pool,
        tenant_id,
        user_id,
        "x",
        "501",
        "501",
        "second deleted",
        Some("2025-12-05T22:34:00Z"),
    )
    .await;
    link_import(&pool, tenant_id, second_import, second_content).await;
    let purge_item = fixtures::enqueue(
        &pool,
        tenant_id,
        Some(user_id),
        "purge_content",
        json!({"contentItemId": second_content.to_string()}),
        Some(&second_content.to_string()),
        0,
        5,
    )
    .await
    .unwrap();
    purge_content::handle(&pool, &purge_item).await.unwrap();

    let versions: Vec<i16> = sqlx::query_scalar(
        "SELECT key_version FROM deleted_content_keys WHERE tenant_id=$1 ORDER BY key_version",
    )
    .bind(tenant_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(versions, vec![7, 8]);

    std::env::set_var("ARCHIVE_FINGERPRINT_KEYS", KEY_V8);
    let archive = x_zip(
        r#"window.YTD.tweets.part0 = [
          {"tweet":{"id_str":"500","full_text":"cannot restore","created_at":"Thu Jul 23 12:00:00 +0000 2026"}}
        ]"#,
    );
    let (_, key, job) = queued_import(
        &pool,
        tenant_id,
        user_id,
        "x",
        &archive,
        "\"etag-missing-key\"",
        "owner",
    )
    .await;
    blob.put(key, "\"etag-missing-key\"", "application/zip", archive);
    let error = normalize(&pool, blob.clone(), &job, "owner")
        .await
        .expect_err("an unconfigured key version must fail closed");
    assert!(
        error.to_string().contains("key version"),
        "unexpected error: {error}"
    );
    let still_gone: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM content_items WHERE tenant_id=$1 AND source_logical_id='500'",
    )
    .bind(tenant_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(still_gone, 0);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires migrated local Postgres"]
async fn identical_reupload_reparses_legacy_holder_to_fill_dates_and_gaps() {
    let _env = env_guard().await;
    let _keys = EnvRestore::set("ARCHIVE_FINGERPRINT_KEYS", KEY_V7);
    let pool = migrated_pool().await;
    let (tenant_id, user_id) = new_user(&pool).await;
    let blob = Arc::new(InMemoryBlobStore::default());
    let archive = reddit_zip(&[(
        "comments.csv",
        "id,permalink,date,subreddit,parent,body\nc1,/r/s/comments/p1/title/c1,2025-12-05 22:34:00 UTC,s,t3_p1,legacy body\n",
    )]);

    let holder = ready_import(&pool, tenant_id, user_id, "reddit").await;
    let content_id = seed_content(
        &pool,
        tenant_id,
        user_id,
        "reddit",
        "c1",
        "c1",
        "legacy body",
        None,
    )
    .await;
    link_import(&pool, tenant_id, holder, content_id).await;
    let legacy_fingerprint = fingerprint(tenant_id, user_id, &archive);
    sqlx::query(
        "UPDATE archive_imports SET archive_fingerprint=$3,fingerprint_key_version=7,coverage_gaps=NULL WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(holder)
    .bind(&legacy_fingerprint)
    .execute(&pool)
    .await
    .unwrap();

    let reparsed = normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "reddit",
        archive.clone(),
        "\"etag-legacy\"",
    )
    .await;
    let holder_state: (Option<Vec<u8>>, Option<Vec<String>>) = sqlx::query_as(
        "SELECT archive_fingerprint, coverage_gaps FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(holder)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(
        holder_state.0.is_none(),
        "legacy holder releases its fingerprint"
    );
    let new_state: (Option<Uuid>, Option<Vec<String>>) = sqlx::query_as(
        "SELECT duplicate_of_import_id, coverage_gaps FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(reparsed)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        new_state.0, None,
        "the identical re-upload is parsed once more"
    );
    assert_eq!(new_state.1, Some(vec!["reddit_posts_missing".into()]));
    let content_date: Option<chrono::DateTime<chrono::Utc>> = sqlx::query_scalar(
        "SELECT content_created_at FROM content_items WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(content_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        content_date
            .expect("reparse fills the legacy date")
            .to_rfc3339(),
        "2025-12-05T22:34:00+00:00"
    );
    let content_rows: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM content_items WHERE tenant_id=$1 AND user_id=$2",
    )
    .bind(tenant_id)
    .bind(user_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(content_rows, 1);

    let duplicate = normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "reddit",
        archive,
        "\"etag-legacy-again\"",
    )
    .await;
    let duplicate_state: (Option<Uuid>, Option<Vec<String>>) = sqlx::query_as(
        "SELECT duplicate_of_import_id, coverage_gaps FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(duplicate)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(duplicate_state, (Some(reparsed), new_state.1));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires migrated local Postgres"]
async fn x_note_upgrade_accepts_preview_to_full_and_rejects_downgrade() {
    let _env = env_guard().await;
    let _keys = EnvRestore::set("ARCHIVE_FINGERPRINT_KEYS", KEY_V7);
    let pool = migrated_pool().await;
    let (tenant_id, user_id) = new_user(&pool).await;
    let blob = Arc::new(InMemoryBlobStore::default());
    let preview = x_zip(
        r#"window.YTD.tweets.part0 = [
          {"tweet":{"id_str":"20","full_text":"Long preview…","created_at":"Thu Jul 23 12:00:00 +0000 2026"}}
        ]"#,
    );
    let full = zip(&[
        (
            "data/tweets.js",
            r#"window.YTD.tweets.part0 = [
              {"tweet":{"id_str":"20","full_text":"Long preview…","created_at":"Thu Jul 23 12:00:00 +0000 2026"}}
            ]"#
            .as_bytes(),
        ),
        (
            "data/note-tweet.js",
            r#"window.YTD.note_tweet.part0 = [
              {"noteTweet":{"createdAt":"2026-07-23T12:00:00Z","core":{"text":"Long preview with the full note body."}}}
            ]"#
            .as_bytes(),
        ),
    ]);

    normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "x",
        preview.clone(),
        "\"etag-preview\"",
    )
    .await;
    normalize_archive(&pool, &blob, tenant_id, user_id, "x", full, "\"etag-full\"").await;
    let upgraded: (String, String) = sqlx::query_as(
        "SELECT body, text_format FROM content_items WHERE tenant_id=$1 AND source_logical_id='20'",
    )
    .bind(tenant_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        upgraded,
        (
            "Long preview with the full note body.".into(),
            "long_form_note".into()
        ),
        "a full note upgrades a stored preview"
    );

    normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "x",
        preview,
        "\"etag-downgrade\"",
    )
    .await;
    let after: (String, String) = sqlx::query_as(
        "SELECT body, text_format FROM content_items WHERE tenant_id=$1 AND source_logical_id='20'",
    )
    .bind(tenant_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        after, upgraded,
        "a preview-only archive never downgrades the full note"
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires migrated local Postgres"]
async fn source_deleted_reimport_hides_flags_stays_terminal_and_syncs_metadata() {
    let _env = env_guard().await;
    let _keys = EnvRestore::set("ARCHIVE_FINGERPRINT_KEYS", KEY_V7);
    let pool = migrated_pool().await;
    let (tenant_id, user_id) = new_user(&pool).await;
    let blob = Arc::new(InMemoryBlobStore::default());
    let normal = x_zip(
        r#"window.YTD.tweets.part0 = [
          {"tweet":{"id_str":"60","full_text":"same body","created_at":"Thu Jul 23 12:00:00 +0000 2026"}}
        ]"#,
    );
    normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "x",
        normal,
        "\"etag-normal\"",
    )
    .await;
    let content_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM content_items WHERE tenant_id=$1 AND source_logical_id='60'",
    )
    .bind(tenant_id)
    .fetch_one(&pool)
    .await
    .unwrap();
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

    let repost = x_zip(
        r#"window.YTD.tweets.part0 = [
          {"tweet":{"id_str":"60","full_text":"same body","created_at":"Thu Jul 23 12:00:00 +0000 2026","retweeted_status":{"id_str":"1"}}}
        ]"#,
    );
    normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "x",
        repost,
        "\"etag-repost\"",
    )
    .await;
    let metadata: (String, String, String) = sqlx::query_as(
        "SELECT kind, record_type, authorship FROM content_items WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(content_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        metadata,
        ("repost".into(), "repost".into(), "reshared".into()),
        "accepted conflicts sync kind, record_type and authorship"
    );

    let deleted = zip(&[(
        "data/deleted-tweets.js",
        r#"window.YTD.deleted_tweets.part0 = [
          {"tweet":{"id_str":"60","created_at":"Thu Jul 23 12:00:00 +0000 2026"}}
        ]"#
        .as_bytes(),
    )]);
    normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "x",
        deleted,
        "\"etag-deleted\"",
    )
    .await;
    let tombstone: (Option<String>, String) = sqlx::query_as(
        "SELECT body, content_state FROM content_items WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(content_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(tombstone, (None, "deleted".into()));
    let hidden: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT hidden_at FROM flagged_posts WHERE tenant_id=$1 AND id=$2")
            .bind(tenant_id)
            .bind(flag_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(hidden.is_some(), "source deletion hides existing flags");

    let older_active = x_zip(
        r#"window.YTD.tweets.part0 = [
          {"tweet":{"id_str":"60","full_text":"resurrect?","created_at":"Thu Jul 23 12:00:00 +0000 2026"}}
        ]"#,
    );
    normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "x",
        older_active,
        "\"etag-active-again\"",
    )
    .await;
    let after: (Option<String>, String) = sqlx::query_as(
        "SELECT body, content_state FROM content_items WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(content_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        after,
        (None, "deleted".into()),
        "an active archive never resurrects a source-deleted item"
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires migrated local Postgres"]
async fn reddit_removed_sentinel_follows_unknown_order() {
    let _env = env_guard().await;
    let _keys = EnvRestore::set("ARCHIVE_FINGERPRINT_KEYS", KEY_V7);
    let pool = migrated_pool().await;
    let (tenant_id, user_id) = new_user(&pool).await;
    let blob = Arc::new(InMemoryBlobStore::default());
    let active = reddit_zip(&[(
        "comments.csv",
        "id,permalink,date,subreddit,parent,body\nc1,/r/s/comments/p1/title/c1,2025-12-05 22:34:00 UTC,s,t3_p1,kept text\n",
    )]);
    let removed = reddit_zip(&[(
        "comments.csv",
        "id,permalink,date,subreddit,parent,body\nc1,/r/s/comments/p1/title/c1,2025-12-05 22:34:00 UTC,s,t3_p1,[removed]\n",
    )]);

    normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "reddit",
        active.clone(),
        "\"etag-active\"",
    )
    .await;
    let content_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM content_items WHERE tenant_id=$1 AND source_logical_id='c1'",
    )
    .bind(tenant_id)
    .fetch_one(&pool)
    .await
    .unwrap();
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

    normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "reddit",
        removed.clone(),
        "\"etag-removed\"",
    )
    .await;
    let after_removed: (String, String) = sqlx::query_as(
        "SELECT content_state, body FROM content_items WHERE tenant_id=$1 AND source_logical_id='c1'",
    )
    .bind(tenant_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        after_removed,
        ("active".into(), "kept text".into()),
        "an unorderable removed sentinel does not wipe active content"
    );
    let hidden: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT hidden_at FROM flagged_posts WHERE tenant_id=$1 AND id=$2")
            .bind(tenant_id)
            .bind(flag_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(hidden.is_none(), "the flag stays visible");

    let (tenant_two, user_two) = new_user(&pool).await;
    normalize_archive(
        &pool,
        &blob,
        tenant_two,
        user_two,
        "reddit",
        removed,
        "\"etag-removed\"",
    )
    .await;
    normalize_archive(
        &pool,
        &blob,
        tenant_two,
        user_two,
        "reddit",
        active,
        "\"etag-active\"",
    )
    .await;
    let after_active: (String, Option<String>) = sqlx::query_as(
        "SELECT content_state, body FROM content_items WHERE tenant_id=$1 AND source_logical_id='c1'",
    )
    .bind(tenant_two)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        after_active,
        ("removed".into(), None),
        "an unorderable active archive keeps the existing removed row"
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires migrated local Postgres"]
async fn deleted_revisions_only_advance_with_newer_or_equal_order() {
    let _env = env_guard().await;
    let _keys = EnvRestore::set("ARCHIVE_FINGERPRINT_KEYS", KEY_V7);
    let pool = migrated_pool().await;
    let (tenant_id, user_id) = new_user(&pool).await;
    let blob = Arc::new(InMemoryBlobStore::default());

    normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "x",
        x_edit_archive(&["50", "100", "200"], false),
        "\"etag-active-200\"",
    )
    .await;
    let state = |pool: PgPool, tenant_id: Uuid| async move {
        sqlx::query_as::<_, (String, String, Option<String>)>(
            "SELECT content_state,source_revision_id,body FROM content_items WHERE tenant_id=$1 AND source_logical_id='50'",
        )
        .bind(tenant_id)
        .fetch_one(&pool)
        .await
        .unwrap()
    };
    assert_eq!(
        state(pool.clone(), tenant_id).await,
        ("active".into(), "200".into(), Some("body 200".into()))
    );

    normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "x",
        x_edit_archive(&["50", "100"], true),
        "\"etag-deleted-older\"",
    )
    .await;
    assert_eq!(
        state(pool.clone(), tenant_id).await,
        ("deleted".into(), "200".into(), None),
        "an older source deletion keeps the newer revision"
    );

    normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "x",
        x_edit_archive(&["50", "100", "300"], true),
        "\"etag-deleted-newer\"",
    )
    .await;
    assert_eq!(
        state(pool.clone(), tenant_id).await,
        ("deleted".into(), "300".into(), None),
        "a newer source deletion advances the stored revision"
    );

    normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "x",
        x_edit_archive(&["50", "100", "250"], true),
        "\"etag-deleted-oldest\"",
    )
    .await;
    assert_eq!(
        state(pool, tenant_id).await,
        ("deleted".into(), "300".into(), None),
        "an older source deletion never moves the revision backwards"
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires migrated local Postgres"]
async fn legacy_reparse_updates_existing_content_and_never_inserts_purged_missing_rows() {
    let _env = env_guard().await;
    let _keys = EnvRestore::set("ARCHIVE_FINGERPRINT_KEYS", KEY_V7);
    let pool = migrated_pool().await;
    let (tenant_id, user_id) = new_user(&pool).await;
    let blob = Arc::new(InMemoryBlobStore::default());
    let (holder, archive, existing) =
        legacy_holder_with_purged_missing_post(&pool, tenant_id, user_id).await;

    let reparse = normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "reddit",
        archive,
        "\"etag-legacy-reparse\"",
    )
    .await;
    let holder_state: (Option<Vec<u8>>, Option<Vec<String>>) = sqlx::query_as(
        "SELECT archive_fingerprint,coverage_gaps FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(holder)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(holder_state, (None, None));
    let reparse_state: (Option<Uuid>, Option<Vec<String>>, Option<i32>) = sqlx::query_as(
        "SELECT reparse_of_import_id,coverage_gaps,item_count FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(reparse)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(reparse_state.0, Some(holder));
    assert_eq!(reparse_state.1, Some(vec!["reddit_posts_missing".into()]));
    assert_eq!(reparse_state.2, Some(1));

    let date: Option<chrono::DateTime<chrono::Utc>> = sqlx::query_scalar(
        "SELECT content_created_at FROM content_items WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(existing)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        date.expect("reparse fills the existing date").to_rfc3339(),
        "2025-12-05T22:34:00+00:00"
    );
    let missing: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM content_items WHERE tenant_id=$1 AND source_logical_id='c2'",
    )
    .bind(tenant_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(missing, 0, "a reparse never re-inserts a purged post");
    let identifiers: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM deleted_content_keys WHERE tenant_id=$1")
            .bind(tenant_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        identifiers, 0,
        "missing rows get no identifier because absence has many causes"
    );
    let linked: Vec<String> = sqlx::query_scalar(
        "SELECT c.source_logical_id FROM archive_import_content_items l JOIN content_items c ON c.tenant_id=l.tenant_id AND c.id=l.content_item_id WHERE l.tenant_id=$1 AND l.import_id=$2 ORDER BY c.source_logical_id",
    )
    .bind(tenant_id)
    .bind(reparse)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(linked, vec!["c1".to_string()]);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires migrated local Postgres"]
async fn legacy_reparse_restriction_survives_worker_retry() {
    let _env = env_guard().await;
    let _keys = EnvRestore::set("ARCHIVE_FINGERPRINT_KEYS", KEY_V7);
    let pool = migrated_pool().await;
    let (tenant_id, user_id) = new_user(&pool).await;
    let blob = Arc::new(InMemoryBlobStore::default());
    let (holder, archive, existing) =
        legacy_holder_with_purged_missing_post(&pool, tenant_id, user_id).await;
    let (import_id, key, job) = queued_import(
        &pool,
        tenant_id,
        user_id,
        "reddit",
        &archive,
        "\"etag-retry\"",
        "owner",
    )
    .await;
    blob.put(key, "\"etag-retry\"", "application/zip", archive.clone());
    let fp = fingerprint(tenant_id, user_id, &archive);
    sqlx::query(
        "UPDATE archive_imports SET archive_fingerprint=NULL,fingerprint_key_version=NULL WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(holder)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE archive_imports SET status='parsing',archive_fingerprint=$3,fingerprint_key_version=7,reparse_of_import_id=$4 WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(import_id)
    .bind(&fp)
    .bind(holder)
    .execute(&pool)
    .await
    .unwrap();

    assert_eq!(
        normalize(&pool, blob.clone(), &job, "owner").await.unwrap(),
        NormalizeOutcome::Completed
    );
    let state: (String, Option<Uuid>, Option<Vec<u8>>) = sqlx::query_as(
        "SELECT status,reparse_of_import_id,archive_fingerprint FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(import_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(state.0, "ready");
    assert_eq!(state.1, Some(holder));
    assert_eq!(state.2, Some(fp));
    let missing: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM content_items WHERE tenant_id=$1 AND source_logical_id='c2'",
    )
    .bind(tenant_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(missing, 0, "the retry still never inserts the purged post");
    let date: Option<chrono::DateTime<chrono::Utc>> = sqlx::query_scalar(
        "SELECT content_created_at FROM content_items WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(existing)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        date.expect("retry fills the existing date").to_rfc3339(),
        "2025-12-05T22:34:00+00:00"
    );
    let identifiers: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM deleted_content_keys WHERE tenant_id=$1")
            .bind(tenant_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(identifiers, 0);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires migrated local Postgres"]
async fn failed_legacy_reparse_returns_fingerprint_before_next_upload() {
    let _env = env_guard().await;
    let _keys = EnvRestore::set("ARCHIVE_FINGERPRINT_KEYS", KEY_V7);
    let pool = migrated_pool().await;
    let (tenant_id, user_id) = new_user(&pool).await;
    let blob = Arc::new(InMemoryBlobStore::default());
    let (holder, archive, existing) =
        legacy_holder_with_purged_missing_post(&pool, tenant_id, user_id).await;
    let (import_id, key, job) = queued_import(
        &pool,
        tenant_id,
        user_id,
        "reddit",
        &archive,
        "\"etag-failed\"",
        "owner",
    )
    .await;
    blob.put(key, "\"etag-failed\"", "application/zip", archive.clone());
    let fp = fingerprint(tenant_id, user_id, &archive);
    sqlx::query(
        "UPDATE archive_imports SET archive_fingerprint=NULL,fingerprint_key_version=NULL WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(holder)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE archive_imports SET status='parsing',archive_fingerprint=$3,fingerprint_key_version=7,reparse_of_import_id=$4 WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(import_id)
    .bind(&fp)
    .bind(holder)
    .execute(&pool)
    .await
    .unwrap();

    fail_terminal(&pool, blob.clone(), &job).await.unwrap();
    let failed: (String, Option<Vec<u8>>, Option<Uuid>) = sqlx::query_as(
        "SELECT status,archive_fingerprint,reparse_of_import_id FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(import_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(failed, ("failed".into(), None, None));
    let holder_fp: Option<Vec<u8>> = sqlx::query_scalar(
        "SELECT archive_fingerprint FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(holder)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(holder_fp, Some(fp.clone()));

    let next = normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "reddit",
        archive,
        "\"etag-after-failed\"",
    )
    .await;
    let next_state: (Option<Uuid>, Option<Vec<String>>) = sqlx::query_as(
        "SELECT reparse_of_import_id,coverage_gaps FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(next)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(next_state.0, Some(holder));
    assert_eq!(next_state.1, Some(vec!["reddit_posts_missing".into()]));
    let missing: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM content_items WHERE tenant_id=$1 AND source_logical_id='c2'",
    )
    .bind(tenant_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(missing, 0, "the next upload stays merge-only");
    let date: Option<chrono::DateTime<chrono::Utc>> = sqlx::query_scalar(
        "SELECT content_created_at FROM content_items WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(existing)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        date.expect("next upload fills the existing date")
            .to_rfc3339(),
        "2025-12-05T22:34:00+00:00"
    );
    let identifiers: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM deleted_content_keys WHERE tenant_id=$1")
            .bind(tenant_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(identifiers, 0);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires migrated local Postgres"]
async fn cancelled_legacy_reparse_returns_fingerprint_before_next_upload() {
    let _env = env_guard().await;
    let _keys = EnvRestore::set("ARCHIVE_FINGERPRINT_KEYS", KEY_V7);
    let pool = migrated_pool().await;
    let (tenant_id, user_id) = new_user(&pool).await;
    let blob = Arc::new(InMemoryBlobStore::default());
    let (holder, archive, existing) =
        legacy_holder_with_purged_missing_post(&pool, tenant_id, user_id).await;
    let (import_id, key, _job) = queued_import(
        &pool,
        tenant_id,
        user_id,
        "reddit",
        &archive,
        "\"etag-cancel\"",
        "owner",
    )
    .await;
    blob.put(key, "\"etag-cancel\"", "application/zip", archive.clone());
    let fp = fingerprint(tenant_id, user_id, &archive);
    sqlx::query(
        "UPDATE archive_imports SET archive_fingerprint=NULL,fingerprint_key_version=NULL WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(holder)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE archive_imports SET status='parsing',archive_fingerprint=$3,fingerprint_key_version=7,reparse_of_import_id=$4,cancel_requested_at=now() WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(import_id)
    .bind(&fp)
    .bind(holder)
    .execute(&pool)
    .await
    .unwrap();

    let (_, _, imports_cancel) = cancel::recover_once(&pool).await.unwrap();
    assert!(imports_cancel >= 1);
    let cancelled: (String, Option<Vec<u8>>, Option<Uuid>) = sqlx::query_as(
        "SELECT status,archive_fingerprint,reparse_of_import_id FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(import_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(cancelled, ("cancelled".into(), None, None));
    let holder_fp: Option<Vec<u8>> = sqlx::query_scalar(
        "SELECT archive_fingerprint FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(holder)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(holder_fp, Some(fp));

    let next = normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "reddit",
        archive,
        "\"etag-after-cancel\"",
    )
    .await;
    let missing: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM content_items WHERE tenant_id=$1 AND source_logical_id='c2'",
    )
    .bind(tenant_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(missing, 0, "the next upload stays merge-only");
    let date: Option<chrono::DateTime<chrono::Utc>> = sqlx::query_scalar(
        "SELECT content_created_at FROM content_items WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(existing)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        date.expect("next upload fills the existing date")
            .to_rfc3339(),
        "2025-12-05T22:34:00+00:00"
    );
    let next_state: Option<Uuid> = sqlx::query_scalar(
        "SELECT reparse_of_import_id FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(next)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(next_state, Some(holder));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires migrated local Postgres"]
async fn deleting_successful_legacy_reparse_returns_fingerprint_to_holder() {
    let _env = env_guard().await;
    let _keys = EnvRestore::set("ARCHIVE_FINGERPRINT_KEYS", KEY_V7);
    let pool = migrated_pool().await;
    let blob = Arc::new(InMemoryBlobStore::default());
    let mock = Arc::new(MockWorkos::new());
    let app = build_app_with_blob_store(pool.clone(), mock.clone(), KEY_K1_JSON, blob.clone());
    let mut jar = CookieJar::new();
    let workos = unique_workos_id("depth_reparse_delete");
    login_web(&app, &mock, &mut jar, &workos).await;
    let tenant_id: Uuid = sqlx::query_scalar("SELECT tenant_id FROM users WHERE workos_user_id=$1")
        .bind(&workos)
        .fetch_one(&pool)
        .await
        .unwrap();
    let user_id: Uuid = sqlx::query_scalar("SELECT id FROM users WHERE workos_user_id=$1")
        .bind(&workos)
        .fetch_one(&pool)
        .await
        .unwrap();
    fixtures::grant_free_beta(&pool, tenant_id, user_id)
        .await
        .unwrap();

    let (holder, archive, existing) =
        legacy_holder_with_purged_missing_post(&pool, tenant_id, user_id).await;
    let reparse = normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "reddit",
        archive.clone(),
        "\"etag-reparse-delete\"",
    )
    .await;
    let reparse_fp: Option<Vec<u8>> = sqlx::query_scalar(
        "SELECT archive_fingerprint FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(reparse)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(reparse_fp.is_some());
    let link: Option<Uuid> = sqlx::query_scalar(
        "SELECT reparse_of_import_id FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(reparse)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(link, Some(holder));

    let csrf = fetch_csrf(&app, &mut jar).await;
    let mut headers = web_mutation_headers(&csrf);
    headers.push((
        "idempotency-key",
        format!("delete-reparse-{}", Uuid::new_v4()),
    ));
    let deleted = call(
        &app,
        Method::DELETE,
        &format!("/v1/archive-imports/{reparse}"),
        Some(&mut jar),
        &headers,
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::ACCEPTED, "{}", deleted.text());

    let after: (String, Option<Vec<u8>>, Option<Uuid>) = sqlx::query_as(
        "SELECT status,archive_fingerprint,reparse_of_import_id FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(reparse)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(after, ("deleting".into(), None, None));
    let holder_fp: Option<Vec<u8>> = sqlx::query_scalar(
        "SELECT archive_fingerprint FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(holder)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(holder_fp, reparse_fp);

    let mut holder_headers = web_mutation_headers(&csrf);
    holder_headers.push((
        "idempotency-key",
        format!("delete-legacy-holder-{}", Uuid::new_v4()),
    ));
    let deleted_holder = call(
        &app,
        Method::DELETE,
        &format!("/v1/archive-imports/{holder}"),
        Some(&mut jar),
        &holder_headers,
        None,
    )
    .await;
    assert_eq!(
        deleted_holder.status,
        StatusCode::ACCEPTED,
        "{}",
        deleted_holder.text()
    );
    let holder_after: (String, Option<Vec<u8>>, Option<Uuid>) = sqlx::query_as(
        "SELECT status,archive_fingerprint,reparse_of_import_id FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(holder)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        holder_after,
        ("deleting".into(), reparse_fp.clone(), Some(holder))
    );

    let next = normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "reddit",
        archive,
        "\"etag-after-reparse-delete\"",
    )
    .await;
    let missing: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM content_items WHERE tenant_id=$1 AND source_logical_id='c2'",
    )
    .bind(tenant_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        missing, 0,
        "deleting the reparse does not re-insert the purged post"
    );
    let next_link: Option<Uuid> = sqlx::query_scalar(
        "SELECT reparse_of_import_id FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(next)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(next_link, Some(holder));
    let date: Option<chrono::DateTime<chrono::Utc>> = sqlx::query_scalar(
        "SELECT content_created_at FROM content_items WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(existing)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        date.expect("next upload fills the existing date")
            .to_rfc3339(),
        "2025-12-05T22:34:00+00:00"
    );
    let identifiers: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM deleted_content_keys WHERE tenant_id=$1")
            .bind(tenant_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(identifiers, 0);
    let holder_guard: (Option<Vec<u8>>, Option<Uuid>) = sqlx::query_as(
        "SELECT archive_fingerprint,reparse_of_import_id FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(holder)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(holder_guard, (None, None));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires migrated local Postgres"]
async fn deleting_first_upload_while_parsing_does_not_create_legacy_guard() {
    let _env = env_guard().await;
    let _keys = EnvRestore::set("ARCHIVE_FINGERPRINT_KEYS", KEY_V7);
    let pool = migrated_pool().await;
    let blob = Arc::new(InMemoryBlobStore::default());
    let mock = Arc::new(MockWorkos::new());
    let app = build_app_with_blob_store(pool.clone(), mock.clone(), KEY_K1_JSON, blob.clone());
    let mut jar = CookieJar::new();
    let workos = unique_workos_id("depth_parsing_delete");
    login_web(&app, &mock, &mut jar, &workos).await;
    let tenant_id: Uuid = sqlx::query_scalar("SELECT tenant_id FROM users WHERE workos_user_id=$1")
        .bind(&workos)
        .fetch_one(&pool)
        .await
        .unwrap();
    let user_id: Uuid = sqlx::query_scalar("SELECT id FROM users WHERE workos_user_id=$1")
        .bind(&workos)
        .fetch_one(&pool)
        .await
        .unwrap();
    fixtures::grant_free_beta(&pool, tenant_id, user_id)
        .await
        .unwrap();

    let archive = reddit_zip(&[(
        "comments.csv",
        "id,permalink,date,subreddit,parent,body\n\
         c1,/r/s/comments/p1/title/c1,2025-12-05 22:34:00 UTC,s,t3_p1,first body\n\
         c2,/r/s/comments/p1/title/c2,2025-12-05 22:35:00 UTC,s,t3_p1,second body\n",
    )]);
    let (import_id, key, job) = queued_import(
        &pool,
        tenant_id,
        user_id,
        "reddit",
        &archive,
        "\"etag-parsing-delete\"",
        "owner",
    )
    .await;
    blob.put(
        key,
        "\"etag-parsing-delete\"",
        "application/zip",
        archive.clone(),
    );
    let fp = fingerprint(tenant_id, user_id, &archive);
    // The worker has claimed the fingerprint but has not reached normalizing,
    // so coverage_gaps is still NULL and no content rows exist yet.
    sqlx::query(
        "UPDATE archive_imports SET status='parsing',archive_fingerprint=$3,fingerprint_key_version=7 WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(import_id)
    .bind(&fp)
    .execute(&pool)
    .await
    .unwrap();

    let csrf = fetch_csrf(&app, &mut jar).await;
    let mut headers = web_mutation_headers(&csrf);
    headers.push((
        "idempotency-key",
        format!("delete-parsing-{}", Uuid::new_v4()),
    ));
    let deleted = call(
        &app,
        Method::DELETE,
        &format!("/v1/archive-imports/{import_id}"),
        Some(&mut jar),
        &headers,
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::ACCEPTED, "{}", deleted.text());
    let after_delete: (String, Option<Uuid>, Option<Vec<u8>>) = sqlx::query_as(
        "SELECT status,reparse_of_import_id,archive_fingerprint FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(import_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(after_delete, ("deleting".into(), None, Some(fp)));

    assert_eq!(
        normalize(&pool, blob.clone(), &job, "owner").await.unwrap(),
        NormalizeOutcome::Completed
    );
    let after_abort: (String, Option<Uuid>) = sqlx::query_as(
        "SELECT status,reparse_of_import_id FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(import_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(after_abort, ("deleted".into(), None));

    let reupload = normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "reddit",
        archive.clone(),
        "\"etag-parsing-reupload\"",
    )
    .await;
    let reupload_state: (String, Option<i32>, Option<Uuid>, Option<Vec<String>>) = sqlx::query_as(
        "SELECT status,item_count,reparse_of_import_id,coverage_gaps FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(reupload)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(reupload_state.0, "ready");
    assert_eq!(reupload_state.1, Some(2));
    assert_eq!(reupload_state.2, None);
    assert_eq!(reupload_state.3, Some(vec!["reddit_posts_missing".into()]));
    let rows: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM content_items WHERE tenant_id=$1 AND source_logical_id IN ('c1','c2')",
    )
    .bind(tenant_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(rows, 2, "the re-upload imports every post");

    let duplicate = normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "reddit",
        archive,
        "\"etag-parsing-duplicate\"",
    )
    .await;
    let duplicate_state: (Option<Uuid>, Option<i32>) = sqlx::query_as(
        "SELECT duplicate_of_import_id,item_count FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(duplicate)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(duplicate_state, (Some(reupload), Some(2)));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires migrated local Postgres"]
async fn repeated_delete_of_guarded_legacy_import_is_idempotent() {
    let _env = env_guard().await;
    let _keys = EnvRestore::set("ARCHIVE_FINGERPRINT_KEYS", KEY_V7);
    let pool = migrated_pool().await;
    let blob = Arc::new(InMemoryBlobStore::default());
    let mock = Arc::new(MockWorkos::new());
    let app = build_app_with_blob_store(pool.clone(), mock.clone(), KEY_K1_JSON, blob.clone());
    let mut jar = CookieJar::new();
    let workos = unique_workos_id("depth_guard_repeat");
    login_web(&app, &mock, &mut jar, &workos).await;
    let tenant_id: Uuid = sqlx::query_scalar("SELECT tenant_id FROM users WHERE workos_user_id=$1")
        .bind(&workos)
        .fetch_one(&pool)
        .await
        .unwrap();
    let user_id: Uuid = sqlx::query_scalar("SELECT id FROM users WHERE workos_user_id=$1")
        .bind(&workos)
        .fetch_one(&pool)
        .await
        .unwrap();
    fixtures::grant_free_beta(&pool, tenant_id, user_id)
        .await
        .unwrap();

    let (holder, archive, existing) =
        legacy_holder_with_purged_missing_post(&pool, tenant_id, user_id).await;
    let holder_fp: Option<Vec<u8>> = sqlx::query_scalar(
        "SELECT archive_fingerprint FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(holder)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(holder_fp.is_some());

    let csrf = fetch_csrf(&app, &mut jar).await;
    let mut first_headers = web_mutation_headers(&csrf);
    first_headers.push((
        "idempotency-key",
        format!("delete-guard-first-{}", Uuid::new_v4()),
    ));
    let first = call(
        &app,
        Method::DELETE,
        &format!("/v1/archive-imports/{holder}"),
        Some(&mut jar),
        &first_headers,
        None,
    )
    .await;
    assert_eq!(first.status, StatusCode::ACCEPTED, "{}", first.text());
    let guarded: (String, Option<Vec<u8>>, Option<Uuid>) = sqlx::query_as(
        "SELECT status,archive_fingerprint,reparse_of_import_id FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(holder)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        guarded,
        ("deleting".into(), holder_fp.clone(), Some(holder))
    );

    let mut second_headers = web_mutation_headers(&csrf);
    second_headers.push((
        "idempotency-key",
        format!("delete-guard-second-{}", Uuid::new_v4()),
    ));
    let second = call(
        &app,
        Method::DELETE,
        &format!("/v1/archive-imports/{holder}"),
        Some(&mut jar),
        &second_headers,
        None,
    )
    .await;
    assert_eq!(second.status, StatusCode::ACCEPTED, "{}", second.text());
    assert_eq!(second.json(), first.json());
    let after_second: (String, Option<Vec<u8>>, Option<Uuid>) = sqlx::query_as(
        "SELECT status,archive_fingerprint,reparse_of_import_id FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(holder)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        after_second,
        ("deleting".into(), holder_fp.clone(), Some(holder))
    );

    sqlx::query(
        "UPDATE archive_imports SET status='deleted',finished_at=COALESCE(finished_at,now()),updated_at=now() WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(holder)
    .execute(&pool)
    .await
    .unwrap();
    let mut third_headers = web_mutation_headers(&csrf);
    third_headers.push((
        "idempotency-key",
        format!("delete-guard-third-{}", Uuid::new_v4()),
    ));
    let third = call(
        &app,
        Method::DELETE,
        &format!("/v1/archive-imports/{holder}"),
        Some(&mut jar),
        &third_headers,
        None,
    )
    .await;
    assert_eq!(third.status, StatusCode::ACCEPTED, "{}", third.text());
    assert_eq!(third.json(), first.json());
    let after_third: (String, Option<Vec<u8>>, Option<Uuid>) = sqlx::query_as(
        "SELECT status,archive_fingerprint,reparse_of_import_id FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(holder)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        after_third,
        ("deleted".into(), holder_fp, Some(holder)),
        "repeated DELETE keeps the guard and the deleted status"
    );

    let next = normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "reddit",
        archive,
        "\"etag-after-guard-repeat\"",
    )
    .await;
    let next_link: Option<Uuid> = sqlx::query_scalar(
        "SELECT reparse_of_import_id FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(next)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(next_link, Some(holder));
    let missing: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM content_items WHERE tenant_id=$1 AND source_logical_id='c2'",
    )
    .bind(tenant_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(missing, 0, "the guard still keeps the purged post gone");
    let date: Option<chrono::DateTime<chrono::Utc>> = sqlx::query_scalar(
        "SELECT content_created_at FROM content_items WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(existing)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        date.expect("next upload fills the existing date")
            .to_rfc3339(),
        "2025-12-05T22:34:00+00:00"
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires migrated local Postgres"]
async fn rejected_legacy_reparse_returns_fingerprint_before_next_upload() {
    let _env = env_guard().await;
    let _keys = EnvRestore::set("ARCHIVE_FINGERPRINT_KEYS", KEY_V7);
    let pool = migrated_pool().await;
    let (tenant_id, user_id) = new_user(&pool).await;
    let blob = Arc::new(InMemoryBlobStore::default());
    let (holder, archive, existing) =
        legacy_holder_with_purged_missing_post(&pool, tenant_id, user_id).await;
    let (import_id, key, job) = queued_import(
        &pool,
        tenant_id,
        user_id,
        "reddit",
        &archive,
        "\"etag-rejected\"",
        "owner",
    )
    .await;
    blob.put(key, "\"etag-rejected\"", "application/zip", archive.clone());
    let fp = fingerprint(tenant_id, user_id, &archive);
    sqlx::query(
        "UPDATE archive_imports SET archive_fingerprint=NULL,fingerprint_key_version=NULL WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(holder)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE archive_imports SET status='parsing',archive_fingerprint=$3,fingerprint_key_version=7,reparse_of_import_id=$4 WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(import_id)
    .bind(&fp)
    .bind(holder)
    .execute(&pool)
    .await
    .unwrap();

    assert!(reject_if_deterministic(
        &pool,
        blob.clone(),
        &job,
        "archive rejected: invalid_record"
    )
    .await
    .unwrap());
    let rejected: (String, Option<Vec<u8>>, Option<Uuid>) = sqlx::query_as(
        "SELECT status,archive_fingerprint,reparse_of_import_id FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(import_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(rejected, ("rejected".into(), None, None));
    let holder_fp: Option<Vec<u8>> = sqlx::query_scalar(
        "SELECT archive_fingerprint FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(holder)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(holder_fp, Some(fp));

    let next = normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "reddit",
        archive,
        "\"etag-after-rejected\"",
    )
    .await;
    let next_state: Option<Uuid> = sqlx::query_scalar(
        "SELECT reparse_of_import_id FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(next)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(next_state, Some(holder));
    let missing: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM content_items WHERE tenant_id=$1 AND source_logical_id='c2'",
    )
    .bind(tenant_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(missing, 0, "the next upload stays merge-only");
    let date: Option<chrono::DateTime<chrono::Utc>> = sqlx::query_scalar(
        "SELECT content_created_at FROM content_items WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(existing)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        date.expect("next upload fills the existing date")
            .to_rfc3339(),
        "2025-12-05T22:34:00+00:00"
    );
    let identifiers: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM deleted_content_keys WHERE tenant_id=$1")
            .bind(tenant_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(identifiers, 0);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires migrated local Postgres"]
async fn failed_reparse_with_deleted_holder_keeps_merge_only_guard() {
    let _env = env_guard().await;
    let _keys = EnvRestore::set("ARCHIVE_FINGERPRINT_KEYS", KEY_V7);
    let pool = migrated_pool().await;
    let (tenant_id, user_id) = new_user(&pool).await;
    let blob = Arc::new(InMemoryBlobStore::default());
    let (holder, archive, existing) =
        legacy_holder_with_purged_missing_post(&pool, tenant_id, user_id).await;
    let (import_id, key, job) = queued_import(
        &pool,
        tenant_id,
        user_id,
        "reddit",
        &archive,
        "\"etag-holder-deleted\"",
        "owner",
    )
    .await;
    blob.put(
        key,
        "\"etag-holder-deleted\"",
        "application/zip",
        archive.clone(),
    );
    let fp = fingerprint(tenant_id, user_id, &archive);
    sqlx::query(
        "UPDATE archive_imports SET archive_fingerprint=NULL,fingerprint_key_version=NULL WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(holder)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE archive_imports SET status='parsing',archive_fingerprint=$3,fingerprint_key_version=7,reparse_of_import_id=$4 WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(import_id)
    .bind(&fp)
    .bind(holder)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE archive_imports SET status='deleted',cancel_requested_at=COALESCE(cancel_requested_at,now()),finished_at=now(),updated_at=now() WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(holder)
    .execute(&pool)
    .await
    .unwrap();

    fail_terminal(&pool, blob.clone(), &job).await.unwrap();
    let failed: (String, Option<Vec<u8>>, Option<Uuid>) = sqlx::query_as(
        "SELECT status,archive_fingerprint,reparse_of_import_id FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(import_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(failed, ("failed".into(), Some(fp.clone()), Some(holder)));

    let next = normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "reddit",
        archive,
        "\"etag-after-holder-deleted\"",
    )
    .await;
    let next_state: (Option<Uuid>, Option<Vec<u8>>) = sqlx::query_as(
        "SELECT reparse_of_import_id,archive_fingerprint FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(next)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(next_state, (Some(holder), Some(fp)));
    let guard_moved: (Option<Vec<u8>>, Option<Uuid>) = sqlx::query_as(
        "SELECT archive_fingerprint,reparse_of_import_id FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(import_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(guard_moved, (None, None));
    let missing: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM content_items WHERE tenant_id=$1 AND source_logical_id='c2'",
    )
    .bind(tenant_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(missing, 0, "the next upload stays merge-only");
    let date: Option<chrono::DateTime<chrono::Utc>> = sqlx::query_scalar(
        "SELECT content_created_at FROM content_items WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(existing)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        date.expect("next upload fills the existing date")
            .to_rfc3339(),
        "2025-12-05T22:34:00+00:00"
    );
    let identifiers: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM deleted_content_keys WHERE tenant_id=$1")
            .bind(tenant_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(identifiers, 0);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires migrated local Postgres"]
async fn deleting_reparse_with_deleted_holder_keeps_merge_only_guard() {
    let _env = env_guard().await;
    let _keys = EnvRestore::set("ARCHIVE_FINGERPRINT_KEYS", KEY_V7);
    let pool = migrated_pool().await;
    let blob = Arc::new(InMemoryBlobStore::default());
    let mock = Arc::new(MockWorkos::new());
    let app = build_app_with_blob_store(pool.clone(), mock.clone(), KEY_K1_JSON, blob.clone());
    let mut jar = CookieJar::new();
    let workos = unique_workos_id("depth_reparse_delete_holder");
    login_web(&app, &mock, &mut jar, &workos).await;
    let tenant_id: Uuid = sqlx::query_scalar("SELECT tenant_id FROM users WHERE workos_user_id=$1")
        .bind(&workos)
        .fetch_one(&pool)
        .await
        .unwrap();
    let user_id: Uuid = sqlx::query_scalar("SELECT id FROM users WHERE workos_user_id=$1")
        .bind(&workos)
        .fetch_one(&pool)
        .await
        .unwrap();
    fixtures::grant_free_beta(&pool, tenant_id, user_id)
        .await
        .unwrap();

    let (holder, archive, existing) =
        legacy_holder_with_purged_missing_post(&pool, tenant_id, user_id).await;
    let reparse = normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "reddit",
        archive.clone(),
        "\"etag-reparse-delete-holder\"",
    )
    .await;
    sqlx::query(
        "UPDATE archive_imports SET status='deleted',cancel_requested_at=COALESCE(cancel_requested_at,now()),finished_at=now(),updated_at=now() WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(holder)
    .execute(&pool)
    .await
    .unwrap();
    let reparse_fp: Option<Vec<u8>> = sqlx::query_scalar(
        "SELECT archive_fingerprint FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(reparse)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(reparse_fp.is_some());

    let csrf = fetch_csrf(&app, &mut jar).await;
    let mut headers = web_mutation_headers(&csrf);
    headers.push((
        "idempotency-key",
        format!("delete-reparse-holder-{}", Uuid::new_v4()),
    ));
    let deleted = call(
        &app,
        Method::DELETE,
        &format!("/v1/archive-imports/{reparse}"),
        Some(&mut jar),
        &headers,
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::ACCEPTED, "{}", deleted.text());
    let after: (String, Option<Vec<u8>>, Option<Uuid>) = sqlx::query_as(
        "SELECT status,archive_fingerprint,reparse_of_import_id FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(reparse)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(after, ("deleting".into(), reparse_fp, Some(holder)));

    let next = normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "reddit",
        archive,
        "\"etag-after-holder-deleted-delete\"",
    )
    .await;
    let next_link: Option<Uuid> = sqlx::query_scalar(
        "SELECT reparse_of_import_id FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(next)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(next_link, Some(holder));
    let missing: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM content_items WHERE tenant_id=$1 AND source_logical_id='c2'",
    )
    .bind(tenant_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(missing, 0, "the next upload stays merge-only");
    let date: Option<chrono::DateTime<chrono::Utc>> = sqlx::query_scalar(
        "SELECT content_created_at FROM content_items WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(existing)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        date.expect("next upload fills the existing date")
            .to_rfc3339(),
        "2025-12-05T22:34:00+00:00"
    );
    let identifiers: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM deleted_content_keys WHERE tenant_id=$1")
            .bind(tenant_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(identifiers, 0);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires migrated local Postgres"]
async fn import_records_known_gaps_and_duplicate_copies_them() {
    let _env = env_guard().await;
    let _keys = EnvRestore::set("ARCHIVE_FINGERPRINT_KEYS", KEY_V7);
    let pool = migrated_pool().await;
    let (tenant_id, user_id) = new_user(&pool).await;
    let blob = Arc::new(InMemoryBlobStore::default());

    let comments_only = reddit_zip(&[(
        "comments.csv",
        "id,permalink,date,subreddit,parent,body\nc1,/r/s/comments/p1/title/c1,2026-07-23T12:01:00Z,s,t3_p1,comment body\n",
    )]);
    let original = normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "reddit",
        comments_only.clone(),
        "\"etag-gap-1\"",
    )
    .await;
    let duplicate = normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "reddit",
        comments_only,
        "\"etag-gap-2\"",
    )
    .await;
    let gaps: Vec<String> = sqlx::query_scalar(
        "SELECT coverage_gaps FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(original)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(gaps, vec!["reddit_posts_missing"]);
    let duplicate_state: (Option<Uuid>, Vec<String>) = sqlx::query_as(
        "SELECT duplicate_of_import_id, coverage_gaps FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(duplicate)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(duplicate_state, (Some(original), gaps));

    let both = reddit_zip(&[
        (
            "comments.csv",
            "id,permalink,date,subreddit,parent,body\nc2,/r/s/comments/p2/title/c2,2026-07-23T12:01:00Z,s,t3_p2,comment body\n",
        ),
        (
            "posts.csv",
            "id,permalink,date,subreddit,title,url,body\np2,/r/s/comments/p2/title,2026-07-23T12:00:00Z,s,Title,https://example.invalid,post body\n",
        ),
    ]);
    let complete = normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "reddit",
        both,
        "\"etag-both\"",
    )
    .await;
    let complete_gaps: Vec<String> = sqlx::query_scalar(
        "SELECT coverage_gaps FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(complete)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(complete_gaps.is_empty());

    let x_partial = x_zip(
        r#"window.YTD.tweets.part0 = [
          {"tweet":{"id_str":"1","full_text":"tweet","created_at":"Thu Jul 23 12:00:00 +0000 2026"}}
        ]"#,
    );
    let x_import = normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "x",
        x_partial,
        "\"etag-x-gap\"",
    )
    .await;
    let x_gaps: Vec<String> = sqlx::query_scalar(
        "SELECT coverage_gaps FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(x_import)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(x_gaps, vec!["x_notes_missing", "x_deleted_tweets_missing"]);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires migrated local Postgres"]
async fn missing_post_date_is_filled_by_reimport_without_guessing() {
    let _env = env_guard().await;
    let _keys = EnvRestore::set("ARCHIVE_FINGERPRINT_KEYS", KEY_V7);
    let pool = migrated_pool().await;
    let (tenant_id, user_id) = new_user(&pool).await;
    let blob = Arc::new(InMemoryBlobStore::default());
    let import = ready_import(&pool, tenant_id, user_id, "reddit").await;
    let content_id = seed_content(
        &pool,
        tenant_id,
        user_id,
        "reddit",
        "c9",
        "c9",
        "keep this body",
        None,
    )
    .await;
    link_import(&pool, tenant_id, import, content_id).await;

    let archive = reddit_zip(&[(
        "comments.csv",
        "id,permalink,date,subreddit,parent,body\nc9,/r/s/comments/p1/title/c9,2025-12-05 22:34:00 UTC,s,t3_p1,different body\n",
    )]);
    normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "reddit",
        archive,
        "\"etag-date-fill\"",
    )
    .await;

    let row: (String, Option<chrono::DateTime<chrono::Utc>>) = sqlx::query_as(
        "SELECT body, content_created_at FROM content_items WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(content_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(row.0, "keep this body");
    assert_eq!(
        row.1.expect("re-import fills missing date").to_rfc3339(),
        "2025-12-05T22:34:00+00:00"
    );
}
