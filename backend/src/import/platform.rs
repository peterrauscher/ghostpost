//! One seam for platform-specific archive behavior: allowlisting, archive
//! presence/mismatch detection, format family, coverage gaps, duplicate staging
//! semantics and selected-entry ordering. Callers dispatch through
//! `ArchivePlatform` instead of repeating Reddit/X branches.

use super::archive::SelectedEntry;
use super::meta::MetaFileKind;
use super::{meta, ArchivePlatform, FormatConfidence, FormatFamily, ImportError, ImportErrorCode};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct EntryPlatforms {
    pub reddit: bool,
    pub x: bool,
    pub instagram: bool,
    pub facebook: bool,
    pub instagram_html: bool,
    pub facebook_html: bool,
}

impl EntryPlatforms {
    pub fn merge(&mut self, other: Self) {
        self.reddit |= other.reddit;
        self.x |= other.x;
        self.instagram |= other.instagram;
        self.facebook |= other.facebook;
        self.instagram_html |= other.instagram_html;
        self.facebook_html |= other.facebook_html;
    }

    pub fn has_json(self, platform: ArchivePlatform) -> bool {
        match platform {
            ArchivePlatform::Reddit => self.reddit,
            ArchivePlatform::X => self.x,
            ArchivePlatform::Instagram => self.instagram,
            ArchivePlatform::Facebook => self.facebook,
        }
    }

    pub fn any_json(self) -> bool {
        self.reddit || self.x || self.instagram || self.facebook
    }
}

fn valid_numbered(name: &str, prefix: &str, suffix: &str) -> bool {
    name.strip_prefix(prefix)
        .and_then(|value| value.strip_suffix(suffix))
        .is_some_and(|value| {
            !value.is_empty() && value.len() <= 4 && value.bytes().all(|byte| byte.is_ascii_digit())
        })
}

fn valid_classic_month(name: &str) -> bool {
    let Some(stem) = name
        .strip_prefix("data/tweets/")
        .and_then(|value| value.strip_suffix(".js"))
    else {
        return false;
    };
    let bytes = stem.as_bytes();
    bytes.len() == 7
        && bytes[0..4].iter().all(u8::is_ascii_digit)
        && bytes[4] == b'_'
        && bytes[5..7].iter().all(u8::is_ascii_digit)
        && matches!(
            &stem[5..7],
            "01" | "02" | "03" | "04" | "05" | "06" | "07" | "08" | "09" | "10" | "11" | "12"
        )
}

fn reddit_allowed(name: &str) -> bool {
    matches!(
        name,
        "posts.csv" | "comments.csv" | "statistics.csv" | "checkfile.csv"
    )
}

fn x_allowed(name: &str) -> bool {
    matches!(
        name,
        "data/manifest.js"
            | "data/tweets.js"
            | "data/tweet.js"
            | "data/note-tweet.js"
            | "data/deleted-tweets.js"
    ) || valid_numbered(name, "data/tweets-part", ".js")
        || valid_numbered(name, "data/tweet-part", ".js")
        || valid_classic_month(name)
}

/// Classifies a ZIP entry name for platform presence detection and selection.
pub fn classify(name: &str) -> EntryPlatforms {
    let mut found = EntryPlatforms::default();
    if reddit_allowed(name) {
        found.reddit = true;
    }
    if x_allowed(name) {
        found.x = true;
    }
    if let Some(meta_match) = meta::classify_file(name) {
        match meta_match.kind.platform() {
            ArchivePlatform::Instagram => found.instagram = true,
            ArchivePlatform::Facebook => found.facebook = true,
            _ => {}
        }
    }
    let html = meta::html_presence(name);
    found.instagram_html = html.instagram;
    found.facebook_html = html.facebook;
    found
}

pub fn allowed(platform: ArchivePlatform, name: &str) -> bool {
    match platform {
        ArchivePlatform::Reddit => reddit_allowed(name),
        ArchivePlatform::X => x_allowed(name),
        ArchivePlatform::Instagram | ArchivePlatform::Facebook => meta::allowed(platform, name),
    }
}

