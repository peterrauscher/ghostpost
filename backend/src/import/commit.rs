//! Publishes an import's staged records as the user's content items.
//!
//! The whole publication is one transaction fenced on the caller's work-item
//! lease: a worker that lost its lease changes nothing, and a record Postgres
//! rejects aborts every insert made before it.
use chrono::{DateTime, Utc};
use serde::Deserialize;
use sqlx::types::Json;
use sqlx::{PgConnection, PgPool};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

use crate::domain::content_identity::{self, ArchiveKey};
use crate::error::{AppError, AppResult};

/// Staged rows are read in keyset pages (by `source_revision_id`) inside the
/// fenced transaction, never all at once.
const COMMIT_PAGE: i64 = 1_000;

/// Locks the import and the running work item that holds its lease. No row
/// means the lease was lost and nothing may be published.
const LEASE_FENCE_SQL: &str = r#"
SELECT a.user_id, a.platform, a.reparse_of_import_id
FROM work_items w
JOIN archive_imports a
  ON a.tenant_id = w.tenant_id AND a.id = (w.payload->>'import_id')::uuid
WHERE w.tenant_id = $1 AND a.id = $2 AND w.lease_owner = $3 AND w.status = 'running'
  AND a.status NOT IN ('deleting', 'deleted', 'cancelled')
  AND a.cancel_requested_at IS NULL
FOR UPDATE
"#;

const STAGED_PAGE_SQL: &str = r#"
SELECT source_revision_id, record_json, content_hmac
FROM import_staging_records
WHERE tenant_id = $1 AND import_id = $2 AND source_revision_id > $3
ORDER BY source_revision_id
LIMIT $4
"#;

const SELECT_EXISTING_PAGE_SQL: &str = r#"
SELECT id, source_logical_id, source_revision_id, content_state, content_created_at,
       text_format, title, body,
       deletion_pending_at IS NOT NULL AS deletion_pending,
       purged_at IS NOT NULL AS purged
FROM content_items
WHERE tenant_id = $1 AND source_logical_id = ANY($2)
"#;

/// Inserts a first-seen logical item. `$4` fills both `kind` and `record_type`;
/// the owner comes from the import row.
const INSERT_CONTENT_ITEM_SQL: &str = r#"
INSERT INTO content_items (
    tenant_id, user_id, platform, kind, authorship, title, body,
    source_logical_id, source_revision_id, record_type, text_format,
    content_state, content_hmac, relation_confidence, source_url,
    content_created_at
)
SELECT tenant_id, user_id, $3, $4, $5, $6, $7, $8, $9, $4, $10, $11, $12, $13, $14, $15
FROM archive_imports
WHERE tenant_id = $1 AND id = $2
RETURNING id
"#;

/// Applies an accepted newer (or equivalent) revision, syncing all mutable
/// record metadata along with the body and source link.
const UPDATE_CONTENT_ITEM_SQL: &str = r#"
UPDATE content_items
SET source_revision_id = $3,
    title = $4,
    body = $5,
    kind = $6,
    authorship = $7,
    record_type = $8,
    text_format = $9,
    content_state = $10,
    content_hmac = $11,
    source_url = COALESCE($12, source_url),
    content_created_at = COALESCE($13, content_created_at),
    updated_at = now()
WHERE tenant_id = $1 AND id = $2
RETURNING id
"#;

/// Re-import fills a missing post date even when the content revision itself
/// was not accepted (unknown or older ordering).
const FILL_CONTENT_DATE_SQL: &str = r#"
UPDATE content_items
SET content_created_at = $3,
    updated_at = now()
WHERE tenant_id = $1 AND id = $2 AND content_created_at IS NULL
"#;

/// A source-deleted/removed record hides any flags that still reference it,
/// matching `delete_local`'s existing hide semantics.
const HIDE_CONTENT_FLAGS_SQL: &str = r#"
UPDATE flagged_posts
SET hidden_at = COALESCE(hidden_at, now()),
    updated_at = now()
WHERE tenant_id = $1 AND content_item_id = $2 AND hidden_at IS NULL
"#;

const LINK_CONTENT_ITEMS_SQL: &str = r#"
INSERT INTO archive_import_content_items (tenant_id, import_id, content_item_id)
SELECT $1, $2, unnest($3::uuid[])
ON CONFLICT DO NOTHING
"#;

const MARK_IMPORT_READY_SQL: &str = r#"
UPDATE archive_imports
SET status = 'ready',
    item_count = (
        SELECT count(*) FROM archive_import_content_items
        WHERE tenant_id = $1 AND import_id = $2
    ),
    finished_at = now(),
    updated_at = now()
WHERE tenant_id = $1 AND id = $2
"#;

const CLEAR_STAGING_SQL: &str =
    "DELETE FROM import_staging_records WHERE tenant_id = $1 AND import_id = $2";

