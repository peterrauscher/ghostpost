//! CRO-32 / CRO-43: Meta JSON export allowlisting, parsing and record identity.
//! Pure parser/archive tests use generated archives; database tests live below
//! behind `#[ignore]` and run against a migrated local Postgres.

use ghostpost_backend::import::archive::SafeArchive;
use ghostpost_backend::import::limits::{
    MAX_JSON_ELEMENT_BYTES, MAX_JSON_NESTING, MAX_TEXT_FIELD_BYTES,
};
use ghostpost_backend::import::meta::{self, MetaFileKind};
use ghostpost_backend::import::platform;
use ghostpost_backend::import::{
    ArchivePlatform, Authorship, ContentState, FormatConfidence, FormatFamily, ImportError,
    NormalizedArchiveRecord, RecordType, RelationConfidence, TextFormat,
};
use std::io::{Cursor, Write};
use uuid::Uuid;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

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

fn family(platform: ArchivePlatform) -> FormatFamily {
    match platform {
        ArchivePlatform::Instagram => FormatFamily::InstagramJson,
        ArchivePlatform::Facebook => FormatFamily::FacebookJson,
        _ => panic!("not a Meta platform"),
    }
}

fn parse_meta_zip(
    bytes: &[u8],
    platform: ArchivePlatform,
) -> Result<Vec<NormalizedArchiveRecord>, ImportError> {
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
                family(platform),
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

fn error_code(result: Result<SafeArchive<Cursor<Vec<u8>>>, ImportError>) -> &'static str {
    match result {
        Ok(_) => panic!("archive must be rejected"),
        Err(error) => error.code,
    }
}

fn body<'a>(records: &'a [NormalizedArchiveRecord], text: &str) -> &'a NormalizedArchiveRecord {
    records
        .iter()
        .find(|record| record.body.as_deref() == Some(text))
        .unwrap_or_else(|| {
            panic!(
                "missing record {text:?} in {:?}",
                records.iter().map(|r| &r.body).collect::<Vec<_>>()
            )
        })
}

