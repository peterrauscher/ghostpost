//! Shared SQL eligibility for content rows that may enter a scan.
//!
//! This mirrors `scan_text::Authorship::from_storage` (the four accepted
//! storage values) and Rust `str::trim()` (Unicode whitespace, not just
//! spaces). Keep this predicate as the single source of truth for scan and
//! coverage totals.

/// Expects a `content_items c` alias in scope. Callers add tenant/user,
/// platform, and ready-import-link predicates around it.
pub const SCAN_ELIGIBLE_CONTENT_SQL: &str = r#"
c.body IS NOT NULL
AND btrim(c.body, E'\u0009\u000A\u000B\u000C\u000D\u0020\u0085\u00A0\u1680\u2000\u2001\u2002\u2003\u2004\u2005\u2006\u2007\u2008\u2009\u200A\u2028\u2029\u202F\u205F\u3000') <> ''
AND c.authorship IN ('authored', 'owner_authored', 'amplified', 'reshared')
AND c.deletion_pending_at IS NULL
AND c.purged_at IS NULL
AND COALESCE(c.content_state, 'active') NOT IN ('deleted', 'removed')
"#;