const CLEAR_INDEX_SQL: &str =
    "DELETE FROM import_index_entries WHERE tenant_id = $1 AND import_id = $2";

/// One `import_staging_records` row. `record_json` is `NOT NULL`, so a
/// conflicting re-stage (which tries to null it) fails when it is staged and
/// never reaches commit; a row that cannot be decoded aborts the commit.
#[derive(sqlx::FromRow)]
struct StagedRow {
    source_revision_id: String,
    record_json: Json<StagedRecord>,
    content_hmac: Vec<u8>,
}

/// The fields of a staged `NormalizedArchiveRecord` that publication needs.
/// Values go to Postgres as stored: its CHECK constraints, not this reader,
/// decide whether a record is acceptable.
#[derive(Deserialize)]
struct StagedRecord {
    platform: String,
    source_logical_id: String,
    source_revision_id: String,
    record_type: String,
    authorship: String,
    text_format: String,
    state: String,
    relation_confidence: String,
    title: Option<String>,
    body: Option<String>,
    #[serde(default)]
    source_url: Option<String>,
    #[serde(default)]
    created_at: Option<DateTime<Utc>>,
}

#[derive(sqlx::FromRow)]
struct ExistingContent {
    id: Uuid,
    source_logical_id: String,
    source_revision_id: Option<String>,
    content_state: Option<String>,
    content_created_at: Option<DateTime<Utc>>,
    text_format: Option<String>,
    title: Option<String>,
    body: Option<String>,
    deletion_pending: bool,
    purged: bool,
}

type Tombstones = HashSet<(i16, [u8; 32])>;

/// Numeric X edit revisions increase with time; equal IDs are the same
/// revision. Any other pair cannot be ordered from the archive.
fn revision_order(existing: Option<&str>, incoming: &str) -> Option<Ordering> {
    match (existing, incoming.parse::<u64>()) {
        (Some(existing), Ok(incoming)) => existing
            .parse::<u64>()
            .ok()
            .map(|existing| existing.cmp(&incoming)),
        (Some(existing), Err(_)) if existing == incoming => Some(Ordering::Equal),
        _ => None,
    }
}

/// Returns whether an incoming record may replace an existing readable row.
/// Older X revisions never replace newer ones. When ordering cannot be known
/// (non-numeric IDs or a conflicting same-revision payload), the existing row
/// wins: an older archive uploaded later cannot overwrite newer content.
fn should_replace(
    existing: &ExistingContent,
    record: &StagedRecord,
    existing_state: Option<&str>,
) -> bool {
    if existing_state == Some("deleted") {
        // `deleted` is terminal, but a newer (or equal) deletion revision still
        // advances the stored revision; older or unknown ordering keeps it.
        return record.state == "deleted"
            && matches!(
                revision_order(
                    existing.source_revision_id.as_deref(),
                    &record.source_revision_id,
                ),
                Some(Ordering::Less | Ordering::Equal)
            );
    }
    // A source deletion is terminal. A `[removed]` row follows the same
    // unknown-order rule as active content: an archive cannot tell which side
    // is newer, so the existing row wins.
    if record.state == "deleted" {
        return true;
    }
    match revision_order(
        existing.source_revision_id.as_deref(),
        &record.source_revision_id,
    ) {
        Some(Ordering::Greater) => false,
        Some(Ordering::Less) => true,
        Some(Ordering::Equal) => {
            let existing_format = existing.text_format.as_deref().unwrap_or("standard");
            if existing_format != "long_form_note" && record.text_format == "long_form_note" {
                true
            } else if existing_format == "long_form_note" && record.text_format == "standard" {
                false
            } else {
                existing.title == record.title && existing.body == record.body
            }
        }
        None => false,
    }
}

fn is_tombstoned(
    tombstones: &Tombstones,
    keys: &[ArchiveKey],
    tenant_id: Uuid,
    platform: &str,
    source_logical_id: &str,
) -> bool {
    keys.iter().any(|key| {
        tombstones.contains(&(
            key.version,
            content_identity::deleted_content_identifier(
                key,
                tenant_id,
                platform,
                source_logical_id,
            ),
        ))
    })
}

/// Returns `Ok(false)` when the lease was lost, or when the import row
/// disappeared while publishing; the caller reports both as a lost fence.
pub async fn commit_staged(
    pool: &PgPool,
    tenant_id: Uuid,
    import_id: Uuid,
    lease_owner: &str,
) -> AppResult<bool> {
    let keys = content_identity::archive_keys()?;
    commit_staged_with_keys(pool, tenant_id, import_id, lease_owner, &keys).await
}