#[test]
fn instagram_current_and_legacy_layouts_parse_captions_comments_and_repaired_text() {
    let current = zip(&[
        (
            "instagram-export-root/your_instagram_activity/media/posts.json",
            br#"[
              {"timestamp":1718409600,"media":[],"label_values":[{"label":"Caption","value":"Caf\u00c3\u00a9 label caption"}]},
              {"title":"Top caption","creation_timestamp":1718409660,"media":[]},
              {"title":"","creation_timestamp":1718409661,"media":[{"uri":"media/posts/1.jpg","creation_timestamp":1718409661,"title":""}]},
              {"title":"   ","creation_timestamp":1718409662,"media":[]},
              {"title":"Undated caption","media":[]},
              {"creation_timestamp":1718409670,"media":[],"label_values":[{"label":"Has collaborators","value":"False"}]},
              {"creation_timestamp":1718409671,"media":[],"label_values":[{"label":"You edited the caption after posting","value":"metadata"},{"label":"Caption","value":"Real label caption"}]},
              {"creation_timestamp":1718409672,"label_values":[{"label":"Accessibility caption","value":"Accessibility metadata"}],"media":[{"uri":"media/posts/2.jpg","title":"Media caption"}]},
              {"creation_timestamp":1718409673,"media":[],"label_values":[{"label":"Accessibility caption","value":"Accessibility metadata"}]}
            ]"#,
        ),
        (
            "instagram-export-root/your_instagram_activity/media/posts_1.json",
            br#"[{"media":[{"uri":"media/posts/1.jpg","creation_timestamp":1718409661,"title":""}]}]"#,
        ),
        (
            "instagram-export-root/your_instagram_activity/media/archived_posts.json",
            br#"[{"title":"Archived caption","creation_timestamp":1718409720,"media":[]}]"#,
        ),
        (
            "instagram-export-root/your_instagram_activity/media/reels.json",
            br#"{"ig_reels_media":[{"media":[{"uri":"media/reels/1.mp4","creation_timestamp":1718409780,"title":"Reel caption"}]}]}"#,
        ),
        (
            "instagram-export-root/your_instagram_activity/media/igtv_videos.json",
            br#"{"ig_igtv_media":[{"media":[{"uri":"media/igtv/1.mp4","creation_timestamp":1718409790,"title":"IGTV caption"}]}]}"#,
        ),
        (
            "instagram-export-root/your_instagram_activity/media/stories.json",
            br#"{"ig_stories":[{"title":"Story caption","creation_timestamp":1718409840,"uri":"media/stories/1.jpg"},{"title":"","creation_timestamp":1718409841,"uri":"media/stories/2.jpg"}]}"#,
        ),
        (
            "instagram-export-root/your_instagram_activity/comments/post_comments_1.json",
            r#"[{"media_owner":"other_person","string_map_data":{"Comment":{"value":"My comment"},"Time":{"value":"","timestamp":1718409900},"Media Owner":{"value":"other_person","timestamp":0}}},{"media_owner":"other_person","string_map_data":{"Comment":{"value":"   "},"Time":{"timestamp":1718409901}}},{"media_owner":"other_person","string_map_data":{"Medieninhaber":{"value":"other_person"},"Kommentar":{"value":"Localized comment"}}},{"media_owner":"other_person","string_map_data":{"Comment":{"value":"idiot"},"Time":{"timestamp":1718409930},"Media Owner":{"value":"other_person","timestamp":0}}}]"#.as_bytes(),
        ),
        (
            "instagram-export-root/your_instagram_activity/comments/reels_comments.json",
            br#"{"comments_reels_comments":[{"media_owner":"other_person","string_map_data":{"Comment":{"value":"My reel comment"},"Time":{"value":"","timestamp":1718409960},"Media Owner":{"value":"other_person","timestamp":0}}}]}"#,
        ),
        (
            "instagram-export-root/your_instagram_activity/messages/inbox/thread/message_1.json",
            br#"{"messages":[{"content":"direct message secret"}]}"#,
        ),
    ]);
    let records = parse_meta_zip(&current, ArchivePlatform::Instagram).expect("current export");
    let bodies: Vec<&str> = records
        .iter()
        .filter_map(|record| record.body.as_deref())
        .collect();
    assert!(bodies.contains(&"Café label caption"));
    assert!(bodies.contains(&"Top caption"));
    assert!(bodies.contains(&"Archived caption"));
    assert!(bodies.contains(&"Reel caption"));
    assert!(bodies.contains(&"IGTV caption"));
    assert!(bodies.contains(&"Story caption"));
    assert!(bodies.contains(&"Real label caption"));
    assert!(bodies.contains(&"Media caption"));
    assert!(bodies.contains(&"My comment"));
    assert!(bodies.contains(&"idiot"));
    assert!(bodies.contains(&"My reel comment"));
    assert!(!bodies.contains(&"Localized comment"));
    assert!(!bodies.contains(&"other_person"));
    assert!(!bodies.contains(&"False"));
    assert!(!bodies.contains(&"metadata"));
    assert!(!bodies.contains(&"Accessibility metadata"));
    assert!(!bodies.contains(&"direct message secret"));
    assert!(!bodies.iter().any(|text| text.trim().is_empty()));

    let label = body(&records, "Café label caption");
    assert_eq!(label.platform, ArchivePlatform::Instagram);
    assert_eq!(label.record_type, RecordType::Post);
    assert_eq!(label.authorship, Authorship::OwnerAuthored);
    assert_eq!(label.state, ContentState::Active);
    assert_eq!(label.text_format, TextFormat::Standard);
    assert_eq!(label.relation_confidence, RelationConfidence::None);
    assert_eq!(label.source_url, None);
    assert_eq!(label.title, None);
    assert_eq!(label.provenance.format_family, FormatFamily::InstagramJson);
    assert_eq!(
        label.created_at.expect("date").to_rfc3339(),
        "2024-06-15T00:00:00+00:00"
    );

    let undated = body(&records, "Undated caption");
    assert_eq!(undated.created_at, None, "missing dates are never guessed");

    let comment = body(&records, "My comment");
    assert_eq!(comment.record_type, RecordType::Comment);
    assert_eq!(comment.authorship, Authorship::OwnerAuthored);
    assert_eq!(
        comment.created_at.expect("date").to_rfc3339(),
        "2024-06-15T00:05:00+00:00"
    );
    assert_eq!(comment.body.as_deref(), Some("My comment"));

    let legacy = zip(&[
        (
            "instagram-legacy-root/content/posts_1.json",
            br#"[{"title":"Legacy caption","creation_timestamp":1718410000,"media":[]}]"#,
        ),
        (
            "instagram-legacy-root/content/archived_posts.json",
            br#"[{"title":"Legacy archived","creation_timestamp":1718410060,"media":[]}]"#,
        ),
        (
            "instagram-legacy-root/comments/comments.json",
            br#"{"comments_media_comments":[{"title":"other_owner","string_list_data":[{"value":"Legacy comment","timestamp":1718410120}],"media_list_data":[]}]}"#,
        ),
    ]);
    let legacy_records =
        parse_meta_zip(&legacy, ArchivePlatform::Instagram).expect("legacy export");
    assert_eq!(
        body(&legacy_records, "Legacy caption").record_type,
        RecordType::Post
    );
    assert_eq!(
        body(&legacy_records, "Legacy archived").record_type,
        RecordType::Post
    );
    let legacy_comment = body(&legacy_records, "Legacy comment");
    assert_eq!(legacy_comment.record_type, RecordType::Comment);
    assert_eq!(legacy_comment.authorship, Authorship::OwnerAuthored);
    assert_eq!(
        legacy_comment.created_at.expect("date").to_rfc3339(),
        "2024-06-15T00:08:40+00:00"
    );
}

