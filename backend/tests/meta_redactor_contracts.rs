//! Black-box compatibility between the standalone Meta redaction tool and the
//! real Meta parser. This deliberately invokes the tool as a binary: the
//! backend crate has no dependency on the tool.

use chrono::{DateTime, Utc};
use ghostpost_backend::import::archive::SafeArchive;
use ghostpost_backend::import::meta;
use ghostpost_backend::import::{
    ArchivePlatform, FormatFamily, ImportError, NormalizedArchiveRecord,
};
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use uuid::Uuid;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

fn repository_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("backend has a repository root")
        .to_path_buf()
}

fn redactor_binary() -> PathBuf {
    let root = repository_root();
    let manifest = root.join("tools/meta-redact/Cargo.toml");
    let status = Command::new("cargo")
        .arg("build")
        .arg("--locked")
        .arg("--manifest-path")
        .arg(&manifest)
        .arg("--bin")
        .arg("redact-meta-export")
        .status()
        .expect("run cargo build for the redaction tool");
    assert!(status.success(), "redaction tool must build");
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("tools/meta-redact/target"));
    target.join("debug").join("redact-meta-export")
}

fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in entries {
        writer
            .start_file(
                *name,
                SimpleFileOptions::default().compression_method(CompressionMethod::Deflated),
            )
            .expect("start synthetic ZIP entry");
        writer.write_all(bytes).expect("write synthetic ZIP entry");
    }
    writer.finish().expect("finish synthetic ZIP").into_inner()
}

fn parse_meta_zip(
    bytes: &[u8],
    platform: ArchivePlatform,
) -> Result<Vec<NormalizedArchiveRecord>, ImportError> {
    let family = match platform {
        ArchivePlatform::Instagram => FormatFamily::InstagramJson,
        ArchivePlatform::Facebook => FormatFamily::FacebookJson,
        _ => panic!("not a Meta platform"),
    };
    let mut archive = SafeArchive::index(Cursor::new(bytes.to_vec()), platform)?;
    let names: Vec<String> = archive
        .selected
        .iter()
        .map(|entry| entry.name.clone())
        .collect();
    let mut records = Vec::new();
    for name in names {
        archive.read_entry(&name, |reader| {
            meta::parse_file(
                reader,
                platform,
                &name,
                Uuid::nil(),
                family,
                &mut |record| {
                    records.push(record);
                    Ok(())
                },
            )
            .map(|_| ())
        })?;
    }
    Ok(records)
}

fn logical_equality(records: &[NormalizedArchiveRecord]) -> Vec<Vec<bool>> {
    (0..records.len())
        .map(|left| {
            (0..records.len())
                .map(|right| records[left].source_logical_id == records[right].source_logical_id)
                .collect()
        })
        .collect()
}

fn date_signature(records: &[NormalizedArchiveRecord]) -> Vec<Option<usize>> {
    let mut unique: Vec<DateTime<Utc>> = records
        .iter()
        .filter_map(|record| record.created_at)
        .collect();
    unique.sort();
    unique.dedup();
    records
        .iter()
        .map(|record| {
            record
                .created_at
                .and_then(|date| unique.iter().position(|candidate| *candidate == date))
        })
        .collect()
}

fn assert_same_after_redaction(
    redactor: &Path,
    dir: &Path,
    name: &str,
    platform: ArchivePlatform,
    entries: &[(&str, &[u8])],
) {
    let raw_bytes = zip(entries);
    let raw = parse_meta_zip(&raw_bytes, platform).expect("raw synthetic export parses");
    assert!(!raw.is_empty(), "{name} must contain records");

    let input = dir.join(format!("{name}-raw.zip"));
    let output = dir.join(format!("{name}-redacted.zip"));
    std::fs::write(&input, &raw_bytes).expect("write raw archive");
    let status = Command::new(redactor)
        .arg("--output")
        .arg(&output)
        .arg(&input)
        .status()
        .expect("run redaction tool");
    assert!(status.success(), "{name} redaction must succeed");

    let redacted_bytes = std::fs::read(&output).expect("read redacted archive");
    let redacted =
        parse_meta_zip(&redacted_bytes, platform).expect("redacted synthetic export parses");

    let raw_kinds: Vec<String> = raw
        .iter()
        .map(|record| format!("{:?}", record.record_type))
        .collect();
    let redacted_kinds: Vec<String> = redacted
        .iter()
        .map(|record| format!("{:?}", record.record_type))
        .collect();
    let raw_missing: Vec<bool> = raw
        .iter()
        .map(|record| record.created_at.is_none())
        .collect();
    let redacted_missing: Vec<bool> = redacted
        .iter()
        .map(|record| record.created_at.is_none())
        .collect();

    assert_eq!(redacted.len(), raw.len(), "{name} record count");
    assert_eq!(redacted_kinds, raw_kinds, "{name} record kinds and order");
    assert_eq!(redacted_missing, raw_missing, "{name} missing-date pattern");
    assert_eq!(
        date_signature(&redacted),
        date_signature(&raw),
        "{name} date order and equality"
    );
    assert_eq!(
        logical_equality(&redacted),
        logical_equality(&raw),
        "{name} shared-media relationship"
    );
}