/// Rejects archives whose declared platform is absent or mixed with another
/// platform. Combined Instagram/Facebook ZIPs are accepted for either declared
/// platform; the caller reads only the declared platform's allowlisted files.
pub fn validate_presence(
    declared: ArchivePlatform,
    presence: EntryPlatforms,
) -> Result<(), ImportError> {
    if presence.reddit && presence.x {
        return Err(ImportErrorCode::AmbiguousArchive.into());
    }
    let declared_present = presence.has_json(declared);
    match declared {
        ArchivePlatform::Reddit | ArchivePlatform::X => {
            if presence.instagram || presence.facebook {
                return Err(if declared_present {
                    ImportErrorCode::AmbiguousArchive
                } else {
                    ImportErrorCode::PlatformMismatch
                }
                .into());
            }
            let other = match declared {
                ArchivePlatform::Reddit => presence.x,
                ArchivePlatform::X => presence.reddit,
                _ => false,
            };
            if !declared_present && other {
                return Err(ImportErrorCode::PlatformMismatch.into());
            }
            Ok(())
        }
        ArchivePlatform::Instagram | ArchivePlatform::Facebook => {
            if declared_present {
                if presence.reddit || presence.x {
                    return Err(ImportErrorCode::AmbiguousArchive.into());
                }
                return Ok(());
            }
            let (declared_html, other_meta, other_html) = match declared {
                ArchivePlatform::Instagram => (
                    presence.instagram_html,
                    presence.facebook,
                    presence.facebook_html,
                ),
                ArchivePlatform::Facebook => (
                    presence.facebook_html,
                    presence.instagram,
                    presence.instagram_html,
                ),
                _ => (false, false, false),
            };
            if declared_html {
                return Err(ImportErrorCode::HtmlExport.into());
            }
            if other_meta || other_html || presence.reddit || presence.x {
                return Err(ImportErrorCode::PlatformMismatch.into());
            }
            Ok(())
        }
    }
}

pub fn format_family(
    platform: ArchivePlatform,
    names: &[&str],
) -> (FormatFamily, FormatConfidence) {
    match platform {
        ArchivePlatform::Reddit => (
            FormatFamily::RedditGdprCsv,
            if names.contains(&"posts.csv") {
                FormatConfidence::Provisional
            } else {
                FormatConfidence::Confirmed
            },
        ),
        ArchivePlatform::X => (
            if names.iter().any(|name| name.starts_with("data/tweets/")) {
                FormatFamily::XClassic
            } else {
                FormatFamily::XGdpr
            },
            if names.contains(&"data/manifest.js") {
                FormatConfidence::Confirmed
            } else {
                FormatConfidence::Compatible
            },
        ),
        ArchivePlatform::Instagram => (
            FormatFamily::InstagramJson,
            if names
                .iter()
                .any(|name| meta::is_current_layout(ArchivePlatform::Instagram, name))
            {
                FormatConfidence::Confirmed
            } else {
                FormatConfidence::Compatible
            },
        ),
        ArchivePlatform::Facebook => (
            FormatFamily::FacebookJson,
            if names
                .iter()
                .any(|name| meta::is_current_layout(ArchivePlatform::Facebook, name))
            {
                FormatConfidence::Confirmed
            } else {
                FormatConfidence::Compatible
            },
        ),
    }
}

fn is_x_tweets_source(name: &str) -> bool {
    matches!(name, "data/tweets.js" | "data/tweet.js")
        || name.starts_with("data/tweets-part")
        || name.starts_with("data/tweet-part")
        || name.starts_with("data/tweets/")
}

fn has_meta_kind(names: &[&str], kind: MetaFileKind) -> bool {
    names
        .iter()
        .any(|name| meta::classify_file(name).is_some_and(|found| found.kind == kind))
}

pub fn coverage_gaps(platform: ArchivePlatform, names: &[&str]) -> Vec<&'static str> {
    let mut gaps = Vec::new();
    match platform {
        ArchivePlatform::Reddit => {
            if !names.contains(&"posts.csv") {
                gaps.push("reddit_posts_missing");
            }
            if !names.contains(&"comments.csv") {
                gaps.push("reddit_comments_missing");
            }
        }
        ArchivePlatform::X => {
            if !names.iter().any(|name| is_x_tweets_source(name)) {
                gaps.push("x_tweets_missing");
            }
            if !names.contains(&"data/note-tweet.js") {
                gaps.push("x_notes_missing");
            }
            if !names.contains(&"data/deleted-tweets.js") {
                gaps.push("x_deleted_tweets_missing");
            }
        }
        ArchivePlatform::Instagram => {
            if !has_meta_kind(names, MetaFileKind::InstagramPosts) {
                gaps.push("instagram_posts_missing");
            }
            if !has_meta_kind(names, MetaFileKind::InstagramArchivedPosts) {
                gaps.push("instagram_archived_posts_missing");
            }
            if !has_meta_kind(names, MetaFileKind::InstagramStories) {
                gaps.push("instagram_stories_missing");
            }
            if !has_meta_kind(names, MetaFileKind::InstagramReels) {
                gaps.push("instagram_reels_missing");
            }
            if !has_meta_kind(names, MetaFileKind::InstagramComments) {
                gaps.push("instagram_comments_missing");
            }
        }
        ArchivePlatform::Facebook => {
            if !has_meta_kind(names, MetaFileKind::FacebookPosts) {
                gaps.push("facebook_posts_missing");
            }
            if !has_meta_kind(names, MetaFileKind::FacebookComments) {
                gaps.push("facebook_comments_missing");
            }
            if !has_meta_kind(names, MetaFileKind::FacebookGroupPosts)
                && !has_meta_kind(names, MetaFileKind::FacebookGroupComments)
            {
                gaps.push("facebook_groups_missing");
            }
        }
    }
    gaps
}