#[test]
fn facebook_current_and_legacy_layouts_parse_posts_and_only_your_comments() {
    let current = zip(&[
        (
            "facebook-export-root/your_facebook_activity/posts/your_posts__check_ins__photos_and_videos_1.json",
            br#"[
              {"timestamp":1718500000,"title":"Person A updated their status.","data":[{"post":"Timeline post"}],"attachments":[]},
              {"timestamp":1718500001,"title":"Person A added a photo.","data":[],"attachments":[{"data":[{"media":{"uri":"media/posts/1.jpg"}}]}]},
              {"timestamp":1718500002,"title":"Person A posted.","data":[{"post":"   "}]},
              {"title":"Undated timeline post","data":[{"post":"Undated FB post"}]}
            ]"#,
        ),
        (
            "facebook-export-root/your_facebook_activity/posts/posts_on_other_pages_and_profiles.json",
            br#"[{"timestamp":1718500030,"title":"Person A posted.","data":[{"post":"Other page post"}]}]"#,
        ),
        (
            "facebook-export-root/your_facebook_activity/posts/status_updates.json",
            br#"{"status_updates":[{"timestamp":1718500031,"title":"Person A updated.","data":[{"post":"Status update post"}]}]}"#,
        ),
        (
            "facebook-export-root/your_facebook_activity/groups/group_posts_and_comments.json",
            br#"{"group_posts_v2":[
              {"timestamp":1718500040,"title":"Person A posted in Group.","data":[{"post":"Group post"}]},
              {"timestamp":1718500041,"title":"Person A commented.","data":[{"comment":{"comment":"My group post comment","author":"Person A"}}]},
              {"timestamp":1718500042,"title":"Person A posted a poll.","data":[]}
            ]}"#,
        ),
        (
            "facebook-export-root/your_facebook_activity/comments_and_reactions/comments.json",
            br#"{"comments_v2":[
              {"timestamp":1718500060,"title":"Person A commented.","data":[{"comment":{"timestamp":1718500060,"comment":"My FB comment","author":"Person A"}}]},
              {"timestamp":1718500061,"title":"Person A commented.","data":[]}
            ]}"#,
        ),
        (
            "facebook-export-root/your_facebook_activity/groups/your_comments_in_groups.json",
            br#"{"group_comments_v2":[{"timestamp":1718500080,"title":"Person A commented.","data":[{"comment":{"timestamp":1718500080,"comment":"My group comment","author":"Person A","group":"Example Group"}}]},{"timestamp":1718500081,"label_values":[{"label":"Comment","value":"Label group comment"}]}]}"#,
        ),
        (
            "facebook-export-root/your_facebook_activity/comments_and_reactions/likes_and_reactions.json",
            br#"[{"timestamp":1718500090,"label_values":[{"label":"Reaction","value":"LIKE"}]}]"#,
        ),
        (
            "facebook-export-root/your_facebook_activity/messages/inbox/thread/message_1.json",
            br#"{"messages":[{"content":"direct message secret"}]}"#,
        ),
    ]);
    let records = parse_meta_zip(&current, ArchivePlatform::Facebook).expect("current export");
    let bodies: Vec<&str> = records
        .iter()
        .filter_map(|record| record.body.as_deref())
        .collect();
    assert!(bodies.contains(&"Timeline post"));
    assert!(bodies.contains(&"Other page post"));
    assert!(bodies.contains(&"Status update post"));
    assert!(bodies.contains(&"Group post"));
    assert!(bodies.contains(&"My group post comment"));
    assert!(bodies.contains(&"My FB comment"));
    assert!(bodies.contains(&"My group comment"));
    assert!(bodies.contains(&"Label group comment"));
    assert!(bodies.contains(&"Undated FB post"));
    assert!(!bodies.contains(&"direct message secret"));
    assert!(!bodies.iter().any(|text| text.trim().is_empty()));

    let post = body(&records, "Timeline post");
    assert_eq!(post.record_type, RecordType::Post);
    assert_eq!(post.authorship, Authorship::OwnerAuthored);
    assert_eq!(post.source_url, None);
    assert_eq!(post.provenance.format_family, FormatFamily::FacebookJson);
    assert_eq!(
        post.created_at.expect("date").to_rfc3339(),
        "2024-06-16T01:06:40+00:00"
    );
    assert_eq!(body(&records, "Undated FB post").created_at, None);

    let comment = body(&records, "My FB comment");
    assert_eq!(comment.record_type, RecordType::Comment);
    assert_eq!(comment.authorship, Authorship::OwnerAuthored);
    assert_eq!(
        comment.created_at.expect("date").to_rfc3339(),
        "2024-06-16T01:07:40+00:00"
    );
    let group_comment = body(&records, "My group comment");
    assert_eq!(group_comment.record_type, RecordType::Comment);
    let group_post_comment = body(&records, "My group post comment");
    assert_eq!(group_post_comment.record_type, RecordType::Comment);
    assert_eq!(
        group_post_comment.created_at.expect("date").to_rfc3339(),
        "2024-06-16T01:07:21+00:00"
    );

    let legacy = zip(&[
        (
            "facebook-legacy-root/posts/your_posts_1.json",
            br#"[{"timestamp":1718500100,"title":"Person A updated their status.","data":[{"post":"Legacy timeline post"}]}]"#,
        ),
        (
            "facebook-legacy-root/groups/group_posts_and_comments.json",
            br#"[{"timestamp":1718500110,"title":"Person A posted in Group.","data":[{"post":"Legacy group post"}]}]"#,
        ),
        (
            "facebook-legacy-root/comments_and_reactions/comments.json",
            br#"{"comments_v2":[{"timestamp":1718500120,"title":"Person A commented.","data":[{"comment":{"timestamp":1718500120,"comment":"Legacy FB comment","author":"Person A"}}]}]}"#,
        ),
        (
            "facebook-legacy-root/groups/your_comments_in_groups.json",
            br#"[{"timestamp":1718500130,"comment":"Legacy group comment","author":"Person A"}]"#,
        ),
    ]);
    let legacy_records = parse_meta_zip(&legacy, ArchivePlatform::Facebook).expect("legacy export");
    for expected in [
        "Legacy timeline post",
        "Legacy group post",
        "Legacy FB comment",
        "Legacy group comment",
    ] {
        body(&legacy_records, expected);
    }
}