pub async fn commit_staged_with_keys(
    pool: &PgPool,
    tenant_id: Uuid,
    import_id: Uuid,
    lease_owner: &str,
    keys: &[ArchiveKey],
) -> AppResult<bool> {
    if keys.is_empty() {
        return Err(AppError::Worker("ARCHIVE_FINGERPRINT_KEYS is empty".into()));
    }
    let mut tx = pool.begin().await?;

    // Same lock order as purge and account purge: tenant content first, rows second.
    content_identity::lock_tenant_content(&mut tx, tenant_id).await?;

    let lease: Option<(Uuid, String, Option<Uuid>)> = sqlx::query_as(LEASE_FENCE_SQL)
        .bind(tenant_id)
        .bind(import_id)
        .bind(lease_owner)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((user_id, import_platform, reparse_of)) = lease else {
        return Ok(false);
    };
    // A legacy-holder reparse keeps the holder in `reparse_of_import_id`. It
    // may only refresh content that still exists; missing rows may have been
    // purged before identifiers existed and must never be re-inserted.
    let merge_only = reparse_of.is_some();

    let configured_versions: HashSet<i16> = keys.iter().map(|key| key.version).collect();
    let mut tombstones: Tombstones = HashSet::new();
    let rows: Vec<(i16, Vec<u8>)> = sqlx::query_as(
        "SELECT key_version, identifier FROM deleted_content_keys \
         WHERE tenant_id = $1 AND platform = $2",
    )
    .bind(tenant_id)
    .bind(&import_platform)
    .fetch_all(&mut *tx)
    .await?;
    for (version, bytes) in rows {
        if !configured_versions.contains(&version) {
            return Err(AppError::Worker(
                "deleted-content identifier key version is not configured".into(),
            ));
        }
        if let Ok(identifier) = <[u8; 32]>::try_from(bytes) {
            tombstones.insert((version, identifier));
        }
    }

    let mut after = String::new();

    loop {
        let page: Vec<StagedRow> = sqlx::query_as(STAGED_PAGE_SQL)
            .bind(tenant_id)
            .bind(import_id)
            .bind(&after)
            .bind(COMMIT_PAGE)
            .fetch_all(&mut *tx)
            .await?;

        let Some(last) = page.last() else { break };
        after = last.source_revision_id.clone();

        let logical_ids: Vec<String> = page
            .iter()
            .map(|row| row.record_json.0.source_logical_id.clone())
            .collect();
        let existing_rows: Vec<ExistingContent> = sqlx::query_as(SELECT_EXISTING_PAGE_SQL)
            .bind(tenant_id)
            .bind(&logical_ids)
            .fetch_all(&mut *tx)
            .await?;
        let mut existing: HashMap<String, ExistingContent> = existing_rows
            .into_iter()
            .map(|row| (row.source_logical_id.clone(), row))
            .collect();

        let mut links: Vec<Uuid> = Vec::with_capacity(page.len());
        for row in &page {
            if let Some(content_item_id) = publish_record(
                &mut tx,
                tenant_id,
                user_id,
                import_id,
                row,
                keys,
                &mut tombstones,
                &mut existing,
                merge_only,
            )
            .await?
            {
                links.push(content_item_id);
            }
        }
        if !links.is_empty() {
            sqlx::query(LINK_CONTENT_ITEMS_SQL)
                .bind(tenant_id)
                .bind(import_id)
                .bind(&links)
                .execute(&mut *tx)
                .await?;
        }
    }

    let imports_marked_ready = sqlx::query(MARK_IMPORT_READY_SQL)
        .bind(tenant_id)
        .bind(import_id)
        .execute(&mut *tx)
        .await?
        .rows_affected();

    for clear_sql in [CLEAR_STAGING_SQL, CLEAR_INDEX_SQL] {
        sqlx::query(clear_sql)
            .bind(tenant_id)
            .bind(import_id)
            .execute(&mut *tx)
            .await?;
    }

    tx.commit().await?;

    Ok(imports_marked_ready == 1)
}

