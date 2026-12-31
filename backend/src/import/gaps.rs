//! Known export gaps, derived only from which allowlisted content files were
//! actually present in the archive. Never inferred from date holes or record
//! counts.

use super::ArchivePlatform;

/// Small finite vocabulary stored in `archive_imports.coverage_gaps`.
pub const GAP_CODES: &[&str] = &[
    "reddit_posts_missing",
    "reddit_comments_missing",
    "x_tweets_missing",
    "x_notes_missing",
    "x_deleted_tweets_missing",
];

fn is_x_tweets_source(name: &str) -> bool {
    matches!(name, "data/tweets.js" | "data/tweet.js")
        || name.starts_with("data/tweets-part")
        || name.starts_with("data/tweet-part")
        || name.starts_with("data/tweets/")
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
    }
    gaps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gaps_follow_actual_content_files_only() {
        assert_eq!(
            coverage_gaps(ArchivePlatform::Reddit, &["comments.csv", "statistics.csv"]),
            vec!["reddit_posts_missing"]
        );
        assert_eq!(
            coverage_gaps(ArchivePlatform::Reddit, &["posts.csv", "checkfile.csv"]),
            vec!["reddit_comments_missing"]
        );
        assert!(coverage_gaps(
            ArchivePlatform::Reddit,
            &["comments.csv", "posts.csv", "statistics.csv"]
        )
        .is_empty());

        assert_eq!(
            coverage_gaps(ArchivePlatform::X, &["data/tweets.js"]),
            vec!["x_notes_missing", "x_deleted_tweets_missing"]
        );
        assert_eq!(
            coverage_gaps(ArchivePlatform::X, &["data/tweets-part0.js"]),
            vec!["x_notes_missing", "x_deleted_tweets_missing"]
        );
        assert_eq!(
            coverage_gaps(ArchivePlatform::X, &["data/tweets/2026_07.js"]),
            vec!["x_notes_missing", "x_deleted_tweets_missing"]
        );
        assert_eq!(
            coverage_gaps(
                ArchivePlatform::X,
                &[
                    "data/manifest.js",
                    "data/tweets.js",
                    "data/note-tweet.js",
                    "data/deleted-tweets.js",
                ]
            ),
            Vec::<&str>::new()
        );
        assert_eq!(
            coverage_gaps(ArchivePlatform::X, &["data/note-tweet.js"]),
            vec!["x_tweets_missing", "x_deleted_tweets_missing"]
        );
    }
}