#[test]
fn combined_meta_zip_reads_only_the_declared_platform_and_rejects_wrong_platforms() {
    let combined = zip(&[
        (
            "export-root/your_instagram_activity/media/posts.json",
            br#"[{"title":"Instagram only","creation_timestamp":1718409600,"media":[]}]"#,
        ),
        (
            "export-root/your_facebook_activity/posts/your_posts_1.json",
            br#"[{"timestamp":1718500000,"title":"Person A updated.","data":[{"post":"Facebook only"}]}]"#,
        ),
    ]);
    let instagram = parse_meta_zip(&combined, ArchivePlatform::Instagram).expect("instagram");
    assert_eq!(instagram.len(), 1);
    assert_eq!(instagram[0].body.as_deref(), Some("Instagram only"));
    let facebook = parse_meta_zip(&combined, ArchivePlatform::Facebook).expect("facebook");
    assert_eq!(facebook.len(), 1);
    assert_eq!(facebook[0].body.as_deref(), Some("Facebook only"));

    let instagram_only = zip(&[(
        "your_instagram_activity/media/posts.json",
        br#"[{"title":"Instagram only","creation_timestamp":1718409600,"media":[]}]"#,
    )]);
    assert_eq!(
        error_code(SafeArchive::index(
            Cursor::new(instagram_only.clone()),
            ArchivePlatform::Facebook
        )),
        "platform_mismatch"
    );
    assert_eq!(
        error_code(SafeArchive::index(
            Cursor::new(instagram_only.clone()),
            ArchivePlatform::X
        )),
        "platform_mismatch"
    );
    let x_archive = zip(&[(
        "data/tweets.js",
        br#"window.YTD.tweets.part0 = [{"tweet":{"id_str":"1","full_text":"x","created_at":"Thu Jul 23 12:00:00 +0000 2026"}}]"#,
    )]);
    assert_eq!(
        error_code(SafeArchive::index(
            Cursor::new(x_archive),
            ArchivePlatform::Instagram
        )),
        "platform_mismatch"
    );
    let facebook_only = zip(&[(
        "your_facebook_activity/posts/your_posts_1.json",
        br#"[{"timestamp":1718500000,"title":"Person A updated.","data":[{"post":"Facebook only"}]}]"#,
    )]);
    assert_eq!(
        error_code(SafeArchive::index(
            Cursor::new(facebook_only),
            ArchivePlatform::Instagram
        )),
        "platform_mismatch"
    );
}

