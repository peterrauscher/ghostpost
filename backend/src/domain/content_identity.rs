//! Keyed identities for content deleted from Ghostpost.
//!
//! A local deletion must survive later archive re-imports without keeping the
//! raw platform ID or any text. The only durable record is an HMAC of the
//! tenant, platform and source logical ID, using the existing archive key ring
//! (`ARCHIVE_FINGERPRINT_KEYS`) and recording the key version that produced it.
//! Lookup tries every configured key version so rotation does not forget
//! earlier identifiers.

use crate::error::{AppError, AppResult};
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use sqlx::PgConnection;
use uuid::Uuid;

type HmacSha256 = Hmac<Sha256>;

const DELETED_DOMAIN: &[u8] = b"ghostpost.deleted-content.v1\0";
const LOCK_DOMAIN: &[u8] = b"ghostpost.deleted-content.lock.v1\0";

#[derive(Debug, Clone)]
pub struct ArchiveKey {
    pub version: i16,
    pub secret: [u8; 32],
}

fn worker(message: impl Into<String>) -> AppError {
    AppError::Worker(message.into())
}

/// Parses `ARCHIVE_FINGERPRINT_KEYS` in its existing order; the last key is
/// current for new fingerprints and identifiers.
pub fn archive_keys() -> AppResult<Vec<ArchiveKey>> {
    let raw = std::env::var("ARCHIVE_FINGERPRINT_KEYS")
        .map_err(|_| worker("ARCHIVE_FINGERPRINT_KEYS is required"))?;
    let values: serde_json::Value =
        serde_json::from_str(&raw).map_err(|_| worker("invalid ARCHIVE_FINGERPRINT_KEYS"))?;
    let entries = values
        .as_array()
        .ok_or_else(|| worker("invalid ARCHIVE_FINGERPRINT_KEYS"))?;
    if entries.is_empty() {
        return Err(worker("ARCHIVE_FINGERPRINT_KEYS is empty"));
    }
    let mut keys = Vec::with_capacity(entries.len());
    for entry in entries {
        let version = entry
            .get("version")
            .and_then(|value| value.as_i64())
            .and_then(|value| i16::try_from(value).ok())
            .ok_or_else(|| worker("invalid fingerprint key version"))?;
        let encoded = entry
            .get("secret")
            .and_then(|value| value.as_str())
            .ok_or_else(|| worker("invalid fingerprint key secret"))?;
        use base64::Engine;
        let secret = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .map_err(|_| worker("invalid fingerprint key secret"))?;
        if secret.len() != 32 {
            return Err(worker("fingerprint key must be 32 bytes"));
        }
        let mut key = [0u8; 32];
        key.copy_from_slice(&secret);
        keys.push(ArchiveKey {
            version,
            secret: key,
        });
    }
    Ok(keys)
}

pub fn current_archive_key() -> AppResult<ArchiveKey> {
    archive_keys()?
        .pop()
        .ok_or_else(|| worker("ARCHIVE_FINGERPRINT_KEYS is empty"))
}

/// Tenant-scoped, domain-separated HMAC of platform + source logical ID.
pub fn deleted_content_identifier(
    key: &ArchiveKey,
    tenant_id: Uuid,
    platform: &str,
    source_logical_id: &str,
) -> [u8; 32] {
    let mut mac = HmacSha256::new_from_slice(&key.secret).expect("32-byte HMAC key");
    mac.update(DELETED_DOMAIN);
    mac.update(tenant_id.as_bytes());
    mac.update(b"\0");
    mac.update(platform.as_bytes());
    mac.update(b"\0");
    mac.update(source_logical_id.as_bytes());
    mac.finalize().into_bytes().into()
}

/// Unkeyed lock identity for serializing purge and import commit for one
/// account's content. It is never stored.
pub fn content_lock_key(tenant_id: Uuid) -> i64 {
    let mut hasher = Sha256::new();
    hasher.update(LOCK_DOMAIN);
    hasher.update(tenant_id.as_bytes());
    let digest = hasher.finalize();
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&digest[..8]);
    i64::from_be_bytes(bytes)
}

pub async fn lock_tenant_content(
    conn: &mut PgConnection,
    tenant_id: Uuid,
) -> Result<(), sqlx::Error> {
    let lock = content_lock_key(tenant_id);
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(lock)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// Records the current-key identifier; earlier key versions remain valid for
/// lookup while configured.
pub async fn remember_deleted_content(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    user_id: Uuid,
    platform: &str,
    source_logical_id: &str,
    keys: &[ArchiveKey],
) -> Result<(), sqlx::Error> {
    let key = keys
        .last()
        .ok_or_else(|| sqlx::Error::Protocol("ARCHIVE_FINGERPRINT_KEYS required".into()))?;
    let identifier = deleted_content_identifier(key, tenant_id, platform, source_logical_id);
    sqlx::query(
        "INSERT INTO deleted_content_keys(tenant_id, user_id, platform, key_version, identifier) \
         VALUES ($1, $2, $3, $4, $5) \
         ON CONFLICT (tenant_id, platform, identifier) DO NOTHING",
    )
    .bind(tenant_id)
    .bind(user_id)
    .bind(platform)
    .bind(key.version)
    .bind(identifier.as_slice())
    .execute(&mut *conn)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(version: i16, fill: u8) -> ArchiveKey {
        ArchiveKey {
            version,
            secret: [fill; 32],
        }
    }

    #[test]
    fn identifiers_are_tenant_platform_and_id_scoped() {
        let tenant = Uuid::from_u128(1);
        let other = Uuid::from_u128(2);
        let key_one = key(1, 7);
        let base = deleted_content_identifier(&key_one, tenant, "x", "123");
        assert_eq!(
            base,
            deleted_content_identifier(&key_one, tenant, "x", "123")
        );
        assert_ne!(
            base,
            deleted_content_identifier(&key_one, other, "x", "123")
        );
        assert_ne!(
            base,
            deleted_content_identifier(&key_one, tenant, "reddit", "123")
        );
        assert_ne!(
            base,
            deleted_content_identifier(&key_one, tenant, "x", "124")
        );
        assert_ne!(
            base,
            deleted_content_identifier(&key(2, 8), tenant, "x", "123")
        );
    }

    #[test]
    fn lock_key_is_stable_and_tenant_scoped() {
        let tenant = Uuid::from_u128(1);
        assert_eq!(content_lock_key(tenant), content_lock_key(tenant));
        assert_ne!(
            content_lock_key(tenant),
            content_lock_key(Uuid::from_u128(2))
        );
    }
}
