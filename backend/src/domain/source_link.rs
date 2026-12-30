//! Canonical live-post source links.
//!
//! Only HTTPS links on allowlisted hosts with canonical post paths are stored
//! or returned. Archive permalinks and IDs are normalized here; values read
//! back from the database pass through the same validation again so a bad
//! stored value can never become a link.

const REDDIT_PREFIX: &str = "https://www.reddit.com";
const X_PREFIX: &str = "https://x.com/i/web/status/";

fn valid_reddit_id(value: &str) -> bool {
    (1..=20).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
}

fn valid_subreddit(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

fn valid_slug_segment(value: &str) -> bool {
    if value.is_empty() || value == "." || value == ".." || value.len() > 128 {
        return false;
    }
    let lower = value.to_ascii_lowercase();
    !lower.contains("%2f") && !lower.contains("%5c")
}

struct RedditPath<'a> {
    subreddit: &'a str,
    post_id: &'a str,
    comment_id: Option<&'a str>,
}

/// Parses the path of an archive permalink or canonical Reddit URL. Title
/// slugs are decorative and may be Unicode or percent-encoded; they are
/// checked for safe segment shape and dropped from the canonical link.
fn parse_reddit_path(path: &str) -> Option<RedditPath<'_>> {
    if path.len() > 512
        || path
            .bytes()
            .any(|byte| byte.is_ascii_control() || matches!(byte, b' ' | b'?' | b'#' | b'\\'))
    {
        return None;
    }
    let trimmed = path.strip_suffix('/').unwrap_or(path);
    if !trimmed.starts_with("/r/") || trimmed.contains("//") {
        return None;
    }
    let segments: Vec<&str> = trimmed[1..].split('/').collect();
    if !(4..=6).contains(&segments.len()) {
        return None;
    }
    if segments[0] != "r" || segments[2] != "comments" {
        return None;
    }
    let subreddit = segments[1];
    let post_id = segments[3];
    if !valid_subreddit(subreddit) || !valid_reddit_id(post_id) {
        return None;
    }
    let comment_id = match segments.len() {
        4 => None,
        5 => {
            if !valid_slug_segment(segments[4]) {
                return None;
            }
            None
        }
        6 => {
            if !valid_slug_segment(segments[4]) {
                return None;
            }
            let comment_id = segments[5];
            if !valid_reddit_id(comment_id) {
                return None;
            }
            Some(comment_id)
        }
        _ => return None,
    };
    Some(RedditPath {
        subreddit,
        post_id,
        comment_id,
    })
}

fn canonical_reddit_path(parsed: &RedditPath<'_>) -> String {
    let mut link = format!(
        "{REDDIT_PREFIX}/r/{}/comments/{}/",
        parsed.subreddit, parsed.post_id
    );
    if let Some(comment_id) = parsed.comment_id {
        link.push_str("comment/");
        link.push_str(comment_id);
        link.push('/');
    }
    link
}

/// Canonical Reddit URL from an archive permalink, or `None` when the
/// permalink is malformed or does not identify the expected record.
pub fn reddit_source_url(permalink: &str, expected_id: &str, is_comment: bool) -> Option<String> {
    let trimmed = permalink.trim();
    let path = trimmed.strip_prefix(REDDIT_PREFIX).unwrap_or(trimmed);
    let parsed = parse_reddit_path(path)?;
    if is_comment {
        if parsed.comment_id != Some(expected_id) {
            return None;
        }
    } else if parsed.comment_id.is_some() || parsed.post_id != expected_id {
        return None;
    }
    Some(canonical_reddit_path(&parsed))
}

fn validate_reddit_url(url: &str) -> Option<String> {
    let path = url.strip_prefix(REDDIT_PREFIX)?;
    let parsed = parse_reddit_path(path)?;
    let canonical = canonical_reddit_path(&parsed);
    (canonical == url).then_some(canonical)
}

/// Canonical X URL from a numeric tweet id. X exports include the tweet id
/// instead of a permalink, so `/i/web/status/<id>` is the canonical target.
pub fn x_source_url_from_id(id: &str) -> Option<String> {
    ((1..=20).contains(&id.len()) && id.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| format!("{X_PREFIX}{id}"))
}

fn validate_x_url(url: &str) -> Option<String> {
    let id = url.strip_prefix(X_PREFIX)?;
    let canonical = x_source_url_from_id(id)?;
    (canonical == url).then_some(canonical)
}