#[test]
fn html_meta_exports_return_the_html_error_but_json_exports_are_used() {
    let instagram_html = zip(&[(
        "instagram-export-root/your_instagram_activity/content/posts_1.html",
        b"<html>export</html>",
    )]);
    assert_eq!(
        error_code(SafeArchive::index(
            Cursor::new(instagram_html),
            ArchivePlatform::Instagram
        )),
        "html_export"
    );
    let facebook_html = zip(&[(
        "facebook-export-root/your_facebook_activity/posts/your_posts_1.html",
        b"<html>export</html>",
    )]);
    assert_eq!(
        error_code(SafeArchive::index(
            Cursor::new(facebook_html),
            ArchivePlatform::Facebook
        )),
        "html_export"
    );
    let mixed = zip(&[
        (
            "your_instagram_activity/content/posts_1.html",
            b"<html>export</html>",
        ),
        (
            "your_instagram_activity/media/posts_1.json",
            br#"[{"title":"JSON caption","creation_timestamp":1718409600,"media":[]}]"#,
        ),
    ]);
    let records = parse_meta_zip(&mixed, ArchivePlatform::Instagram).expect("JSON wins");
    assert_eq!(body(&records, "JSON caption").record_type, RecordType::Post);
}

#[test]
fn media_only_and_blank_records_are_excluded_and_only_allowed_files_are_selected() {
    let archive = zip(&[
        (
            "your_instagram_activity/media/posts_1.json",
            br#"[{"title":"","creation_timestamp":1718409600,"media":[{"uri":"media/posts/1.jpg","creation_timestamp":1718409600,"title":""}]},{"title":"   ","creation_timestamp":1718409601,"media":[]}]"#,
        ),
        (
            "your_instagram_activity/media/stories.json",
            br#"{"ig_stories":[{"uri":"media/stories/1.jpg","creation_timestamp":1718409602,"title":""}]}"#,
        ),
        (
            "your_facebook_activity/posts/your_posts_1.json",
            br#"[{"timestamp":1718500000,"title":"Person A added a photo.","data":[],"attachments":[{"data":[{"media":{"uri":"media/posts/2.jpg"}}]}]}]"#,
        ),
        (
            "your_facebook_activity/comments_and_reactions/likes_and_reactions.json",
            br#"[{"timestamp":1718500001,"label_values":[{"label":"Reaction","value":"LIKE"}]}]"#,
        ),
        (
            "your_facebook_activity/messages/inbox/thread/message_1.json",
            br#"{"messages":[{"content":"DM"}]}"#,
        ),
    ]);
    let indexed = SafeArchive::index(Cursor::new(archive), ArchivePlatform::Instagram)
        .expect("instagram media-only archive is still supported");
    let selected: Vec<&str> = indexed
        .selected
        .iter()
        .map(|entry| entry.name.as_str())
        .collect();
    assert_eq!(
        selected,
        vec![
            "your_instagram_activity/media/posts_1.json",
            "your_instagram_activity/media/stories.json"
        ]
    );
    let records = parse_meta_zip(
        &zip(&[
            (
                "your_instagram_activity/media/posts_1.json",
                br#"[{"title":"","creation_timestamp":1718409600,"media":[{"uri":"media/posts/1.jpg","creation_timestamp":1718409600,"title":""}]},{"title":"   ","creation_timestamp":1718409601,"media":[]}]"#,
            ),
            (
                "your_instagram_activity/media/stories.json",
                br#"{"ig_stories":[{"uri":"media/stories/1.jpg","creation_timestamp":1718409602,"title":""}]}"#,
            ),
        ]),
        ArchivePlatform::Instagram,
    )
    .expect("parse media-only");
    assert!(records.is_empty());

    let fb = parse_meta_zip(
        &zip(&[
            (
                "your_facebook_activity/posts/your_posts_1.json",
                br#"[{"timestamp":1718500000,"title":"Person A added a photo.","data":[],"attachments":[]}]"#,
            ),
            (
                "your_facebook_activity/comments_and_reactions/comments.json",
                br#"{"comments_v2":[{"timestamp":1718500001,"title":"Person A commented.","data":[]}]}"#,
            ),
        ]),
        ArchivePlatform::Facebook,
    )
    .expect("parse facebook media-only");
    assert!(fb.is_empty());
}