#[test]
fn redacted_current_and_legacy_meta_layouts_still_parse() {
    let redactor = redactor_binary();
    let dir = tempfile::tempdir().expect("tempdir");

    assert_same_after_redaction(
        &redactor,
        dir.path(),
        "instagram-current",
        ArchivePlatform::Instagram,
        &[
            (
                "your_instagram_activity/media/posts.json",
                br#"[
                  {"creation_timestamp":1700000100,"label_values":[{"label":"Has collaborators","value":"No"}],"media":[]},
                  {"creation_timestamp":1700000101,"label_values":[{"label":"Has collaborators","value":"No"},{"label":"Caption","value":"Real label caption"},{"label":"You edited the caption after posting","value":"Yes"}],"media":[]},
                  {"media":[{"uri":"media/posts/a.jpg"},{"uri":"media/posts/b.jpg","title":"Later media caption","creation_timestamp":1700000102}]},
                  {"title":"Undated A","media":[]},
                  {"title":"Specific media","creation_timestamp":1700000104,"media":[{"uri":"media/posts/album/specific_photo.jpg"}]},
                  {"title":"Generic media","creation_timestamp":1700000105,"media":[{"uri":"media/posts/album/image.jpg"}]},
                  {"title":"Shared A","creation_timestamp":1700000106,"media":[{"uri":"media/posts/album/shared_photo.jpg"}],"description":"a"},
                  {"title":"Shared B","creation_timestamp":1700000106,"media":[{"uri":"photos_and_videos/renamed/shared_photo.webp"}],"name":"b"},
                  {"title":"Different","creation_timestamp":1700000106,"media":[{"uri":"media/posts/album/different_photo.jpg"}],"tags":"c"}
                ]"#,
            ),
            (
                "your_instagram_activity/media/archived_posts.json",
                r#"{"archived_posts":[{"creation_timestamp":1700000103,"label_values":[{"label":"Caption","value":"CafÃ© archived caption"}],"media":[]}]}"#.as_bytes(),
            ),
            (
                "your_instagram_activity/media/igtv_videos.json",
                br#"{"ig_igtv_media":[{"media":[{"uri":"media/igtv/a.mp4","creation_timestamp":1700000110,"title":"IGTV caption"}]}]}"#,
            ),
            (
                "your_instagram_activity/media/stories.json",
                br#"{"ig_stories":[{"title":"Story A","creation_timestamp":1700000120,"uri":"media/stories/a.jpg"}]}"#,
            ),
            (
                "your_instagram_activity/comments/post_comments.json",
                br#"[{"media_owner":"owner","string_map_data":{"Comment":{"value":"My comment"},"Time":{"value":"","timestamp":1700000130},"Media Owner":{"value":"owner","timestamp":0}}}]"#,
            ),
        ],
    );

    assert_same_after_redaction(
        &redactor,
        dir.path(),
        "instagram-legacy",
        ArchivePlatform::Instagram,
        &[
            (
                "content/posts_1.json",
                br#"[{"title":"Legacy caption","creation_timestamp":1700000200,"media":[]}]"#,
            ),
            (
                "content/archived_posts.json",
                br#"[{"title":"Legacy archived","creation_timestamp":1700000210,"media":[]}]"#,
            ),
            (
                "comments/comments.json",
                br#"{"comments_media_comments":[{"title":"owner","string_list_data":[{"href":"https://example.invalid"},{"value":""},{"value":"Legacy comment","timestamp":1700000220}],"media_list_data":[]}]}"#,
            ),
        ],
    );

    assert_same_after_redaction(
        &redactor,
        dir.path(),
        "facebook-current",
        ArchivePlatform::Facebook,
        &[
            (
                "your_facebook_activity/posts/your_posts.json",
                br#"[{"timestamp":1700000300,"data":[{"update_timestamp":1700000300},{"post":""},{"post":"Timeline post"}],"attachments":[]}]"#,
            ),
            (
                "your_facebook_activity/posts/posts_on_other_pages_and_profiles.json",
                br#"[{"timestamp":1700000301,"data":[{"post":"Other page post"}]}]"#,
            ),
            (
                "your_facebook_activity/posts/status_updates.json",
                br#"{"status_updates":[{"timestamp":1700000302,"data":[{"post":"Status update post"}]}]}"#,
            ),
            (
                "your_facebook_activity/groups/group_posts_and_comments.json",
                br#"{"group_posts_v2":[{"timestamp":1700000303,"data":[{"post":"Group post"}]},{"timestamp":1700000306,"data":[{"comment":{"timestamp":1700000306,"comment":"Own group comment"}}]}]}"#,
            ),
            (
                "your_facebook_activity/comments_and_reactions/comments.json",
                br#"{"comments_v2":[{"timestamp":1700000304,"data":[{"reaction":"LIKE"},{"comment":{"comment":""}},{"comment":{"timestamp":1700000304,"comment":"FB comment"}}]}]}"#,
            ),
            (
                "your_facebook_activity/groups/your_comments_in_groups.json",
                br#"{"group_comments_v2":[{"timestamp":1700000305,"label_values":[{"label":"Group","value":"Example"},{"label":"Comment","value":"Group label comment"},{"label":"Reaction","value":"LIKE"}]}]}"#,
            ),
        ],
    );

    assert_same_after_redaction(
        &redactor,
        dir.path(),
        "facebook-legacy",
        ArchivePlatform::Facebook,
        &[
            (
                "posts/your_posts_1.json",
                br#"[{"timestamp":1700000400,"title":"Context","data":[{"post":"Legacy FB post"}]}]"#,
            ),
            (
                "comments_and_reactions/comments.json",
                br#"{"comments":[{"timestamp":1700000410,"data":[{"comment":{"timestamp":1700000410,"comment":"Legacy FB comment"}}]}]}"#,
            ),
            (
                "groups/group_posts_and_comments.json",
                br#"[{"timestamp":1700000420,"data":[{"post":"Legacy group post"}]}]"#,
            ),
            (
                "groups/your_comments_in_groups.json",
                br#"[{"timestamp":1700000430,"label_values":[{"label":"Group","value":"Example"},{"label":"Comment","value":"Legacy group label comment"},{"label":"Reaction","value":"LIKE"}]}]"#,
            ),
        ],
    );
}
