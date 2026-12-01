//! Database fixtures shared by integration tests.

use chrono::{DateTime, Utc};
use ghostpost_backend::repository::entitlements::{self, EntitlementGrant};
use ghostpost_backend::repository::onboarding::OnboardingProfile;
use ghostpost_backend::repository::scans::Scan;
use ghostpost_backend::repository::work_items::WorkItem;
use serde_json::Value as JsonValue;
use sqlx::PgPool;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct Tenant {
    pub id: Uuid,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct User {
    pub tenant_id: Uuid,
    pub id: Uuid,
    pub workos_user_id: Option<String>,
    pub email: Option<String>,
    pub display_name: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ArchiveImport {
    pub tenant_id: Uuid,
    pub id: Uuid,
    pub user_id: Uuid,
    pub platform: String,
    pub status: String,
    pub item_count: Option<i32>,
    pub error_code: Option<String>,
    pub cancel_requested_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ContentItem {
    pub tenant_id: Uuid,
    pub id: Uuid,
    pub user_id: Uuid,
    pub platform: String,
    pub kind: String,
    pub authorship: String,
    pub title: Option<String>,
    pub body: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

pub async fn create_tenant(pool: &PgPool) -> Result<Tenant, sqlx::Error> {
    let row = sqlx::query!(
        r#"
INSERT INTO tenants DEFAULT VALUES
RETURNING id, created_at
"#
    )
    .fetch_one(pool)
    .await?;
    Ok(Tenant {
        id: row.id,
        created_at: row.created_at,
    })
}

pub async fn create_user(
    pool: &PgPool,
    tenant_id: Uuid,
    workos_user_id: Option<&str>,
    email: Option<&str>,
    display_name: Option<&str>,
) -> Result<User, sqlx::Error> {
    let row = sqlx::query!(
        r#"
INSERT INTO users (tenant_id, workos_user_id, email, display_name)
VALUES ($1, $2, $3, $4)
RETURNING tenant_id, id, workos_user_id, email, display_name, created_at, updated_at
"#,
        tenant_id,
        workos_user_id,
        email,
        display_name,
    )
    .fetch_one(pool)
    .await?;
    Ok(User {
        tenant_id: row.tenant_id,
        id: row.id,
        workos_user_id: row.workos_user_id,
        email: row.email.map(|e| e.to_string()),
        display_name: row.display_name,
        created_at: row.created_at,
        updated_at: row.updated_at,
    })
}

pub async fn create_import(
    pool: &PgPool,
    tenant_id: Uuid,
    user_id: Uuid,
    platform: &str,
) -> Result<ArchiveImport, sqlx::Error> {
    sqlx::query_as::<_, ArchiveImport>(
        r#"
INSERT INTO archive_imports (tenant_id, user_id, platform)
VALUES ($1, $2, $3)
RETURNING tenant_id, id, user_id, platform, status, item_count, error_code,
          cancel_requested_at, created_at, updated_at, finished_at
"#,
    )
    .bind(tenant_id)
    .bind(user_id)
    .bind(platform)
    .fetch_one(pool)
    .await
}

pub async fn insert_content_item(
    pool: &PgPool,
    tenant_id: Uuid,
    user_id: Uuid,
    platform: &str,
    kind: &str,
    authorship: &str,
    body: Option<&str>,
) -> Result<ContentItem, sqlx::Error> {
    sqlx::query_as::<_, ContentItem>(
        r#"
INSERT INTO content_items (tenant_id, user_id, platform, kind, authorship, body)
VALUES ($1, $2, $3, $4, $5, $6)
RETURNING tenant_id, id, user_id, platform, kind, authorship, title, body, created_at, updated_at
"#,
    )
    .bind(tenant_id)
    .bind(user_id)
    .bind(platform)
    .bind(kind)
    .bind(authorship)
    .bind(body)
    .fetch_one(pool)
    .await
}

pub async fn create_scan(
    pool: &PgPool,
    tenant_id: Uuid,
    user_id: Uuid,
) -> Result<Scan, sqlx::Error> {
    sqlx::query_as::<_, Scan>(
        r#"
INSERT INTO scans (tenant_id, user_id)
VALUES ($1, $2)
RETURNING tenant_id, id, user_id, status, phase, progress, cancel_requested_at,
          lease_owner, lease_expires_at, error_code, created_at, updated_at, finished_at
"#,
    )
    .bind(tenant_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

pub async fn request_cancel(pool: &PgPool, tenant_id: Uuid, id: Uuid) -> Result<u64, sqlx::Error> {
    let result = sqlx::query!(
        r#"
UPDATE work_items
SET cancel_requested_at = COALESCE(cancel_requested_at, now()),
    updated_at = now()
WHERE tenant_id = $1 AND id = $2
"#,
        tenant_id,
        id,
    )
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}

pub async fn upsert(
    pool: &PgPool,
    tenant_id: Uuid,
    user_id: Uuid,
    coming_up: &[String],
    concerns: &[String],
    platforms: &[String],
) -> Result<OnboardingProfile, sqlx::Error> {
    sqlx::query_as::<_, OnboardingProfile>(
        r#"
INSERT INTO onboarding_profiles (tenant_id, user_id, coming_up, concerns, platforms)
VALUES ($1, $2, $3, $4, $5)
ON CONFLICT (tenant_id, user_id) DO UPDATE
SET coming_up = EXCLUDED.coming_up,
    concerns = EXCLUDED.concerns,
    platforms = EXCLUDED.platforms,
    updated_at = now()
RETURNING tenant_id, id, user_id, coming_up, concerns, platforms, created_at, updated_at
"#,
    )
    .bind(tenant_id)
    .bind(user_id)
    .bind(coming_up)
    .bind(concerns)
    .bind(platforms)
    .fetch_one(pool)
    .await
}

pub async fn grant_free_beta(
    pool: &PgPool,
    tenant_id: Uuid,
    user_id: Uuid,
) -> Result<EntitlementGrant, sqlx::Error> {
    if let Some(existing) =
        entitlements::get_active_grant(pool, tenant_id, user_id, "free_beta").await?
    {
        return Ok(existing);
    }
    let row = sqlx::query!(
        r#"
INSERT INTO entitlement_grants (
  tenant_id, user_id, product_key, grant_source, review_access, rescan_limit, platform_limit
)
VALUES ($1, $2, 'free_beta', 'test', true, NULL, 2)
RETURNING tenant_id, id, user_id, product_key, grant_source, review_access, rescan_limit,
          platform_limit, scan_scope_id, valid_from, valid_until, revoked_at, created_at
"#,
        tenant_id,
        user_id,
    )
    .fetch_one(pool)
    .await?;
    Ok(map_grant(
        row.tenant_id,
        row.id,
        row.user_id,
        row.product_key,
        row.grant_source,
        row.review_access,
        row.rescan_limit,
        row.platform_limit,
        row.scan_scope_id,
        row.valid_from,
        row.valid_until,
        row.revoked_at,
        row.created_at,
    ))
}

fn map_grant(
    tenant_id: Uuid,
    id: Uuid,
    user_id: Uuid,
    product_key: String,
    grant_source: String,
    review_access: bool,
    rescan_limit: Option<i32>,
    platform_limit: Option<i32>,
    scan_scope_id: Option<Uuid>,
    valid_from: DateTime<Utc>,
    valid_until: Option<DateTime<Utc>>,
    revoked_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
) -> EntitlementGrant {
    EntitlementGrant {
        tenant_id,
        id,
        user_id,
        product_key,
        grant_source,
        review_access,
        rescan_limit,
        platform_limit,
        scan_scope_id,
        valid_from,
        valid_until,
        revoked_at,
        created_at,
    }
}

macro_rules! map_work_item {
    ($row:expr) => {{
        let row = $row;
        WorkItem {
            tenant_id: row.tenant_id,
            subject_user_id: row.subject_user_id,
            id: row.id,
            kind: row.kind,
            payload: row.payload,
            dedupe_key: row.dedupe_key,
            status: row.status,
            priority: row.priority,
            run_after: row.run_after,
            attempt_count: row.attempt_count,
            max_attempts: row.max_attempts,
            lease_owner: row.lease_owner,
            lease_expires_at: row.lease_expires_at,
            heartbeat_at: row.heartbeat_at,
            cancel_requested_at: row.cancel_requested_at,
            last_error: row.last_error,
            created_at: row.created_at,
            updated_at: row.updated_at,
            finished_at: row.finished_at,
        }
    }};
}

pub async fn enqueue(
    pool: &PgPool,
    tenant_id: Uuid,
    subject_user_id: Option<Uuid>,
    kind: &str,
    payload: JsonValue,
    dedupe_key: Option<&str>,
    priority: i32,
    max_attempts: i32,
) -> Result<WorkItem, sqlx::Error> {
    let row = sqlx::query!(
        r#"
INSERT INTO work_items (
  tenant_id, subject_user_id, kind, payload, dedupe_key, priority, max_attempts
)
VALUES ($1, $2, $3, $4, $5, $6, $7)
RETURNING tenant_id, subject_user_id, id, kind, payload, dedupe_key, status, priority,
          run_after, attempt_count, max_attempts, lease_owner, lease_expires_at, heartbeat_at,
          cancel_requested_at, last_error, created_at, updated_at, finished_at
"#,
        tenant_id,
        subject_user_id,
        kind,
        payload,
        dedupe_key,
        priority,
        max_attempts,
    )
    .fetch_one(pool)
    .await?;
    Ok(map_work_item!(row))
}

pub async fn get(
    pool: &PgPool,
    tenant_id: Uuid,
    id: Uuid,
) -> Result<Option<WorkItem>, sqlx::Error> {
    let row = sqlx::query!(
        r#"
SELECT tenant_id, subject_user_id, id, kind, payload, dedupe_key, status, priority,
       run_after, attempt_count, max_attempts, lease_owner, lease_expires_at, heartbeat_at,
       cancel_requested_at, last_error, created_at, updated_at, finished_at
FROM work_items
WHERE tenant_id = $1 AND id = $2
"#,
        tenant_id,
        id,
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|row| map_work_item!(row)))
}