#[test]
fn single_object_and_unknown_shapes_are_handled_explicitly() {
    let single = zip(&[(
        "your_instagram_activity/media/posts_1.json",
        br#"{"title":"Single object post","creation_timestamp":1718409600,"media":[]}"#,
    )]);
    let records = parse_meta_zip(&single, ArchivePlatform::Instagram).expect("single object");
    assert_eq!(records.len(), 1);
    assert_eq!(
        body(&records, "Single object post").record_type,
        RecordType::Post
    );

    let unknown = zip(&[(
        "your_instagram_activity/media/posts_1.json",
        br#"{"unknown_wrapper":[{"title":"ignored"}]}"#,
    )]);
    let error = parse_meta_zip(&unknown, ArchivePlatform::Instagram)
        .expect_err("unknown shapes must not silently import nothing");
    assert_eq!(error.code, "invalid_schema");
}

#[test]
fn media_identity_ignores_layout_and_quality_but_does_not_guess_missing_media() {
    let current_layout = zip(&[(
        "export-a/your_facebook_activity/posts/your_posts.json",
        br#"[{"timestamp":1700000200,"data":[{"post":"Layout post"}],"attachments":[{"data":[{"media":{"uri":"your_facebook_activity/posts/media/album/My_Photo.JPG?token=1"}}]}]}]"#,
    )]);
    let legacy_layout = zip(&[(
        "export-b/posts/your_posts_1.json",
        br#"[{"timestamp":1700000200,"data":[{"post":"Layout post"}],"attachments":[{"data":[{"media":{"uri":"photos_and_videos/renamed/My_Photo.webp#hash"}}]}]}]"#,
    )]);
    let current = parse_meta_zip(&current_layout, ArchivePlatform::Facebook).expect("current");
    let legacy = parse_meta_zip(&legacy_layout, ArchivePlatform::Facebook).expect("legacy");
    assert_eq!(current.len(), 1);
    assert_eq!(legacy.len(), 1);
    assert_eq!(
        current[0].source_logical_id, legacy[0].source_logical_id,
        "directory, album, query and extension changes keep the same media identity"
    );
    assert_eq!(current[0].source_revision_id, legacy[0].source_revision_id);

    let generic = zip(&[(
        "export-c/posts/your_posts_1.json",
        br#"[{"timestamp":1700000200,"data":[{"post":"Layout post"}],"attachments":[{"data":[{"media":{"uri":"photos_and_videos/image.jpg"}}]}]}]"#,
    )]);
    let no_media = zip(&[(
        "export-d/posts/your_posts_1.json",
        br#"[{"timestamp":1700000200,"data":[{"post":"Layout post"}]}]"#,
    )]);
    let generic = parse_meta_zip(&generic, ArchivePlatform::Facebook).expect("generic");
    let no_media = parse_meta_zip(&no_media, ArchivePlatform::Facebook).expect("no media");
    assert_eq!(
        generic[0].source_logical_id, no_media[0].source_logical_id,
        "generic media stems are dropped and fall back to normalized text"
    );
    assert_ne!(
        current[0].source_logical_id, no_media[0].source_logical_id,
        "one export listing usable media and another omitting it do not match"
    );

    let undated_a = zip(&[(
        "export-e/your_instagram_activity/media/posts.json",
        br#"[{"title":"Undated one","media":[{"uri":"album/1.jpg"}]}]"#,
    )]);
    let undated_b = zip(&[(
        "export-f/your_instagram_activity/media/posts.json",
        br#"[{"title":"Undated two","media":[{"uri":"album/1.jpg"}]}]"#,
    )]);
    let undated_a = parse_meta_zip(&undated_a, ArchivePlatform::Instagram).expect("undated a");
    let undated_b = parse_meta_zip(&undated_b, ArchivePlatform::Instagram).expect("undated b");
    assert_eq!(undated_a[0].created_at, None);
    assert_eq!(undated_b[0].created_at, None);
    assert_ne!(
        undated_a[0].source_logical_id, undated_b[0].source_logical_id,
        "undated media records include text so they cannot collide"
    );
}