/// Meta records are keyed by content-derived IDs, so the same item may be
/// encountered twice in one archive (for example a reel in both `reels.json`
/// and `posts.json`). The last identical record replaces the first; Reddit
/// keeps its conflicting-duplicate rejection.
pub fn replace_duplicates(platform: ArchivePlatform) -> bool {
    platform.is_meta()
}

fn part_number(name: &str) -> Option<u32> {
    ["data/tweets-part", "data/tweet-part"]
        .into_iter()
        .find_map(|prefix| {
            let value = name.strip_prefix(prefix)?.strip_suffix(".js")?;
            (!value.is_empty() && value.len() <= 4 && value.bytes().all(|b| b.is_ascii_digit()))
                .then(|| value.parse().ok())
                .flatten()
        })
}

pub fn order_selected(
    platform: ArchivePlatform,
    selected: &mut [SelectedEntry],
) -> Result<(), ImportError> {
    match platform {
        ArchivePlatform::X => {
            let mut parts: Vec<u32> = selected
                .iter()
                .filter_map(|entry| part_number(&entry.name))
                .collect();
            if parts.len() > 1 {
                parts.sort_unstable();
                if parts.iter().copied().ne(0..parts.len() as u32) {
                    return Err(ImportErrorCode::UnsupportedFormatVersion.into());
                }
                selected.sort_by_key(|entry| part_number(&entry.name).unwrap_or(u32::MAX));
            } else if !selected
                .iter()
                .any(|entry| part_number(&entry.name).is_some())
            {
                selected.sort_by(|left, right| left.name.cmp(&right.name));
            }
        }
        ArchivePlatform::Reddit => {
            selected.sort_by(|left, right| left.name.cmp(&right.name));
        }
        ArchivePlatform::Instagram | ArchivePlatform::Facebook => {
            selected.sort_by(|left, right| {
                meta::order_key(&left.name).cmp(&meta::order_key(&right.name))
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_marks_combined_meta_and_ignores_direct_messages() {
        let instagram = classify("export-root/your_instagram_activity/media/posts_1.json");
        assert!(instagram.instagram);
        assert!(!instagram.facebook);
        let facebook = classify("export-root/your_facebook_activity/posts/your_posts_1.json");
        assert!(facebook.facebook);
        assert!(!facebook.instagram);
        let dm = classify("your_instagram_activity/messages/inbox/thread/message_1.json");
        assert!(!dm.any_json());
        let html = classify("your_instagram_activity/content/posts_1.html");
        assert!(html.instagram_html);
        assert!(!html.instagram);
    }

    #[test]
    fn combined_meta_is_accepted_for_either_declared_platform_but_cross_family_is_not() {
        let combined = EntryPlatforms {
            instagram: true,
            facebook: true,
            ..EntryPlatforms::default()
        };
        assert!(validate_presence(ArchivePlatform::Instagram, combined).is_ok());
        assert!(validate_presence(ArchivePlatform::Facebook, combined).is_ok());
        assert_eq!(
            validate_presence(ArchivePlatform::X, combined)
                .expect_err("cross-family")
                .code,
            "platform_mismatch"
        );

        let instagram_only = EntryPlatforms {
            instagram: true,
            ..EntryPlatforms::default()
        };
        assert_eq!(
            validate_presence(ArchivePlatform::Facebook, instagram_only)
                .expect_err("wrong platform")
                .code,
            "platform_mismatch"
        );
        let html_only = EntryPlatforms {
            instagram_html: true,
            ..EntryPlatforms::default()
        };
        assert_eq!(
            validate_presence(ArchivePlatform::Instagram, html_only)
                .expect_err("html export")
                .code,
            "html_export"
        );
    }
}
