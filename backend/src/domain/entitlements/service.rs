//! Server-truth free_beta entitlement policy (no public grant HTTP).
use crate::repository::entitlements::{self, EntitlementGrant};
use chrono::{DateTime, Utc};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

pub const FREE_BETA_PLATFORM_LIMIT: i32 = 2;
pub const FREE_BETA_POST_LIMIT: i32 = 100;
pub const FREE_BETA_PRODUCT: &str = "free_beta";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntitlementPolicy {
    FreeBeta,
}

impl EntitlementPolicy {
    pub fn from_env() -> Self {
        match std::env::var("ENTITLEMENT_POLICY")
            .unwrap_or_else(|_| "free_beta".into())
            .to_ascii_lowercase()
            .as_str()
        {
            "free_beta" | "" => Self::FreeBeta,
            other => {
                tracing::warn!(policy = %other, "unknown ENTITLEMENT_POLICY; defaulting to free_beta");
                Self::FreeBeta
            }
        }
    }

    pub fn product_key(self) -> &'static str {
        match self {
            Self::FreeBeta => FREE_BETA_PRODUCT,
        }
    }
}

#[derive(Debug, Clone)]
pub struct EffectiveEntitlement {
    pub grant_id: Uuid,
    pub product_id: String,
    pub status: String,
    pub valid_from: DateTime<Utc>,
    pub expires_at: Option<DateTime<Utc>>,
    pub review_access: bool,
    /// `None` means unlimited rescans (free_beta).
    pub rescans_remaining: Option<i32>,
    /// `None` means unlimited platforms (paid grants).
    pub platform_limit: Option<i32>,
    /// `None` means unlimited posts (paid grants).
    pub post_limit: Option<i32>,
    pub scan_scope_id: Option<Uuid>,
}

pub struct EntitlementService;

impl EntitlementService {
    pub fn policy() -> EntitlementPolicy {
        EntitlementPolicy::from_env()
    }

    /// Insert free_beta grant inside the signup transaction (promotion source).
    pub async fn seed_free_beta_tx(
        tx: &mut Transaction<'_, Postgres>,
        tenant_id: Uuid,
        user_id: Uuid,
    ) -> Result<EntitlementGrant, sqlx::Error> {
        entitlements::grant_free_beta_promotion_tx(tx, tenant_id, user_id).await
    }

    pub async fn resolve(
        pool: &PgPool,
        tenant_id: Uuid,
        user_id: Uuid,
    ) -> Result<Option<EffectiveEntitlement>, sqlx::Error> {
        let grants = entitlements::get_active_grants(pool, tenant_id, user_id).await?;
        let mut fallback = None;
        for grant in grants {
            let effective = Self::to_effective(pool, &grant).await?;
            if effective.review_access && effective.rescans_remaining != Some(0) {
                return Ok(Some(effective));
            }
            if fallback.is_none() {
                fallback = Some(effective);
            }
        }
        Ok(fallback)
    }

    pub async fn resolve_tx(
        tx: &mut Transaction<'_, Postgres>,
        tenant_id: Uuid,
        user_id: Uuid,
    ) -> Result<Option<EffectiveEntitlement>, sqlx::Error> {
        let grants = entitlements::get_active_grants_tx(tx, tenant_id, user_id).await?;
        let mut fallback = None;
        for grant in grants {
            let effective = Self::to_effective_tx(tx, &grant).await?;
            if effective.review_access && effective.rescans_remaining != Some(0) {
                return Ok(Some(effective));
            }
            if fallback.is_none() {
                fallback = Some(effective);
            }
        }
        Ok(fallback)
    }

    pub async fn require_review_access(
        pool: &PgPool,
        tenant_id: Uuid,
        user_id: Uuid,
    ) -> Result<EffectiveEntitlement, EntitlementDeny> {
        match Self::resolve(pool, tenant_id, user_id).await {
            Ok(Some(e)) if e.review_access => Ok(e),
            Ok(Some(_)) | Ok(None) => Err(EntitlementDeny::Required),
            Err(err) => Err(EntitlementDeny::Db(err)),
        }
    }

    /// free_beta: unlimited — always Ok and does not insert usage.
    /// Counted SKUs (future): decrement via entitlement_usages.
    pub async fn consume_rescan(
        tx: &mut Transaction<'_, Postgres>,
        entitlement: &EffectiveEntitlement,
        tenant_id: Uuid,
        user_id: Uuid,
        scan_id: Uuid,
    ) -> Result<(), EntitlementDeny> {
        match entitlement.rescans_remaining {
            None => Ok(()), // unlimited free_beta
            Some(0) => Err(EntitlementDeny::Required),
            Some(_) => {
                entitlements::insert_usage_tx(
                    tx,
                    tenant_id,
                    entitlement.grant_id,
                    user_id,
                    scan_id,
                    "rescan",
                )
                .await
                .map_err(EntitlementDeny::Db)?;
                Ok(())
            }
        }
    }

    async fn to_effective(
        pool: &PgPool,
        grant: &EntitlementGrant,
    ) -> Result<EffectiveEntitlement, sqlx::Error> {
        let used = if grant.rescan_limit.is_some() {
            entitlements::count_usages(pool, grant.tenant_id, grant.id, "rescan").await?
        } else {
            0
        };
        Ok(map_effective(grant, used))
    }

    async fn to_effective_tx(
        tx: &mut Transaction<'_, Postgres>,
        grant: &EntitlementGrant,
    ) -> Result<EffectiveEntitlement, sqlx::Error> {
        let used = if grant.rescan_limit.is_some() {
            entitlements::count_usages_tx(tx, grant.tenant_id, grant.id, "rescan").await?
        } else {
            0
        };
        Ok(map_effective(grant, used))
    }
}

fn map_effective(grant: &EntitlementGrant, used: i64) -> EffectiveEntitlement {
    let is_free_beta = grant.product_key == FREE_BETA_PRODUCT;
    // NULL means unlimited for paid grants. free_beta must never become
    // unlimited through a NULL, including rows created by an older binary.
    let platform_limit = if is_free_beta {
        Some(
            grant
                .platform_limit
                .unwrap_or(FREE_BETA_PLATFORM_LIMIT)
                .max(1),
        )
    } else {
        None
    };
    let post_limit = if is_free_beta {
        Some(grant.post_limit.unwrap_or(FREE_BETA_POST_LIMIT).max(1))
    } else {
        None
    };
    let rescans_remaining = grant
        .rescan_limit
        .map(|lim| (lim as i64 - used).max(0) as i32);
    let active =
        grant.revoked_at.is_none() && grant.valid_until.map(|u| u > Utc::now()).unwrap_or(true);
    EffectiveEntitlement {
        grant_id: grant.id,
        product_id: grant.product_key.clone(),
        status: if active {
            "active".into()
        } else {
            "inactive".into()
        },
        valid_from: grant.valid_from,
        expires_at: grant.valid_until,
        review_access: grant.review_access && active,
        rescans_remaining,
        platform_limit,
        post_limit,
        scan_scope_id: grant.scan_scope_id,
    }
}

#[derive(Debug)]
pub enum EntitlementDeny {
    Required,
    Db(sqlx::Error),
}
