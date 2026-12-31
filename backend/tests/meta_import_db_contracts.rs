//! CRO-32 / CRO-43 database behavior against migrated Postgres.
//! Run on a fresh database:
//! `cargo test --locked --test meta_import_db_contracts -- --ignored --test-threads=1`
mod common;

use chrono::{DateTime, Utc};
use common::blob::InMemoryBlobStore;
use common::fixtures;
use common::*;
use ghostpost_backend::domain::content_identity::{self, ArchiveKey};
use ghostpost_backend::import::archive::SafeArchive;
use ghostpost_backend::import::meta;
use ghostpost_backend::import::{ArchivePlatform, FormatFamily};
use ghostpost_backend::jobs::archive_import::{normalize, NormalizeOutcome};
use ghostpost_backend::jobs::scan_posts;
use ghostpost_backend::repository::work_items::WorkItem;
use ghostpost_backend::scan::llm::stub::StubDeterministicProvider;
use ghostpost_backend::scan::llm::ScanLlmProvider;
use hmac::{Hmac, Mac};
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use std::ffi::OsString;
use std::io::{Cursor, Write};
use std::sync::Arc;
use uuid::Uuid;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

const KEY_V7: &str = r#"[{"version":7,"secret":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="}]"#;
type CommittedMetaRow = (
    String,
    String,
    String,
    Option<String>,
    Option<DateTime<Utc>>,
);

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

fn fingerprint(tenant_id: Uuid, user_id: Uuid, bytes: &[u8]) -> Vec<u8> {
    let mut mac = Hmac::<Sha256>::new_from_slice(&[0u8; 32]).unwrap();
    mac.update(tenant_id.as_bytes());
    mac.update(user_id.as_bytes());
    mac.update(&Sha256::digest(bytes));
    mac.finalize().into_bytes().to_vec()
}