/// Upserts one staged record into `content_items`. Returns the canonical item
/// to link to the import, or `None` when the record is a locally deleted post
/// (pending, purged, or matching a retained identifier) and must stay gone.
#[allow(clippy::too_many_arguments)]
async fn publish_record(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    user_id: Uuid,
    import_id: Uuid,
    row: &StagedRow,
    keys: &[ArchiveKey],
    tombstones: &mut Tombstones,
    existing: &mut HashMap<String, ExistingContent>,
    merge_only: bool,
) -> AppResult<Option<Uuid>> {
    let record = &row.record_json.0;
    let platform = record.platform.as_str();
    let logical_id = record.source_logical_id.as_str();

    if is_tombstoned(tombstones, keys, tenant_id, platform, logical_id) {
        return Ok(None);
    }

    let prior = existing.remove(logical_id);
    let source_url = crate::domain::source_link::canonical_source_url(
        platform,
        record.source_url.as_deref(),
        Some(&record.source_revision_id),
    );
    let incoming_tombstone = matches!(record.state.as_str(), "deleted" | "removed");

    if let Some(prior) = prior {
        if prior.deletion_pending || prior.purged {
            if !keys.is_empty() {
                content_identity::remember_deleted_content(
                    conn, tenant_id, user_id, platform, logical_id, keys,
                )
                .await?;
                if let Some(key) = keys.last() {
                    tombstones.insert((
                        key.version,
                        content_identity::deleted_content_identifier(
                            key, tenant_id, platform, logical_id,
                        ),
                    ));
                }
            }
            existing.insert(logical_id.to_owned(), prior);
            return Ok(None);
        }

        let existing_state = prior.content_state.as_deref();
        let existing_tombstoned = matches!(existing_state, Some("deleted" | "removed"));
        let replace = should_replace(&prior, record, existing_state);

        // Lock/hide flags before touching content, matching delete_local's
        // flag-then-content lock order.
        if existing_tombstoned || (replace && incoming_tombstone) {
            sqlx::query(HIDE_CONTENT_FLAGS_SQL)
                .bind(tenant_id)
                .bind(prior.id)
                .execute(&mut *conn)
                .await?;
        }

        let content_item_id = if replace {
            // A source deletion is terminal even when its revision is older or
            // unorderable, but it must never move `source_revision_id` (or the
            // canonical link) backwards.
            let order = revision_order(
                prior.source_revision_id.as_deref(),
                &record.source_revision_id,
            );
            let preserve_existing_revision =
                record.state == "deleted" && matches!(order, Some(Ordering::Greater) | None);
            let effective_revision_id = if preserve_existing_revision {
                prior
                    .source_revision_id
                    .as_deref()
                    .unwrap_or(record.source_revision_id.as_str())
            } else {
                record.source_revision_id.as_str()
            };
            let effective_source_url = if preserve_existing_revision {
                None
            } else {
                source_url.as_deref()
            };
            let id = sqlx::query_scalar(UPDATE_CONTENT_ITEM_SQL)
                .bind(tenant_id)
                .bind(prior.id)
                .bind(effective_revision_id)
                .bind(&record.title)
                .bind(&record.body)
                .bind(&record.record_type)
                .bind(&record.authorship)
                .bind(&record.record_type)
                .bind(&record.text_format)
                .bind(&record.state)
                .bind(&row.content_hmac)
                .bind(effective_source_url)
                .bind(record.created_at)
                .fetch_one(&mut *conn)
                .await?;
            existing.insert(
                logical_id.to_owned(),
                ExistingContent {
                    id,
                    source_logical_id: logical_id.to_owned(),
                    source_revision_id: Some(effective_revision_id.to_owned()),
                    content_state: Some(record.state.clone()),
                    content_created_at: prior.content_created_at.or(record.created_at),
                    text_format: Some(record.text_format.clone()),
                    title: record.title.clone(),
                    body: record.body.clone(),
                    deletion_pending: false,
                    purged: false,
                },
            );
            id
        } else {
            if prior.content_created_at.is_none() {
                if let Some(date) = record.created_at {
                    sqlx::query(FILL_CONTENT_DATE_SQL)
                        .bind(tenant_id)
                        .bind(prior.id)
                        .bind(date)
                        .execute(&mut *conn)
                        .await?;
                }
            }
            let id = prior.id;
            let mut updated = prior;
            updated.content_created_at = updated.content_created_at.or(record.created_at);
            existing.insert(logical_id.to_owned(), updated);
            id
        };

        Ok(Some(content_item_id))
    } else {
        if merge_only {
            return Ok(None);
        }
        let content_item_id = sqlx::query_scalar(INSERT_CONTENT_ITEM_SQL)
            .bind(tenant_id)
            .bind(import_id)
            .bind(platform)
            .bind(&record.record_type)
            .bind(&record.authorship)
            .bind(&record.title)
            .bind(&record.body)
            .bind(logical_id)
            .bind(&record.source_revision_id)
            .bind(&record.text_format)
            .bind(&record.state)
            .bind(&row.content_hmac)
            .bind(&record.relation_confidence)
            .bind(source_url.as_deref())
            .bind(record.created_at)
            .fetch_one(&mut *conn)
            .await?;

        existing.insert(
            logical_id.to_owned(),
            ExistingContent {
                id: content_item_id,
                source_logical_id: logical_id.to_owned(),
                source_revision_id: Some(record.source_revision_id.clone()),
                content_state: Some(record.state.clone()),
                content_created_at: record.created_at,
                text_format: Some(record.text_format.clone()),
                title: record.title.clone(),
                body: record.body.clone(),
                deletion_pending: false,
                purged: false,
            },
        );
        Ok(Some(content_item_id))
    }
}
