//! Publishes an import's staged records as the user's content items.
//!
//! The whole publication is one transaction fenced on the caller's work-item
//! lease: a worker that lost its lease changes nothing, and a record Postgres
//! rejects aborts every insert made before it.
use serde::Deserialize;
use sqlx::types::Json;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

/// Staged rows are read in keyset pages (by `source_revision_id`) inside the
/// fenced transaction, never all at once.
const COMMIT_PAGE: i64 = 1_000;

/// Locks the import and the running work item that holds its lease. No row
/// means the lease was lost and nothing may be published.
const LEASE_FENCE_SQL: &str = r#"
SELECT 1
FROM work_items w
JOIN archive_imports a
  ON a.tenant_id = w.tenant_id AND a.id = (w.payload->>'import_id')::uuid
WHERE w.tenant_id = $1 AND a.id = $2 AND w.lease_owner = $3 AND w.status = 'running'
FOR UPDATE
"#;

const STAGED_PAGE_SQL: &str = r#"
SELECT source_revision_id, record_json, content_hmac
FROM import_staging_records
WHERE tenant_id = $1 AND import_id = $2 AND source_revision_id > $3
ORDER BY source_revision_id
LIMIT $4
"#;

/// The latest revision of a logical id wins. `$4` fills both `kind` and
/// `record_type`; the owner comes from the import row.
const UPSERT_CONTENT_ITEM_SQL: &str = r#"
INSERT INTO content_items (
    tenant_id, user_id, platform, kind, authorship, title, body,
    source_logical_id, source_revision_id, record_type, text_format,
    content_state, content_hmac, relation_confidence, source_url
)
SELECT tenant_id, user_id, $3, $4, $5, $6, $7, $8, $9, $4, $10, $11, $12, $13, $14
FROM archive_imports
WHERE tenant_id = $1 AND id = $2
ON CONFLICT (tenant_id, source_logical_id) WHERE source_logical_id IS NOT NULL
DO UPDATE SET
    source_revision_id = EXCLUDED.source_revision_id,
    title = EXCLUDED.title,
    body = EXCLUDED.body,
    content_hmac = EXCLUDED.content_hmac,
    source_url = COALESCE(EXCLUDED.source_url, content_items.source_url),
    updated_at = now()
RETURNING id
"#;

const LINK_CONTENT_ITEM_SQL: &str = r#"
INSERT INTO archive_import_content_items (tenant_id, import_id, content_item_id)
VALUES ($1, $2, $3)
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
}

/// Returns `Ok(false)` when the lease was lost, or when the import row
/// disappeared while publishing; the caller reports both as a lost fence.
pub async fn commit_staged(
    pool: &PgPool,
    tenant_id: Uuid,
    import_id: Uuid,
    lease_owner: &str,
) -> Result<bool, sqlx::Error> {
    let mut tx = pool.begin().await?;

    let lease_held = sqlx::query(LEASE_FENCE_SQL)
        .bind(tenant_id)
        .bind(import_id)
        .bind(lease_owner)
        .fetch_optional(&mut *tx)
        .await?
        .is_some();

    if !lease_held {
        return Ok(false);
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

        for row in &page {
            publish_record(&mut tx, tenant_id, import_id, row).await?;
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

/// Upserts one staged record into `content_items` and links the resulting item
/// to the import.
async fn publish_record(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    import_id: Uuid,
    row: &StagedRow,
) -> Result<(), sqlx::Error> {
    let record = &row.record_json.0;
    let source_url = crate::domain::source_link::canonical_source_url(
        &record.platform,
        record.source_url.as_deref(),
        Some(&record.source_revision_id),
    );

    let content_item_id: Uuid = sqlx::query_scalar(UPSERT_CONTENT_ITEM_SQL)
        .bind(tenant_id)
        .bind(import_id)
        .bind(&record.platform)
        .bind(&record.record_type)
        .bind(&record.authorship)
        .bind(&record.title)
        .bind(&record.body)
        .bind(&record.source_logical_id)
        .bind(&record.source_revision_id)
        .bind(&record.text_format)
        .bind(&record.state)
        .bind(&row.content_hmac)
        .bind(&record.relation_confidence)
        .bind(source_url)
        .fetch_one(&mut *conn)
        .await?;

    sqlx::query(LINK_CONTENT_ITEM_SQL)
        .bind(tenant_id)
        .bind(import_id)
        .bind(content_item_id)
        .execute(&mut *conn)
        .await?;

    Ok(())
}
