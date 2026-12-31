use chrono::{DateTime, Utc};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct EntitlementGrant {
    pub tenant_id: Uuid,
    pub id: Uuid,
    pub user_id: Uuid,
    pub product_key: String,
    pub grant_source: String,
    pub review_access: bool,
    pub rescan_limit: Option<i32>,
    pub platform_limit: Option<i32>,
    pub post_limit: Option<i32>,
    pub scan_scope_id: Option<Uuid>,
    pub valid_from: DateTime<Utc>,
    pub valid_until: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

const GRANT_COLUMNS: &str = "tenant_id, id, user_id, product_key, grant_source, review_access, rescan_limit, platform_limit, post_limit, scan_scope_id, valid_from, valid_until, revoked_at, created_at";

/// Signup hook: promotion-sourced free_beta (idempotent).
pub async fn grant_free_beta_promotion_tx(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    user_id: Uuid,
) -> Result<EntitlementGrant, sqlx::Error> {
    if let Some(existing) = get_active_grant_tx(tx, tenant_id, user_id, "free_beta").await? {
        return Ok(existing);
    }
    let sql = format!(
        r#"
INSERT INTO entitlement_grants (
  tenant_id, user_id, product_key, grant_source, review_access, rescan_limit, platform_limit, post_limit
)
VALUES ($1, $2, 'free_beta', 'promotion', true, NULL, 2, 100)
RETURNING {GRANT_COLUMNS}
"#
    );
    sqlx::query_as::<_, EntitlementGrant>(&sql)
        .bind(tenant_id)
        .bind(user_id)
        .fetch_one(&mut **tx)
        .await
}

pub async fn get_active_grant(
    pool: &PgPool,
    tenant_id: Uuid,
    user_id: Uuid,
    product_key: &str,
) -> Result<Option<EntitlementGrant>, sqlx::Error> {
    let sql = format!(
        r#"
SELECT {GRANT_COLUMNS}
FROM entitlement_grants
WHERE tenant_id = $1
  AND user_id = $2
  AND product_key = $3
  AND revoked_at IS NULL
  AND valid_from <= now()
  AND (valid_until IS NULL OR valid_until > now())
ORDER BY created_at DESC
LIMIT 1
"#
    );
    sqlx::query_as::<_, EntitlementGrant>(&sql)
        .bind(tenant_id)
        .bind(user_id)
        .bind(product_key)
        .fetch_optional(pool)
        .await
}

pub async fn get_active_grant_tx(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    user_id: Uuid,
    product_key: &str,
) -> Result<Option<EntitlementGrant>, sqlx::Error> {
    let sql = format!(
        r#"
SELECT {GRANT_COLUMNS}
FROM entitlement_grants
WHERE tenant_id = $1
  AND user_id = $2
  AND product_key = $3
  AND revoked_at IS NULL
  AND valid_from <= now()
  AND (valid_until IS NULL OR valid_until > now())
ORDER BY created_at DESC
LIMIT 1
"#
    );
    sqlx::query_as::<_, EntitlementGrant>(&sql)
        .bind(tenant_id)
        .bind(user_id)
        .bind(product_key)
        .fetch_optional(&mut **tx)
        .await
}

/// Active grants for a user, paid products first. Among paid grants, the one
/// with the longest remaining validity (never-expiring first) wins, then the
/// newest grant; free_beta is the fallback when no paid grant is active.
pub async fn get_active_grants(
    pool: &PgPool,
    tenant_id: Uuid,
    user_id: Uuid,
) -> Result<Vec<EntitlementGrant>, sqlx::Error> {
    let sql = format!(
        r#"
SELECT {GRANT_COLUMNS}
FROM entitlement_grants
WHERE tenant_id = $1
  AND user_id = $2
  AND revoked_at IS NULL
  AND valid_from <= now()
  AND (valid_until IS NULL OR valid_until > now())
ORDER BY
  CASE product_key WHEN 'free_beta' THEN 1 ELSE 0 END,
  valid_until DESC NULLS FIRST,
  created_at DESC,
  id ASC
"#
    );
    sqlx::query_as::<_, EntitlementGrant>(&sql)
        .bind(tenant_id)
        .bind(user_id)
        .fetch_all(pool)
        .await
}

pub async fn get_active_grants_tx(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    user_id: Uuid,
) -> Result<Vec<EntitlementGrant>, sqlx::Error> {
    let sql = format!(
        r#"
SELECT {GRANT_COLUMNS}
FROM entitlement_grants
WHERE tenant_id = $1
  AND user_id = $2
  AND revoked_at IS NULL
  AND valid_from <= now()
  AND (valid_until IS NULL OR valid_until > now())
ORDER BY
  CASE product_key WHEN 'free_beta' THEN 1 ELSE 0 END,
  valid_until DESC NULLS FIRST,
  created_at DESC,
  id ASC
"#
    );
    sqlx::query_as::<_, EntitlementGrant>(&sql)
        .bind(tenant_id)
        .bind(user_id)
        .fetch_all(&mut **tx)
        .await
}

pub async fn count_usages(
    pool: &PgPool,
    tenant_id: Uuid,
    entitlement_id: Uuid,
    usage_kind: &str,
) -> Result<i64, sqlx::Error> {
    let n = sqlx::query_scalar!(
        r#"
SELECT count(*)::bigint AS "count!"
FROM entitlement_usages
WHERE tenant_id = $1 AND entitlement_id = $2 AND usage_kind = $3
"#,
        tenant_id,
        entitlement_id,
        usage_kind,
    )
    .fetch_one(pool)
    .await?;
    Ok(n)
}

pub async fn count_usages_tx(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    entitlement_id: Uuid,
    usage_kind: &str,
) -> Result<i64, sqlx::Error> {
    let n = sqlx::query_scalar!(
        r#"
SELECT count(*)::bigint AS "count!"
FROM entitlement_usages
WHERE tenant_id = $1 AND entitlement_id = $2 AND usage_kind = $3
"#,
        tenant_id,
        entitlement_id,
        usage_kind,
    )
    .fetch_one(&mut **tx)
    .await?;
    Ok(n)
}

pub async fn insert_usage_tx(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    entitlement_id: Uuid,
    user_id: Uuid,
    scan_id: Uuid,
    usage_kind: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        r#"
INSERT INTO entitlement_usages (tenant_id, entitlement_id, user_id, scan_id, usage_kind)
VALUES ($1, $2, $3, $4, $5)
ON CONFLICT (tenant_id, entitlement_id, scan_id, usage_kind) DO NOTHING
"#,
        tenant_id,
        entitlement_id,
        user_id,
        scan_id,
        usage_kind,
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}