async fn new_user(pool: &PgPool) -> (Uuid, Uuid) {
    let tenant = fixtures::create_tenant(pool).await.expect("tenant");
    let user = fixtures::create_user(pool, tenant.id, None, None, Some("Synthetic Meta User"))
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

fn parse_archive_records(
    platform: ArchivePlatform,
    archive: &[u8],
) -> Vec<ghostpost_backend::import::NormalizedArchiveRecord> {
    let mut indexed = SafeArchive::index(Cursor::new(archive.to_vec()), platform)
        .expect("index synthetic Meta archive");
    let names: Vec<String> = indexed
        .selected
        .iter()
        .map(|entry| entry.name.clone())
        .collect();
    let family = match platform {
        ArchivePlatform::Instagram => FormatFamily::InstagramJson,
        ArchivePlatform::Facebook => FormatFamily::FacebookJson,
        _ => panic!("not Meta"),
    };
    let mut records = Vec::new();
    for name in names {
        indexed
            .read_entry(&name, |reader| {
                meta::parse_file(
                    reader,
                    platform,
                    &name,
                    Uuid::nil(),
                    family,
                    &mut |record| {
                        records.push(record);
                        Ok(())
                    },
                )
                .map(|_| ())
            })
            .expect("parse synthetic Meta file");
    }
    records
}

async fn seed_meta_content(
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
    .expect("seed content")
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires migrated local Postgres"]
async fn meta_import_commits_real_dates_gaps_and_keeps_existing_on_unknown_order() {
    let _env = env_guard().await;
    let _keys = EnvRestore::set("ARCHIVE_FINGERPRINT_KEYS", KEY_V7);
    let pool = migrated_pool().await;
    let (tenant_id, user_id) = new_user(&pool).await;
    let blob = Arc::new(InMemoryBlobStore::default());

    let first_archive = zip(&[(
        "export-root/your_instagram_activity/media/posts_1.json",
        br#"[
          {"title":"Original caption","creation_timestamp":1718409600,"media":[{"uri":"media/posts/1.jpg"}]},
          {"title":"Second caption","creation_timestamp":1718409660,"media":[{"uri":"media/posts/2.jpg"}]}
        ]"#,
    )]);
    let first_import = normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "instagram",
        first_archive.clone(),
        "\"etag-meta-first\"",
    )
    .await;

    let committed: Vec<CommittedMetaRow> = sqlx::query_as(
        "SELECT source_logical_id, source_revision_id, body, platform, content_created_at FROM content_items WHERE tenant_id=$1 AND user_id=$2 ORDER BY body",
    )
    .bind(tenant_id)
    .bind(user_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(committed.len(), 2);
    assert!(committed
        .iter()
        .all(|row| row.3.as_deref() == Some("instagram")));
    assert_eq!(committed[0].2, "Original caption");
    assert_eq!(
        committed[0].4.expect("real date").to_rfc3339(),
        "2024-06-15T00:00:00+00:00"
    );
    assert_eq!(
        committed[1].4.expect("real date").to_rfc3339(),
        "2024-06-15T00:01:00+00:00"
    );
    let original_logical = committed[0].0.clone();
    let original_revision = committed[0].1.clone();

    let import_state: (String, Option<String>, Option<String>, Option<Vec<String>>) = sqlx::query_as(
        "SELECT status, format_family, format_confidence, coverage_gaps FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(first_import)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(import_state.0, "ready");
    assert_eq!(import_state.1.as_deref(), Some("InstagramJson"));
    assert_eq!(import_state.2.as_deref(), Some("confirmed"));
    let gaps = import_state.3.expect("coverage gaps recorded");
    assert!(gaps.contains(&"instagram_archived_posts_missing".to_string()));
    assert!(gaps.contains(&"instagram_stories_missing".to_string()));
    assert!(gaps.contains(&"instagram_reels_missing".to_string()));
    assert!(gaps.contains(&"instagram_comments_missing".to_string()));

    // Different file numbering and record order, with one edited caption at the
    // same real date and one new post. Content-derived IDs have unknown order:
    // the existing row wins, identical items stay single, new items insert.
    let second_archive = zip(&[(
        "legacy-root/content/posts_7.json",
        br#"[
          {"title":"Second caption","creation_timestamp":1718409660,"media":[{"uri":"media/posts/2.jpg"}]},
          {"title":"Edited caption","creation_timestamp":1718409600,"media":[{"uri":"media/posts/1.jpg"}]},
          {"title":"Third caption","creation_timestamp":1718409720,"media":[{"uri":"media/posts/3.jpg"}]}
        ]"#,
    )]);
    let second_import = normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "instagram",
        second_archive,
        "\"etag-meta-second\"",
    )
    .await;

    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT source_logical_id, source_revision_id, body FROM content_items WHERE tenant_id=$1 AND user_id=$2 ORDER BY body",
    )
    .bind(tenant_id)
    .bind(user_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        rows,
        vec![
            (
                original_logical.clone(),
                original_revision.clone(),
                "Original caption".into()
            ),
            (
                rows[1].0.clone(),
                rows[1].1.clone(),
                "Second caption".into()
            ),
            (rows[2].0.clone(), rows[2].1.clone(), "Third caption".into()),
        ],
        "existing content wins on unknown revision order and no duplicate rows appear"
    );
    let first_row: (String, String) = sqlx::query_as(
        "SELECT source_logical_id, body FROM content_items WHERE tenant_id=$1 AND user_id=$2 AND source_logical_id=$3",
    )
    .bind(tenant_id)
    .bind(user_id)
    .bind(&original_logical)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(first_row, (original_logical, "Original caption".into()));

    let second_state: (Option<String>, Option<String>, Vec<String>, i32) = sqlx::query_as(
        "SELECT format_family, format_confidence, coverage_gaps, item_count FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(second_import)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(second_state.0.as_deref(), Some("InstagramJson"));
    assert_eq!(second_state.1.as_deref(), Some("compatible"));
    assert!(second_state
        .2
        .contains(&"instagram_comments_missing".to_string()));
    assert_eq!(
        second_state.3, 3,
        "second import links all three canonical rows"
    );

    let content_count: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM content_items WHERE tenant_id=$1 AND user_id=$2",
    )
    .bind(tenant_id)
    .bind(user_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(content_count, 3);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires migrated local Postgres"]
async fn deleted_meta_post_stays_deleted_when_later_export_renumbers_and_reorders() {
    let _env = env_guard().await;
    let _keys = EnvRestore::set("ARCHIVE_FINGERPRINT_KEYS", KEY_V7);
    let pool = migrated_pool().await;
    let (tenant_id, user_id) = new_user(&pool).await;
    let blob = Arc::new(InMemoryBlobStore::default());

    let first_archive = zip(&[(
        "export-a/your_instagram_activity/media/posts_1.json",
        br#"[
          {"title":"Delete me","creation_timestamp":1718409600,"media":[{"uri":"media/posts/album/Delete_Me.JPG?token=1"}]},
          {"title":"Keep me","creation_timestamp":1718409660,"media":[{"uri":"media/posts/album/Keep_Me.png"}]}
        ]"#,
    )]);
    normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "instagram",
        first_archive,
        "\"etag-delete-first\"",
    )
    .await;
    let (deleted_id, deleted_logical): (Uuid, String) = sqlx::query_as(
        "SELECT id, source_logical_id FROM content_items WHERE tenant_id=$1 AND user_id=$2 AND body='Delete me'",
    )
    .bind(tenant_id)
    .bind(user_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let keep_logical: String = sqlx::query_scalar(
        "SELECT source_logical_id FROM content_items WHERE tenant_id=$1 AND user_id=$2 AND body='Keep me'",
    )
    .bind(tenant_id)
    .bind(user_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    let keys = [ArchiveKey {
        version: 7,
        secret: [0u8; 32],
    }];
    let mut tx = pool.begin().await.unwrap();
    content_identity::remember_deleted_content(
        &mut tx,
        tenant_id,
        user_id,
        "instagram",
        &deleted_logical,
        &keys,
    )
    .await
    .unwrap();
    sqlx::query("DELETE FROM content_items WHERE tenant_id=$1 AND id=$2")
        .bind(tenant_id)
        .bind(deleted_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let second_archive = zip(&[(
        "export-b/your_instagram_activity/media/posts_12.json",
        br#"[
          {"title":"Keep me","creation_timestamp":1718409660,"media":[{"uri":"photos_and_videos/renamed/Keep_Me.webp"}]},
          {"title":"Delete me","creation_timestamp":1718409600,"media":[{"uri":"photos_and_videos/renamed/Delete_Me.JPEG?x=2"}]}
        ]"#,
    )]);
    let second_import = normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "instagram",
        second_archive,
        "\"etag-delete-second\"",
    )
    .await;

    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT source_logical_id, body FROM content_items WHERE tenant_id=$1 AND user_id=$2",
    )
    .bind(tenant_id)
    .bind(user_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].1, "Keep me");
    assert_eq!(
        rows[0].0, keep_logical,
        "a directory/quality/extension change keeps the existing row"
    );
    assert!(rows[0].0 != deleted_logical);
    let links: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM archive_import_content_items WHERE tenant_id=$1 AND import_id=$2",
    )
    .bind(tenant_id)
    .bind(second_import)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(links, 1, "the tombstoned post is never relinked");
    let retained: Vec<u8> = sqlx::query_scalar(
        "SELECT identifier FROM deleted_content_keys WHERE tenant_id=$1 AND user_id=$2 AND platform='instagram'",
    )
    .bind(tenant_id)
    .bind(user_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        retained,
        content_identity::deleted_content_identifier(
            &keys[0],
            tenant_id,
            "instagram",
            &deleted_logical
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires migrated local Postgres"]
async fn same_second_meta_posts_both_survive_import() {
    let _env = env_guard().await;
    let _keys = EnvRestore::set("ARCHIVE_FINGERPRINT_KEYS", KEY_V7);
    let pool = migrated_pool().await;
    let (tenant_id, user_id) = new_user(&pool).await;
    let blob = Arc::new(InMemoryBlobStore::default());
    let archive = zip(&[(
        "your_instagram_activity/media/posts_1.json",
        br#"[{"title":"First same second","creation_timestamp":1718409600,"media":[]},{"title":"Second same second","creation_timestamp":1718409600,"media":[]}]"#,
    )]);
    normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "instagram",
        archive,
        "\"etag-same-second\"",
    )
    .await;
    let bodies: Vec<String> = sqlx::query_scalar(
        "SELECT body FROM content_items WHERE tenant_id=$1 AND user_id=$2 ORDER BY body",
    )
    .bind(tenant_id)
    .bind(user_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(bodies, vec!["First same second", "Second same second"]);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires migrated local Postgres"]
async fn disabled_meta_content_is_not_sent_to_scan_input() {
    let _env = env_guard().await;
    let _keys = EnvRestore::set("ARCHIVE_FINGERPRINT_KEYS", KEY_V7);
    let _scan_keys = EnvRestore::set(
        "SCAN_BATCH_HMAC_KEYS",
        r#"[{"id":"local_v1","secret":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="}]"#,
    );
    let pool = migrated_pool().await;
    let (tenant_id, user_id) = new_user(&pool).await;
    fixtures::upsert(
        &pool,
        tenant_id,
        user_id,
        &["college_apps".into()],
        &["negativity".into()],
        &["instagram".into()],
    )
    .await
    .expect("onboarding");
    let import = fixtures::create_import(&pool, tenant_id, user_id, "instagram")
        .await
        .expect("import");
    sqlx::query(
        "UPDATE archive_imports SET status='ready',finished_at=now(),updated_at=now() WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(import.id)
    .execute(&pool)
    .await
    .unwrap();
    let content_id = seed_meta_content(
        &pool,
        tenant_id,
        user_id,
        "instagram",
        "meta-v1:instagram:post:disabled-scan-test",
        "meta-v1:instagram:post:disabled-scan-revision",
        "these people are so dumb and worthless honestly",
        Some("2024-06-15T00:00:00Z"),
    )
    .await;
    sqlx::query(
        "INSERT INTO archive_import_content_items(tenant_id,import_id,content_item_id) VALUES($1,$2,$3)",
    )
    .bind(tenant_id)
    .bind(import.id)
    .bind(content_id)
    .execute(&pool)
    .await
    .unwrap();
    let scan = fixtures::create_scan(&pool, tenant_id, user_id)
        .await
        .expect("scan");
    let work = fixtures::enqueue(
        &pool,
        tenant_id,
        Some(user_id),
        "scan_posts",
        json!({"scanId": scan.id, "archiveImportIds": [import.id]}),
        None,
        0,
        3,
    )
    .await
    .expect("work");
    let provider: Arc<dyn ScanLlmProvider> = Arc::new(StubDeterministicProvider);
    scan_posts::handle(&pool, &work, provider)
        .await
        .expect("scan handle");
    let status: String =
        sqlx::query_scalar("SELECT status FROM scans WHERE tenant_id=$1 AND id=$2")
            .bind(tenant_id)
            .bind(scan.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(status, "succeeded");
    let flags: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM flagged_posts WHERE tenant_id=$1 AND scan_id=$2",
    )
    .bind(tenant_id)
    .bind(scan.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(flags, 0, "disabled Meta content is outside scan input");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires migrated local Postgres"]
async fn legacy_meta_holder_reparse_fills_dates_and_gaps_without_duplicates() {
    let _env = env_guard().await;
    let _keys = EnvRestore::set("ARCHIVE_FINGERPRINT_KEYS", KEY_V7);
    let pool = migrated_pool().await;
    let (tenant_id, user_id) = new_user(&pool).await;
    let blob = Arc::new(InMemoryBlobStore::default());

    let archive = zip(&[(
        "your_instagram_activity/media/posts_1.json",
        br#"[{"title":"Legacy holder caption","creation_timestamp":1718409600,"media":[]}]"#,
    )]);
    let parsed = parse_archive_records(ArchivePlatform::Instagram, &archive);
    assert_eq!(parsed.len(), 1);
    let logical_id = parsed[0].source_logical_id.clone();
    let revision_id = parsed[0].source_revision_id.clone();

    let holder = fixtures::create_import(&pool, tenant_id, user_id, "instagram")
        .await
        .expect("holder");
    sqlx::query("UPDATE archive_imports SET status='ready',finished_at=now(),updated_at=now() WHERE tenant_id=$1 AND id=$2")
        .bind(tenant_id)
        .bind(holder.id)
        .execute(&pool)
        .await
        .unwrap();
    let content_id = seed_meta_content(
        &pool,
        tenant_id,
        user_id,
        "instagram",
        &logical_id,
        &revision_id,
        "Legacy holder caption",
        None,
    )
    .await;
    sqlx::query(
        "INSERT INTO archive_import_content_items(tenant_id,import_id,content_item_id) VALUES($1,$2,$3)",
    )
    .bind(tenant_id)
    .bind(holder.id)
    .bind(content_id)
    .execute(&pool)
    .await
    .unwrap();
    let fp = fingerprint(tenant_id, user_id, &archive);
    sqlx::query(
        "UPDATE archive_imports SET archive_fingerprint=$3,fingerprint_key_version=7,coverage_gaps=NULL WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(holder.id)
    .bind(&fp)
    .execute(&pool)
    .await
    .unwrap();

    let reparsed = normalize_archive(
        &pool,
        &blob,
        tenant_id,
        user_id,
        "instagram",
        archive,
        "\"etag-meta-legacy\"",
    )
    .await;
    let holder_state: (Option<Vec<u8>>, Option<Vec<String>>) = sqlx::query_as(
        "SELECT archive_fingerprint, coverage_gaps FROM archive_imports WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(holder.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(holder_state.0.is_none());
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
        "legacy holder is reparsed, not duplicated"
    );
    assert!(new_state
        .1
        .expect("gaps")
        .contains(&"instagram_archived_posts_missing".to_string()));
    let date: Option<chrono::DateTime<chrono::Utc>> = sqlx::query_scalar(
        "SELECT content_created_at FROM content_items WHERE tenant_id=$1 AND id=$2",
    )
    .bind(tenant_id)
    .bind(content_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        date.expect("reparse fills date").to_rfc3339(),
        "2024-06-15T00:00:00+00:00"
    );
    let content_count: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM content_items WHERE tenant_id=$1 AND user_id=$2",
    )
    .bind(tenant_id)
    .bind(user_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(content_count, 1);
}