/// Strictly validate a stored or parsed source link for `platform`.
///
/// For X only, a missing link can be derived from the numeric source revision
/// id (which also covers rows created before source links existed). An
/// invalid stored value is rejected rather than replaced.
pub fn canonical_source_url(
    platform: &str,
    stored: Option<&str>,
    source_revision_id: Option<&str>,
) -> Option<String> {
    match platform {
        "x" => match stored {
            Some(url) => validate_x_url(url),
            None => source_revision_id.and_then(x_source_url_from_id),
        },
        "reddit" => stored.and_then(validate_reddit_url),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x_links_require_a_canonical_numeric_status_url() {
        assert_eq!(
            x_source_url_from_id("1234567890123456789").as_deref(),
            Some("https://x.com/i/web/status/1234567890123456789")
        );
        assert_eq!(
            validate_x_url("https://x.com/i/web/status/1234567890123456789").as_deref(),
            Some("https://x.com/i/web/status/1234567890123456789")
        );
        for bad in ["", "123456789012345678901", "123abc", " 123", "١٢٣"] {
            assert_eq!(x_source_url_from_id(bad), None, "id {bad:?}");
        }
        for bad in [
            "http://x.com/i/web/status/123",
            "https://x.com/i/web/status/123/",
            "https://x.com/i/web/status/123?ref=1",
            "https://x.com/i/web/status/123#frag",
            "https://x.com@evil.example/i/web/status/123",
            "https://twitter.com/i/web/status/123",
            "https://x.com/i/web/status/１２３",
            "javascript:alert(1)",
        ] {
            assert_eq!(validate_x_url(bad), None, "url {bad:?}");
        }
    }

    #[test]
    fn reddit_links_canonicalize_archive_permalinks_and_drop_title_slugs() {
        assert_eq!(
            reddit_source_url("/r/synthetic/comments/p1/hello_world/", "p1", false).as_deref(),
            Some("https://www.reddit.com/r/synthetic/comments/p1/")
        );
        assert_eq!(
            reddit_source_url("/r/synthetic/comments/p1/hello_world/c2/", "c2", true).as_deref(),
            Some("https://www.reddit.com/r/synthetic/comments/p1/comment/c2/")
        );
        assert_eq!(
            reddit_source_url(
                "https://www.reddit.com/r/u_some-name/comments/p1/%E4%BD%A0%E5%A5%BD/",
                "p1",
                false
            )
            .as_deref(),
            Some("https://www.reddit.com/r/u_some-name/comments/p1/")
        );
        assert_eq!(
            reddit_source_url("/r/s/comments/p1", "p1", false).as_deref(),
            Some("https://www.reddit.com/r/s/comments/p1/")
        );
        assert_eq!(
            reddit_source_url(
                "https://www.reddit.com/r/s/comments/p1/comment/c2/",
                "c2",
                true
            )
            .as_deref(),
            Some("https://www.reddit.com/r/s/comments/p1/comment/c2/")
        );
        assert_eq!(
            validate_reddit_url("https://www.reddit.com/r/synthetic/comments/p1/").as_deref(),
            Some("https://www.reddit.com/r/synthetic/comments/p1/")
        );
        assert_eq!(
            validate_reddit_url("https://www.reddit.com/r/synthetic/comments/p1/comment/c2/")
                .as_deref(),
            Some("https://www.reddit.com/r/synthetic/comments/p1/comment/c2/")
        );
        // Slugged URLs are normalized on import but not canonical API output.
        assert_eq!(
            validate_reddit_url("https://www.reddit.com/r/synthetic/comments/p1/title/"),
            None
        );
        assert_eq!(
            reddit_source_url("/r/s/comments/p1/hello", "wrong", false),
            None
        );
        assert_eq!(
            reddit_source_url("/r/s/comments/p1/hello/c2", "c1", true),
            None
        );
        assert_eq!(
            reddit_source_url("/r/s/comments/p1/hello/c2", "p1", false),
            None
        );
        for bad in [
            "/r/s/comments/p1/hello?x=1",
            "/r/s/comments/p1/hello#frag",
            "/r/s/comments/p1/../evil",
            "/r/s/comments/p1/hello//c2",
            "/r//comments/p1/hello",
            "/u/s/comments/p1/hello",
            "/r/s/comments/p1/hello%2f..%2f",
            "https://evil.example/r/s/comments/p1/hello",
            "https://www.reddit.com.evil.example/r/s/comments/p1/hello",
            "http://www.reddit.com/r/s/comments/p1/hello",
            "https://www.reddit.com/r/s/comments/p1/hello?utm=1",
            "https://www.reddit.com/r/s/comments/p1/hello//",
            "https://www.reddit.com/r/s/comments/P1/hello/",
            "javascript:alert(1)",
        ] {
            let url = validate_reddit_url(bad);
            let permalink = reddit_source_url(bad, "p1", false);
            assert_eq!(url, None, "url {bad:?}");
            assert_eq!(permalink, None, "permalink {bad:?}");
        }
    }

    #[test]
    fn canonical_source_url_rejects_invalid_stored_values_and_backfills_x() {
        assert_eq!(
            canonical_source_url("x", Some("https://x.com/i/web/status/42"), Some("42")).as_deref(),
            Some("https://x.com/i/web/status/42")
        );
        assert_eq!(
            canonical_source_url("x", None, Some("42")).as_deref(),
            Some("https://x.com/i/web/status/42")
        );
        assert_eq!(
            canonical_source_url("x", Some("javascript:alert(1)"), Some("42")),
            None
        );
        assert_eq!(
            canonical_source_url("reddit", Some("https://evil.example/x"), None),
            None
        );
        assert_eq!(canonical_source_url("reddit", None, Some("p1")), None);
        assert_eq!(
            canonical_source_url("facebook", Some("https://x.com/i/web/status/42"), None),
            None
        );
    }
}