#[test]
fn content_ids_are_versioned_content_derived_and_stable_across_files_and_order() {
    let first = zip(&[(
        "export-a/your_instagram_activity/media/posts_1.json",
        br#"[{"title":"Same caption","creation_timestamp":1718409600,"media":[{"uri":"media/posts/1.jpg"}]}]"#,
    )]);
    let second = zip(&[(
        "export-b/content/posts_2.json",
        br#"[{"title":"Same caption","creation_timestamp":1718409600,"media":[{"uri":"media/posts/1.jpg"}]}]"#,
    )]);
    let a = parse_meta_zip(&first, ArchivePlatform::Instagram).expect("first");
    let b = parse_meta_zip(&second, ArchivePlatform::Instagram).expect("second");
    assert_eq!(a.len(), 1);
    assert_eq!(b.len(), 1);
    assert!(a[0]
        .source_logical_id
        .starts_with("meta-v1:instagram:post:"));
    assert!(a[0]
        .source_revision_id
        .starts_with("meta-v1:instagram:post:"));
    assert_eq!(a[0].source_logical_id, b[0].source_logical_id);
    assert_eq!(a[0].source_revision_id, b[0].source_revision_id);
    assert_ne!(a[0].source_logical_id, a[0].source_revision_id);

    let edited = zip(&[(
        "export-c/your_instagram_activity/media/posts_1.json",
        br#"[{"title":"Edited caption","creation_timestamp":1718409600,"media":[{"uri":"media/posts/1.jpg"}]}]"#,
    )]);
    let edited_records = parse_meta_zip(&edited, ArchivePlatform::Instagram).expect("edited");
    assert_eq!(
        edited_records[0].source_logical_id, a[0].source_logical_id,
        "same platform, kind and real date keep the logical identity"
    );
    assert_ne!(
        edited_records[0].source_revision_id, a[0].source_revision_id,
        "edited text is a different revision with unknown ordering"
    );

    let other_date = zip(&[(
        "export-d/your_instagram_activity/media/posts_1.json",
        br#"[{"title":"Same caption","creation_timestamp":1718409660,"media":[{"uri":"media/posts/1.jpg"}]}]"#,
    )]);
    let other_date_records =
        parse_meta_zip(&other_date, ArchivePlatform::Instagram).expect("other date");
    assert_ne!(
        other_date_records[0].source_logical_id,
        a[0].source_logical_id
    );

    let undated = zip(&[(
        "export-e/your_instagram_activity/media/posts_1.json",
        br#"[{"title":"Undated same","media":[]}]"#,
    )]);
    let undated_again = zip(&[(
        "export-f/content/posts_9.json",
        br#"[{"title":"Undated same","media":[]}]"#,
    )]);
    let u1 = parse_meta_zip(&undated, ArchivePlatform::Instagram).expect("undated");
    let u2 = parse_meta_zip(&undated_again, ArchivePlatform::Instagram).expect("undated again");
    assert_eq!(u1[0].source_logical_id, u2[0].source_logical_id);
    assert_eq!(u1[0].source_revision_id, u2[0].source_revision_id);

    let same_second_text = zip(&[(
        "export-g/your_instagram_activity/media/posts_1.json",
        br#"[{"title":"First text at same second","creation_timestamp":1718409600,"media":[]},{"title":"Second text at same second","creation_timestamp":1718409600,"media":[]}]"#,
    )]);
    let same_second_text =
        parse_meta_zip(&same_second_text, ArchivePlatform::Instagram).expect("same second text");
    assert_eq!(same_second_text.len(), 2);
    assert_ne!(
        same_second_text[0].source_logical_id, same_second_text[1].source_logical_id,
        "text-only records at the same second must not collide"
    );

    let same_second_media = zip(&[(
        "export-h/your_instagram_activity/media/posts_1.json",
        br#"[{"title":"Same media caption","creation_timestamp":1718409600,"media":[{"uri":"media/posts/1.jpg"}]},{"title":"Same media caption","creation_timestamp":1718409600,"media":[{"uri":"media/posts/2.jpg"}]}]"#,
    )]);
    let same_second_media =
        parse_meta_zip(&same_second_media, ArchivePlatform::Instagram).expect("same second media");
    assert_eq!(same_second_media.len(), 2);
    assert_ne!(
        same_second_media[0].source_logical_id, same_second_media[1].source_logical_id,
        "media references distinguish same-second posts"
    );
}

#[test]
fn meta_parser_enforces_text_element_and_nesting_limits() {
    let oversized_text = format!(
        r#"[{{"title":"{}","creation_timestamp":1718409600,"media":[]}}]"#,
        "a".repeat(MAX_TEXT_FIELD_BYTES + 1)
    );
    let mut records = Vec::new();
    let err = meta::parse_file(
        Cursor::new(oversized_text.as_bytes()),
        ArchivePlatform::Instagram,
        "your_instagram_activity/media/posts_1.json",
        Uuid::nil(),
        FormatFamily::InstagramJson,
        &mut |record| {
            records.push(record);
            Ok(())
        },
    )
    .expect_err("oversized text");
    assert_eq!(err.code, "resource_limit");

    let mut oversized_element = String::from("[");
    oversized_element.push_str(r#"{"title":""#);
    oversized_element.push_str(&"a".repeat(MAX_JSON_ELEMENT_BYTES + 1));
    oversized_element.push_str(r#"","creation_timestamp":1718409600,"media":[]}]"#);
    let err = meta::parse_file(
        Cursor::new(oversized_element.as_bytes()),
        ArchivePlatform::Instagram,
        "your_instagram_activity/media/posts_1.json",
        Uuid::nil(),
        FormatFamily::InstagramJson,
        &mut |_| Ok(()),
    )
    .expect_err("oversized element");
    assert_eq!(err.code, "resource_limit");

    let mut nested = "null".to_string();
    for _ in 0..=MAX_JSON_NESTING {
        nested = format!("{{\"nested\":{nested}}}");
    }
    let deep = format!(
        r#"[{{"title":"Deep","creation_timestamp":1718409600,"media":[],"extra":{nested}}}]"#
    );
    let err = meta::parse_file(
        Cursor::new(deep.as_bytes()),
        ArchivePlatform::Instagram,
        "your_instagram_activity/media/posts_1.json",
        Uuid::nil(),
        FormatFamily::InstagramJson,
        &mut |_| Ok(()),
    )
    .expect_err("deep nesting");
    assert_eq!(err.code, "resource_limit");

    let malformed = b"[{\"title\":\"x\"";
    let err = meta::parse_file(
        Cursor::new(malformed.as_slice()),
        ArchivePlatform::Instagram,
        "your_instagram_activity/media/posts_1.json",
        Uuid::nil(),
        FormatFamily::InstagramJson,
        &mut |_| Ok(()),
    )
    .expect_err("malformed");
    assert_eq!(err.code, "invalid_schema");
}

#[test]
fn meta_allowlist_and_gaps_follow_declared_platform_files() {
    let instagram = [
        "your_instagram_activity/media/posts_1.json",
        "your_instagram_activity/media/stories.json",
    ];
    assert_eq!(
        platform::coverage_gaps(ArchivePlatform::Instagram, &instagram),
        vec![
            "instagram_archived_posts_missing",
            "instagram_reels_missing",
            "instagram_comments_missing"
        ]
    );
    let facebook = ["your_facebook_activity/posts/your_posts_1.json"];
    assert_eq!(
        platform::coverage_gaps(ArchivePlatform::Facebook, &facebook),
        vec!["facebook_comments_missing", "facebook_groups_missing"]
    );
    assert_eq!(
        meta::classify_file("your_facebook_activity/groups/group_posts_and_comments.json")
            .expect("group file")
            .kind,
        MetaFileKind::FacebookGroupPosts
    );
    assert!(meta::classify_file(
        "your_facebook_activity/comments_and_reactions/likes_and_reactions.json"
    )
    .is_none());
    assert!(
        meta::classify_file("your_instagram_activity/messages/inbox/a/message_1.json").is_none()
    );
    assert!(meta::classify_file("__MACOSX/your_instagram_activity/media/._posts_1.json").is_none());
    assert_eq!(
        platform::format_family(ArchivePlatform::Instagram, &instagram),
        (FormatFamily::InstagramJson, FormatConfidence::Confirmed)
    );
    assert_eq!(
        platform::format_family(
            ArchivePlatform::Facebook,
            &["facebook-legacy-root/posts/your_posts_1.json"]
        ),
        (FormatFamily::FacebookJson, FormatConfidence::Compatible)
    );
}
