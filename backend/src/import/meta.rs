//! Instagram and Facebook JSON export parsing.
//!
//! Meta exports have no stable post IDs. Records get versioned, content-derived
//! logical and revision IDs that never include the ZIP path or record ordinal:
//! the logical ID is stable across re-exports of the same item (platform, kind,
//! real date, and normalized media file stems when usable; normalized text is
//! included when the record is undated or has no usable media stem). Media stems ignore directory layout,
//! query strings and extensions but retain the normalized file name stem so
//! the same media is recognized across layout and quality changes; generic or
//! empty stems are dropped. If one export lists usable media and another omits
//! it (or lists only generic stems), the media-backed ID and text fallback ID
//! differ: the later record does not match the earlier row or its deletion
//! tombstone, by design, rather than guessing. Same-second records with the
//! same date and identical usable stems, or text-only collisions, can still
//! collide; a renamed stem or a quality suffix in the file name breaks
//! identity. Unknown revision order keeps the existing row.
//!
//! Files are streamed one top-level array element at a time (bare arrays or
//! the single array a wrapper object holds). Excluded files are never opened.

use super::{
    limits::*, ArchivePlatform, Authorship, ContentState, FormatConfidence, FormatFamily,
    ImportError, ImportErrorCode, NormalizedArchiveRecord, RecordProvenance, RecordType,
    RelationConfidence, TextFormat,
};
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::io::{ErrorKind, Read};
use unicode_normalization::UnicodeNormalization;
use uuid::Uuid;

const MAX_META_KEY_BYTES: usize = 4_096;

const GENERIC_MEDIA_STEMS: &[&str] = &[
    "media",
    "image",
    "images",
    "img",
    "photo",
    "photos",
    "picture",
    "video",
    "videos",
    "file",
    "files",
    "attachment",
    "attachments",
    "thumb",
    "thumbnail",
    "download",
    "unnamed",
    "unknown",
];

/// Wrapper members used by current and legacy Meta export files. A file is
/// either a bare array or an object holding one of these arrays.
const WRAPPER_KEYS: &[&str] = &[
    "ig_stories",
    "ig_reels_media",
    "ig_igtv_media",
    "comments_media_comments",
    "comments_reels_comments",
    "comments",
    "comments_v2",
    "group_posts_v2",
    "group_comments_v2",
    "posts",
    "archived_posts",
    "stories",
    "reels",
    "status_updates",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetaFileKind {
    InstagramPosts,
    InstagramArchivedPosts,
    InstagramStories,
    InstagramReels,
    InstagramComments,
    FacebookPosts,
    FacebookComments,
    FacebookGroupPosts,
    FacebookGroupComments,
}

impl MetaFileKind {
    pub fn platform(self) -> ArchivePlatform {
        match self {
            Self::InstagramPosts
            | Self::InstagramArchivedPosts
            | Self::InstagramStories
            | Self::InstagramReels
            | Self::InstagramComments => ArchivePlatform::Instagram,
            Self::FacebookPosts
            | Self::FacebookComments
            | Self::FacebookGroupPosts
            | Self::FacebookGroupComments => ArchivePlatform::Facebook,
        }
    }

    pub fn category(self) -> &'static str {
        match self {
            Self::InstagramPosts | Self::FacebookPosts => "posts",
            Self::InstagramArchivedPosts => "archived_posts",
            Self::InstagramStories => "stories",
            Self::InstagramReels => "reels",
            Self::InstagramComments | Self::FacebookComments => "comments",
            Self::FacebookGroupPosts | Self::FacebookGroupComments => "groups",
        }
    }

    fn rank(self) -> u8 {
        match self {
            Self::InstagramPosts => 0,
            Self::InstagramArchivedPosts => 1,
            Self::InstagramStories => 2,
            Self::InstagramReels => 3,
            Self::InstagramComments => 4,
            Self::FacebookPosts => 5,
            Self::FacebookComments => 6,
            Self::FacebookGroupPosts => 7,
            Self::FacebookGroupComments => 8,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MetaMatch {
    pub kind: MetaFileKind,
    pub shard: Option<u32>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct MetaHtml {
    pub instagram: bool,
    pub facebook: bool,
}

fn numbered_shard(file: &str, prefix: &str, suffix: &str) -> Option<u32> {
    let rest = file.strip_prefix(prefix)?.strip_suffix(suffix)?;
    if rest.is_empty() || rest.len() > 4 || !rest.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let value: u32 = rest.parse().ok()?;
    (value > 0).then_some(value)
}

fn exact_or_numbered(file: &str, exact: &str, prefix: &str, suffix: &str) -> Option<Option<u32>> {
    if file == exact {
        Some(None)
    } else {
        numbered_shard(file, prefix, suffix).map(Some)
    }
}

fn instagram_media_file(file: &str) -> Option<MetaMatch> {
    if let Some(shard) = exact_or_numbered(file, "posts.json", "posts_", ".json") {
        return Some(MetaMatch {
            kind: MetaFileKind::InstagramPosts,
            shard,
        });
    }
    if let Some(shard) = exact_or_numbered(file, "igtv_videos.json", "igtv_videos_", ".json") {
        return Some(MetaMatch {
            kind: MetaFileKind::InstagramReels,
            shard,
        });
    }
    match file {
        "archived_posts.json" => Some(MetaMatch {
            kind: MetaFileKind::InstagramArchivedPosts,
            shard: None,
        }),
        "stories.json" => Some(MetaMatch {
            kind: MetaFileKind::InstagramStories,
            shard: None,
        }),
        "reels.json" => Some(MetaMatch {
            kind: MetaFileKind::InstagramReels,
            shard: None,
        }),
        _ => None,
    }
}

fn instagram_comments_file(file: &str) -> Option<MetaMatch> {
    if let Some(shard) = exact_or_numbered(file, "post_comments.json", "post_comments_", ".json") {
        return Some(MetaMatch {
            kind: MetaFileKind::InstagramComments,
            shard,
        });
    }
    match file {
        "comments.json" | "reels_comments.json" => Some(MetaMatch {
            kind: MetaFileKind::InstagramComments,
            shard: None,
        }),
        _ => None,
    }
}

fn facebook_posts_file(file: &str) -> Option<Option<u32>> {
    if file == "status_updates.json" || file == "posts_on_other_pages_and_profiles.json" {
        return Some(None);
    }
    if let Some(shard) = exact_or_numbered(
        file,
        "your_posts__check_ins__photos_and_videos.json",
        "your_posts__check_ins__photos_and_videos_",
        ".json",
    ) {
        return Some(shard);
    }
    exact_or_numbered(file, "your_posts.json", "your_posts_", ".json")
}

fn facebook_activity_file(middle: &str, file: &str) -> Option<MetaMatch> {
    match middle {
        "posts" => facebook_posts_file(file).map(|shard| MetaMatch {
            kind: MetaFileKind::FacebookPosts,
            shard,
        }),
        "comments_and_reactions" if file == "comments.json" => Some(MetaMatch {
            kind: MetaFileKind::FacebookComments,
            shard: None,
        }),
        "groups" => match file {
            "group_posts_and_comments.json" => Some(MetaMatch {
                kind: MetaFileKind::FacebookGroupPosts,
                shard: None,
            }),
            "your_comments_in_groups.json" => Some(MetaMatch {
                kind: MetaFileKind::FacebookGroupComments,
                shard: None,
            }),
            _ => None,
        },
        _ => None,
    }
}

fn match_suffix(suffix: &[String]) -> Option<MetaMatch> {
    let first = suffix.first()?.as_str();
    match first {
        "your_instagram_activity" if suffix.len() == 3 => match suffix[1].as_str() {
            "media" | "content" => instagram_media_file(&suffix[2]),
            "comments" => instagram_comments_file(&suffix[2]),
            _ => None,
        },
        "content" if suffix.len() == 2 => instagram_media_file(&suffix[1]),
        "comments" if suffix.len() == 2 => instagram_comments_file(&suffix[1]),
        "your_facebook_activity" if suffix.len() == 3 => {
            facebook_activity_file(&suffix[1], &suffix[2])
        }
        "posts" if suffix.len() == 2 => facebook_posts_file(&suffix[1]).map(|shard| MetaMatch {
            kind: MetaFileKind::FacebookPosts,
            shard,
        }),
        "comments_and_reactions" if suffix.len() == 2 && suffix[1] == "comments.json" => {
            Some(MetaMatch {
                kind: MetaFileKind::FacebookComments,
                shard: None,
            })
        }
        "groups" if suffix.len() == 2 => match suffix[1].as_str() {
            "group_posts_and_comments.json" => Some(MetaMatch {
                kind: MetaFileKind::FacebookGroupPosts,
                shard: None,
            }),
            "your_comments_in_groups.json" => Some(MetaMatch {
                kind: MetaFileKind::FacebookGroupComments,
                shard: None,
            }),
            _ => None,
        },
        _ => None,
    }
}

fn path_segments(name: &str) -> Vec<&str> {
    name.split('/')
        .filter(|segment| !segment.is_empty())
        .collect()
}

fn ignored_metadata(segments: &[&str]) -> bool {
    segments
        .iter()
        .any(|segment| *segment == "__MACOSX" || segment.eq_ignore_ascii_case("messages"))
        || segments
            .iter()
            .any(|segment| segment.eq_ignore_ascii_case("message_requests"))
        || segments
            .last()
            .is_some_and(|segment| segment.starts_with("._"))
}

/// Matches an allowlisted Meta content file at any export root prefix. DM and
/// reaction paths are excluded before any suffix match.
pub fn classify_file(name: &str) -> Option<MetaMatch> {
    let segments = path_segments(name);
    if segments.is_empty() || ignored_metadata(&segments) {
        return None;
    }
    let owned: Vec<String> = segments
        .iter()
        .map(|segment| (*segment).to_owned())
        .collect();
    for prefix_len in 0..owned.len() {
        if let Some(found) = match_suffix(&owned[prefix_len..]) {
            return Some(found);
        }
    }
    None
}

pub fn is_current_layout(platform: ArchivePlatform, name: &str) -> bool {
    let segments = path_segments(name);
    match platform {
        ArchivePlatform::Instagram => segments.contains(&"your_instagram_activity"),
        ArchivePlatform::Facebook => segments.contains(&"your_facebook_activity"),
        _ => false,
    }
}

fn is_html_activity_path(segments: &[&str]) -> MetaHtml {
    let Some(last) = segments.last() else {
        return MetaHtml::default();
    };
    let lower_last = last.to_ascii_lowercase();
    if !lower_last.ends_with(".html") {
        return MetaHtml::default();
    }
    let lower: Vec<String> = segments
        .iter()
        .map(|segment| segment.to_ascii_lowercase())
        .collect();
    let has = |name: &str| lower.iter().any(|segment| segment == name);
    if has("your_instagram_activity") {
        return MetaHtml {
            instagram: true,
            facebook: false,
        };
    }
    if has("your_facebook_activity") {
        return MetaHtml {
            instagram: false,
            facebook: true,
        };
    }
    if has("comments_and_reactions") || has("groups") || has("posts") {
        return MetaHtml {
            instagram: false,
            facebook: true,
        };
    }
    if has("content") || has("comments") || has("media") {
        return MetaHtml {
            instagram: true,
            facebook: false,
        };
    }
    if lower_last.starts_with("your_posts") {
        return MetaHtml {
            instagram: false,
            facebook: true,
        };
    }
    if lower_last.starts_with("posts_")
        || lower_last.contains("stories")
        || lower_last.contains("reels")
    {
        return MetaHtml {
            instagram: true,
            facebook: false,
        };
    }
    MetaHtml::default()
}

pub fn html_presence(name: &str) -> MetaHtml {
    let segments = path_segments(name);
    if segments.is_empty() || ignored_metadata(&segments) {
        return MetaHtml::default();
    }
    is_html_activity_path(&segments)
}

pub fn allowed(platform: ArchivePlatform, name: &str) -> bool {
    classify_file(name).is_some_and(|found| found.kind.platform() == platform)
}

pub fn order_key(name: &str) -> (u8, u32, &str) {
    classify_file(name)
        .map(|found| (found.kind.rank(), found.shard.unwrap_or(u32::MAX), name))
        .unwrap_or((u8::MAX, u32::MAX, name))
}

struct ByteReader<R: Read> {
    inner: R,
    buffered: VecDeque<u8>,
}

impl<R: Read> ByteReader<R> {
    fn new(inner: R) -> Self {
        Self {
            inner,
            buffered: VecDeque::new(),
        }
    }

    fn read_raw(&mut self) -> Result<Option<u8>, ImportError> {
        let mut one = [0u8; 1];
        loop {
            match self.inner.read(&mut one) {
                Ok(0) => return Ok(None),
                Ok(_) => return Ok(Some(one[0])),
                Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                Err(_) => return Err(ImportErrorCode::IntegrityMismatch.into()),
            }
        }
    }

    fn peek(&mut self) -> Result<Option<u8>, ImportError> {
        if self.buffered.is_empty() {
            if let Some(byte) = self.read_raw()? {
                self.buffered.push_back(byte);
            }
        }
        Ok(self.buffered.front().copied())
    }

    fn next(&mut self) -> Result<Option<u8>, ImportError> {
        if let Some(byte) = self.buffered.pop_front() {
            Ok(Some(byte))
        } else {
            self.read_raw()
        }
    }

    fn skip_ws(&mut self) -> Result<Option<u8>, ImportError> {
        loop {
            match self.peek()? {
                Some(byte) if byte.is_ascii_whitespace() => {
                    self.next()?;
                }
                other => return Ok(other),
            }
        }
    }

    fn strip_bom(&mut self) -> Result<(), ImportError> {
        if self.peek()? == Some(0xEF) {
            let mut bytes = Vec::with_capacity(3);
            for _ in 0..3 {
                if let Some(byte) = self.next()? {
                    bytes.push(byte);
                } else {
                    break;
                }
            }
            if bytes != [0xEF, 0xBB, 0xBF] {
                for byte in bytes.into_iter().rev() {
                    self.buffered.push_front(byte);
                }
            }
        }
        Ok(())
    }
}

struct MetaStream<R: Read> {
    reader: ByteReader<R>,
}

impl<R: Read> MetaStream<R> {
    fn new(inner: R) -> Self {
        Self {
            reader: ByteReader::new(inner),
        }
    }

    fn parse(
        mut self,
        mut on_element: impl FnMut(Value) -> Result<(), ImportError>,
    ) -> Result<(), ImportError> {
        self.reader.strip_bom()?;
        match self.reader.skip_ws()? {
            Some(b'[') => {
                self.reader.next()?;
                self.array_elements(&mut on_element)?;
                if self.reader.skip_ws()?.is_some() {
                    return Err(ImportErrorCode::InvalidSchema.into());
                }
                Ok(())
            }
            Some(b'{') => {
                self.reader.next()?;
                self.object_or_wrapper(&mut on_element)
            }
            _ => Err(ImportErrorCode::InvalidSchema.into()),
        }
    }

    fn array_elements(
        &mut self,
        on_element: &mut impl FnMut(Value) -> Result<(), ImportError>,
    ) -> Result<(), ImportError> {
        let mut buffer: Vec<u8> = Vec::new();
        let mut first = true;
        let (mut depth, mut in_string, mut escaped) = (1usize, false, false);
        loop {
            let Some(byte) = self.reader.next()? else {
                return Err(ImportErrorCode::InvalidSchema.into());
            };
            if in_string {
                buffer.push(byte);
                if escaped {
                    escaped = false;
                } else if byte == b'\\' {
                    escaped = true;
                } else if byte == b'"' {
                    in_string = false;
                }
                if buffer.len() > MAX_JSON_ELEMENT_BYTES {
                    return Err(ImportErrorCode::ResourceLimit.into());
                }
            } else if depth == 1 && buffer.is_empty() && byte.is_ascii_whitespace() {
                continue;
            } else if depth == 1 && (byte == b',' || byte == b']') {
                let ends = byte == b']';
                if buffer.iter().all(u8::is_ascii_whitespace) {
                    if !(ends && first) {
                        return Err(ImportErrorCode::InvalidSchema.into());
                    }
                } else {
                    if std::str::from_utf8(&buffer).is_err() {
                        return Err(ImportErrorCode::InvalidEncoding.into());
                    }
                    let value: Value = serde_json::from_slice(&buffer)
                        .map_err(|_| ImportError::from(ImportErrorCode::InvalidSchema))?;
                    on_element(value)?;
                    buffer.clear();
                }
                first = false;
                if ends {
                    break;
                }
            } else {
                match byte {
                    b'"' => in_string = true,
                    b'{' | b'[' => {
                        depth += 1;
                        if depth > MAX_JSON_NESTING {
                            return Err(ImportErrorCode::ResourceLimit.into());
                        }
                    }
                    b'}' if depth == 1 => return Err(ImportErrorCode::InvalidSchema.into()),
                    b'}' | b']' => depth -= 1,
                    _ => {}
                }
                buffer.push(byte);
                if buffer.len() > MAX_JSON_ELEMENT_BYTES {
                    return Err(ImportErrorCode::ResourceLimit.into());
                }
            }
        }
        Ok(())
    }

    fn read_json_string(&mut self) -> Result<String, ImportError> {
        self.reader.skip_ws()?;
        if self.reader.next()? != Some(b'"') {
            return Err(ImportErrorCode::InvalidSchema.into());
        }
        let mut raw = vec![b'"'];
        let mut escaped = false;
        loop {
            let Some(byte) = self.reader.next()? else {
                return Err(ImportErrorCode::InvalidSchema.into());
            };
            raw.push(byte);
            if raw.len() > MAX_META_KEY_BYTES {
                return Err(ImportErrorCode::ResourceLimit.into());
            }
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                break;
            }
        }
        if std::str::from_utf8(&raw).is_err() {
            return Err(ImportErrorCode::InvalidEncoding.into());
        }
        serde_json::from_slice(&raw).map_err(|_| ImportError::from(ImportErrorCode::InvalidSchema))
    }

    fn skip_value(&mut self, first: u8) -> Result<(), ImportError> {
        match first {
            b'"' => {
                let mut escaped = false;
                loop {
                    let Some(byte) = self.reader.next()? else {
                        return Err(ImportErrorCode::InvalidSchema.into());
                    };
                    if escaped {
                        escaped = false;
                    } else if byte == b'\\' {
                        escaped = true;
                    } else if byte == b'"' {
                        break;
                    }
                }
            }
            b'{' | b'[' => {
                let (mut depth, mut in_string, mut escaped) = (1usize, false, false);
                while depth > 0 {
                    let Some(byte) = self.reader.next()? else {
                        return Err(ImportErrorCode::InvalidSchema.into());
                    };
                    if in_string {
                        if escaped {
                            escaped = false;
                        } else if byte == b'\\' {
                            escaped = true;
                        } else if byte == b'"' {
                            in_string = false;
                        }
                    } else {
                        match byte {
                            b'"' => in_string = true,
                            b'{' | b'[' => {
                                depth += 1;
                                if depth > MAX_JSON_NESTING {
                                    return Err(ImportErrorCode::ResourceLimit.into());
                                }
                            }
                            b'}' | b']' => depth -= 1,
                            _ => {}
                        }
                    }
                }
            }
            _ => {
                let mut raw = vec![first];
                while let Some(byte) = self.reader.peek()? {
                    if byte.is_ascii_whitespace() || matches!(byte, b',' | b'}' | b']') {
                        break;
                    }
                    self.reader.next()?;
                    raw.push(byte);
                    if raw.len() > MAX_JSON_ELEMENT_BYTES {
                        return Err(ImportErrorCode::ResourceLimit.into());
                    }
                }
                serde_json::from_slice::<Value>(&raw)
                    .map_err(|_| ImportError::from(ImportErrorCode::InvalidSchema))?;
            }
        }
        Ok(())
    }

    fn capture_raw_value(&mut self, first: u8, buffer: &mut Vec<u8>) -> Result<(), ImportError> {
        fn push(buffer: &mut Vec<u8>, byte: u8) -> Result<(), ImportError> {
            buffer.push(byte);
            if buffer.len() > MAX_JSON_ELEMENT_BYTES {
                return Err(ImportErrorCode::ResourceLimit.into());
            }
            Ok(())
        }
        push(buffer, first)?;
        match first {
            b'"' => {
                let mut escaped = false;
                loop {
                    let Some(byte) = self.reader.next()? else {
                        return Err(ImportErrorCode::InvalidSchema.into());
                    };
                    push(buffer, byte)?;
                    if escaped {
                        escaped = false;
                    } else if byte == b'\\' {
                        escaped = true;
                    } else if byte == b'"' {
                        break;
                    }
                }
            }
            b'{' | b'[' => {
                let (mut depth, mut in_string, mut escaped) = (1usize, false, false);
                while depth > 0 {
                    let Some(byte) = self.reader.next()? else {
                        return Err(ImportErrorCode::InvalidSchema.into());
                    };
                    push(buffer, byte)?;
                    if in_string {
                        if escaped {
                            escaped = false;
                        } else if byte == b'\\' {
                            escaped = true;
                        } else if byte == b'"' {
                            in_string = false;
                        }
                    } else {
                        match byte {
                            b'"' => in_string = true,
                            b'{' | b'[' => {
                                depth += 1;
                                if depth > MAX_JSON_NESTING {
                                    return Err(ImportErrorCode::ResourceLimit.into());
                                }
                            }
                            b'}' | b']' => depth -= 1,
                            _ => {}
                        }
                    }
                }
            }
            _ => {
                while let Some(byte) = self.reader.peek()? {
                    if byte.is_ascii_whitespace() || matches!(byte, b',' | b'}' | b']') {
                        break;
                    }
                    self.reader.next()?;
                    push(buffer, byte)?;
                }
            }
        }
        Ok(())
    }

    fn append_member(buffer: &mut Vec<u8>, key: &str, separator: bool) -> Result<(), ImportError> {
        if separator {
            buffer.push(b',');
        }
        let encoded = serde_json::to_vec(key)
            .map_err(|_| ImportError::from(ImportErrorCode::InvalidSchema))?;
        buffer.extend_from_slice(&encoded);
        buffer.push(b':');
        Ok(())
    }

    fn wrapper_members(
        &mut self,
        on_element: &mut impl FnMut(Value) -> Result<(), ImportError>,
    ) -> Result<(), ImportError> {
        loop {
            self.reader.skip_ws()?;
            match self.reader.next()? {
                Some(b',') => {
                    self.reader.skip_ws()?;
                    if self.reader.peek()? == Some(b'}') {
                        return Err(ImportErrorCode::InvalidSchema.into());
                    }
                    let key = self.read_json_string()?;
                    self.reader.skip_ws()?;
                    if self.reader.next()? != Some(b':') {
                        return Err(ImportErrorCode::InvalidSchema.into());
                    }
                    self.reader.skip_ws()?;
                    if WRAPPER_KEYS.contains(&key.as_str()) {
                        if self.reader.peek()? != Some(b'[') {
                            return Err(ImportErrorCode::InvalidSchema.into());
                        }
                        self.reader.next()?;
                        self.array_elements(on_element)?;
                    } else {
                        let Some(first) = self.reader.next()? else {
                            return Err(ImportErrorCode::InvalidSchema.into());
                        };
                        self.skip_value(first)?;
                    }
                }
                Some(b'}') => break,
                _ => return Err(ImportErrorCode::InvalidSchema.into()),
            }
        }
        if self.reader.skip_ws()?.is_some() {
            return Err(ImportErrorCode::InvalidSchema.into());
        }
        Ok(())
    }

    fn object_or_wrapper(
        &mut self,
        on_element: &mut impl FnMut(Value) -> Result<(), ImportError>,
    ) -> Result<(), ImportError> {
        if self.reader.skip_ws()? == Some(b'}') {
            self.reader.next()?;
            if self.reader.skip_ws()?.is_some() {
                return Err(ImportErrorCode::InvalidSchema.into());
            }
            return Ok(());
        }
        let first_key = self.read_json_string()?;
        self.reader.skip_ws()?;
        if self.reader.next()? != Some(b':') {
            return Err(ImportErrorCode::InvalidSchema.into());
        }
        self.reader.skip_ws()?;
        if WRAPPER_KEYS.contains(&first_key.as_str()) {
            if self.reader.peek()? != Some(b'[') {
                return Err(ImportErrorCode::InvalidSchema.into());
            }
            self.reader.next()?;
            self.array_elements(on_element)?;
            return self.wrapper_members(on_element);
        }
        let mut buffer = vec![b'{'];
        Self::append_member(&mut buffer, &first_key, false)?;
        let Some(first) = self.reader.next()? else {
            return Err(ImportErrorCode::InvalidSchema.into());
        };
        self.capture_raw_value(first, &mut buffer)?;
        loop {
            self.reader.skip_ws()?;
            match self.reader.next()? {
                Some(b',') => {
                    self.reader.skip_ws()?;
                    if self.reader.peek()? == Some(b'}') {
                        return Err(ImportErrorCode::InvalidSchema.into());
                    }
                    let key = self.read_json_string()?;
                    self.reader.skip_ws()?;
                    if self.reader.next()? != Some(b':') {
                        return Err(ImportErrorCode::InvalidSchema.into());
                    }
                    self.reader.skip_ws()?;
                    if WRAPPER_KEYS.contains(&key.as_str()) {
                        if self.reader.peek()? != Some(b'[') {
                            return Err(ImportErrorCode::InvalidSchema.into());
                        }
                        self.reader.next()?;
                        self.array_elements(on_element)?;
                        return self.wrapper_members(on_element);
                    }
                    Self::append_member(&mut buffer, &key, true)?;
                    let Some(first) = self.reader.next()? else {
                        return Err(ImportErrorCode::InvalidSchema.into());
                    };
                    self.capture_raw_value(first, &mut buffer)?;
                }
                Some(b'}') => {
                    buffer.push(b'}');
                    if buffer.len() > MAX_JSON_ELEMENT_BYTES {
                        return Err(ImportErrorCode::ResourceLimit.into());
                    }
                    break;
                }
                _ => return Err(ImportErrorCode::InvalidSchema.into()),
            }
        }
        if self.reader.skip_ws()?.is_some() {
            return Err(ImportErrorCode::InvalidSchema.into());
        }
        let value: Value = serde_json::from_slice(&buffer)
            .map_err(|_| ImportError::from(ImportErrorCode::InvalidSchema))?;
        if !value.is_object() {
            return Err(ImportErrorCode::InvalidSchema.into());
        }
        on_element(value)
    }
}

fn nonblank(value: &str) -> bool {
    !value.trim().is_empty()
}

fn repair_meta_text(value: &str) -> String {
    if value.chars().all(|character| (character as u32) <= 0xFF) {
        let bytes: Vec<u8> = value.chars().map(|character| character as u8).collect();
        if let Ok(decoded) = String::from_utf8(bytes) {
            if decoded != value {
                return decoded;
            }
        }
    }
    value.to_owned()
}

fn normalize_text(value: &str) -> Result<String, ImportError> {
    if value.len() > MAX_TEXT_FIELD_BYTES {
        return Err(ImportErrorCode::ResourceLimit.into());
    }
    let repaired = repair_meta_text(value);
    let normalized: String = repaired
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .nfc()
        .collect();
    if normalized.len() > MAX_TEXT_FIELD_BYTES {
        return Err(ImportErrorCode::ResourceLimit.into());
    }
    Ok(normalized)
}

fn timestamp_seconds(value: &Value) -> Option<DateTime<Utc>> {
    let seconds = if let Some(seconds) = value.as_i64() {
        seconds
    } else if let Some(seconds) = value.as_u64() {
        i64::try_from(seconds).ok()?
    } else {
        let seconds = value.as_f64()?;
        if !seconds.is_finite()
            || seconds < 1.0
            || seconds.fract() != 0.0
            || seconds > i64::MAX as f64
        {
            return None;
        }
        seconds as i64
    };
    if seconds <= 0 {
        return None;
    }
    DateTime::<Utc>::from_timestamp(seconds, 0)
}

fn timestamp_millis(value: &Value) -> Option<DateTime<Utc>> {
    let millis = value.as_i64()?;
    if millis <= 0 {
        return None;
    }
    DateTime::<Utc>::from_timestamp_millis(millis)
}

fn timestamp_field_any(value: &Value) -> Option<DateTime<Utc>> {
    if let Some(field) = value.get("creation_timestamp") {
        if let Some(time) = timestamp_seconds(field) {
            return Some(time);
        }
    }
    if let Some(field) = value.get("timestamp") {
        if let Some(time) = timestamp_seconds(field) {
            return Some(time);
        }
    }
    if let Some(field) = value.get("timestamp_ms") {
        if let Some(time) = timestamp_millis(field) {
            return Some(time);
        }
    }
    None
}

fn media_reference_stem(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    let without_query = trimmed.split(['?', '#']).next().unwrap_or(trimmed);
    let file = without_query
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(without_query)
        .trim();
    if file.is_empty() {
        return None;
    }
    let repaired = repair_meta_text(file);
    let stem = match repaired.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() && !extension.is_empty() => stem,
        _ => repaired.trim_end_matches('.'),
    };
    let normalized: String = stem.nfc().collect::<String>().trim().to_ascii_lowercase();
    if normalized.is_empty() || GENERIC_MEDIA_STEMS.contains(&normalized.as_str()) {
        None
    } else {
        Some(normalized)
    }
}

fn collect_media_stems(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            if let Some(uri) = map.get("uri").and_then(Value::as_str) {
                if let Some(stem) = media_reference_stem(uri) {
                    out.push(stem);
                }
            }
            for (key, child) in map {
                if key != "uri" {
                    collect_media_stems(child, out);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_media_stems(item, out);
            }
        }
        _ => {}
    }
}

fn identity_media_stems(value: &Value) -> Vec<String> {
    let mut stems = Vec::new();
    collect_media_stems(value, &mut stems);
    stems.sort();
    stems.dedup();
    stems
}

fn collect_media_timestamps(value: &Value, out: &mut Vec<DateTime<Utc>>) {
    if let Some(media) = value.get("media").and_then(Value::as_array) {
        for item in media {
            if let Some(time) = timestamp_field_any(item) {
                out.push(time);
            }
        }
    }
    if let Some(labels) = value.get("label_values").and_then(Value::as_array) {
        for label in labels {
            if let Some(media) = label.get("media").and_then(Value::as_array) {
                for item in media {
                    if let Some(time) = timestamp_field_any(item) {
                        out.push(time);
                    }
                }
            }
        }
    }
}

fn instagram_media_caption(value: &Value) -> Option<String> {
    if let Some(media) = value.get("media").and_then(Value::as_array) {
        for item in media {
            if let Some(title) = item.get("title").and_then(Value::as_str) {
                if nonblank(title) {
                    return Some(title.to_owned());
                }
            }
        }
    }
    if let Some(labels) = value.get("label_values").and_then(Value::as_array) {
        for label in labels {
            if let Some(media) = label.get("media").and_then(Value::as_array) {
                for item in media {
                    if let Some(title) = item.get("title").and_then(Value::as_str) {
                        if nonblank(title) {
                            return Some(title.to_owned());
                        }
                    }
                }
            }
        }
    }
    None
}

fn instagram_caption(value: &Value) -> Option<String> {
    if let Some(title) = value.get("title").and_then(Value::as_str) {
        if nonblank(title) {
            return Some(title.to_owned());
        }
    }
    if let Some(labels) = value.get("label_values").and_then(Value::as_array) {
        for entry in labels {
            let label = entry.get("label").and_then(Value::as_str).unwrap_or("");
            if !label.trim().eq_ignore_ascii_case("caption") {
                continue;
            }
            if let Some(text) = entry
                .get("value")
                .and_then(Value::as_str)
                .filter(|text| nonblank(text))
            {
                return Some(text.to_owned());
            }
        }
    }
    instagram_media_caption(value)
}

fn instagram_created_at(value: &Value) -> Option<DateTime<Utc>> {
    if value.get("creation_timestamp").is_some()
        || value.get("timestamp").is_some()
        || value.get("timestamp_ms").is_some()
    {
        return timestamp_field_any(value);
    }
    let mut media_times = Vec::new();
    collect_media_timestamps(value, &mut media_times);
    media_times.into_iter().min()
}

fn record_type_name(record_type: RecordType) -> &'static str {
    match record_type {
        RecordType::Post => "post",
        RecordType::Comment => "comment",
        RecordType::Reply => "reply",
        RecordType::Repost => "repost",
        RecordType::Quote => "quote",
    }
}

/// Versioned logical identity: platform, kind, real archive date, and
/// normalized non-generic media file stems when usable. Dated media-backed
/// edits keep the same logical ID; text-only and undated records include the
/// normalized text so they cannot collide at the same second or with no date.
/// A media-backed export and a media-less export intentionally do not match.
fn logical_content_id(
    platform: ArchivePlatform,
    record_type: RecordType,
    created_at: Option<DateTime<Utc>>,
    body: &str,
    media_stems: &[String],
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"ghostpost.meta.logical.v1\0");
    hasher.update(platform.as_str().as_bytes());
    hasher.update(b"\0");
    hasher.update(record_type_name(record_type).as_bytes());
    hasher.update(b"\0");
    match created_at {
        Some(date) => {
            hasher.update(b"date:");
            hasher.update(date.to_rfc3339_opts(SecondsFormat::Secs, true).as_bytes());
        }
        None => hasher.update(b"date:none"),
    }
    if created_at.is_some() && !media_stems.is_empty() {
        hasher.update(b"\0media:");
        for stem in media_stems {
            hasher.update(b"\0");
            hasher.update(stem.as_bytes());
        }
    } else {
        hasher.update(b"\0body:");
        hasher.update(body.as_bytes());
        if !media_stems.is_empty() {
            hasher.update(b"\0media:");
            for stem in media_stems {
                hasher.update(b"\0");
                hasher.update(stem.as_bytes());
            }
        }
    }
    format!(
        "meta-v1:{}:{}:{}",
        platform.as_str(),
        record_type_name(record_type),
        hex::encode(hasher.finalize())
    )
}

/// Versioned revision identity: the logical identity plus the normalized text.
fn revision_content_id(
    platform: ArchivePlatform,
    record_type: RecordType,
    created_at: Option<DateTime<Utc>>,
    body: &str,
    media_stems: &[String],
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"ghostpost.meta.revision.v1\0");
    hasher.update(platform.as_str().as_bytes());
    hasher.update(b"\0");
    hasher.update(record_type_name(record_type).as_bytes());
    hasher.update(b"\0");
    match created_at {
        Some(date) => {
            hasher.update(b"date:");
            hasher.update(date.to_rfc3339_opts(SecondsFormat::Secs, true).as_bytes());
        }
        None => hasher.update(b"date:none"),
    }
    if !media_stems.is_empty() {
        hasher.update(b"\0media:");
        for stem in media_stems {
            hasher.update(b"\0");
            hasher.update(stem.as_bytes());
        }
    }
    hasher.update(b"\0body:");
    hasher.update(body.as_bytes());
    format!(
        "meta-v1:{}:{}:{}",
        platform.as_str(),
        record_type_name(record_type),
        hex::encode(hasher.finalize())
    )
}

fn build_record(
    platform: ArchivePlatform,
    import_id: Uuid,
    family: FormatFamily,
    source_file: &str,
    ordinal: u64,
    record_type: RecordType,
    raw_body: &str,
    created_at: Option<DateTime<Utc>>,
    media_stems: &[String],
) -> Result<Option<NormalizedArchiveRecord>, ImportError> {
    let body = normalize_text(raw_body)?;
    if !nonblank(&body) {
        return Ok(None);
    }
    let logical_id = logical_content_id(platform, record_type, created_at, &body, media_stems);
    let revision_id = revision_content_id(platform, record_type, created_at, &body, media_stems);
    Ok(Some(NormalizedArchiveRecord {
        schema_version: 1,
        import_id,
        platform,
        source_logical_id: logical_id,
        source_revision_id: revision_id,
        record_type,
        text_format: TextFormat::Standard,
        authorship: Authorship::OwnerAuthored,
        state: ContentState::Active,
        created_at,
        title: None,
        body: Some(body),
        source_url: None,
        parent_source_id: None,
        quoted_source_id: None,
        relation_confidence: RelationConfidence::None,
        text_truncated: false,
        provenance: RecordProvenance {
            source_file: source_file.to_owned(),
            source_ordinal: ordinal,
            format_family: family,
            format_confidence: FormatConfidence::Compatible,
        },
    }))
}

fn instagram_comment_texts(value: &Value) -> Vec<(String, Option<DateTime<Utc>>)> {
    let mut out = Vec::new();
    if let Some(map) = value.get("string_map_data").and_then(Value::as_object) {
        let mut text = None;
        for (key, entry) in map {
            if key.trim().eq_ignore_ascii_case("comment") {
                if let Some(value) = entry
                    .get("value")
                    .and_then(Value::as_str)
                    .filter(|value| nonblank(value))
                {
                    text = Some(value.to_owned());
                    break;
                }
            }
        }
        if let Some(text) = text {
            let mut time = None;
            for (_, entry) in map {
                if let Some(value) = entry.get("timestamp").and_then(timestamp_seconds) {
                    time = Some(time.map_or(value, |current: DateTime<Utc>| current.max(value)));
                }
            }
            if time.is_none() {
                time = timestamp_field_any(value);
            }
            out.push((text, time));
        }
    }
    if let Some(list) = value.get("string_list_data").and_then(Value::as_array) {
        for item in list {
            if let Some(text) = item
                .get("value")
                .and_then(Value::as_str)
                .filter(|value| nonblank(value))
            {
                let time = item
                    .get("timestamp")
                    .and_then(timestamp_seconds)
                    .or_else(|| timestamp_field_any(value));
                out.push((text.to_owned(), time));
                break;
            }
        }
    }
    if out.is_empty() {
        if let Some(text) = value
            .get("comment")
            .and_then(Value::as_str)
            .filter(|value| nonblank(value))
        {
            out.push((text.to_owned(), timestamp_field_any(value)));
        }
    }
    out
}

fn facebook_post_text(value: &Value) -> Option<&str> {
    if let Some(data) = value.get("data").and_then(Value::as_array) {
        for entry in data {
            if let Some(text) = entry
                .get("post")
                .and_then(Value::as_str)
                .filter(|text| nonblank(text))
            {
                return Some(text);
            }
        }
    }
    value
        .get("post")
        .and_then(Value::as_str)
        .filter(|text| nonblank(text))
}

fn facebook_comment_texts(value: &Value) -> Vec<(String, Option<DateTime<Utc>>)> {
    let mut out = Vec::new();
    if let Some(data) = value.get("data").and_then(Value::as_array) {
        for entry in data {
            let Some(comment) = entry.get("comment") else {
                continue;
            };
            match comment {
                Value::Object(object) => {
                    if let Some(text) = object
                        .get("comment")
                        .and_then(Value::as_str)
                        .filter(|text| nonblank(text))
                    {
                        let time = object
                            .get("timestamp")
                            .and_then(timestamp_seconds)
                            .or_else(|| timestamp_field_any(entry))
                            .or_else(|| timestamp_field_any(value));
                        out.push((text.to_owned(), time));
                    }
                }
                Value::String(text) if nonblank(text) => {
                    let time = timestamp_field_any(entry).or_else(|| timestamp_field_any(value));
                    out.push((text.to_owned(), time));
                }
                _ => {}
            }
        }
    }
    if out.is_empty() {
        if let Some(labels) = value.get("label_values").and_then(Value::as_array) {
            for entry in labels {
                let label = entry.get("label").and_then(Value::as_str).unwrap_or("");
                if !label.trim().eq_ignore_ascii_case("comment") {
                    continue;
                }
                if let Some(text) = entry
                    .get("value")
                    .and_then(Value::as_str)
                    .filter(|text| nonblank(text))
                {
                    out.push((text.to_owned(), timestamp_field_any(value)));
                    break;
                }
            }
        }
    }
    if out.is_empty() {
        if let Some(text) = value
            .get("comment")
            .and_then(Value::as_str)
            .filter(|text| nonblank(text))
        {
            out.push((text.to_owned(), timestamp_field_any(value)));
        }
    }
    out
}

fn element_is_recognized(kind: MetaFileKind, value: &Value) -> bool {
    match kind {
        MetaFileKind::InstagramPosts
        | MetaFileKind::InstagramArchivedPosts
        | MetaFileKind::InstagramStories
        | MetaFileKind::InstagramReels => {
            value.get("title").is_some_and(Value::is_string)
                || value.get("label_values").is_some_and(Value::is_array)
                || value.get("media").is_some_and(Value::is_array)
                || value.get("uri").is_some_and(Value::is_string)
                || value.get("creation_timestamp").is_some()
                || value.get("timestamp").is_some()
                || value.get("timestamp_ms").is_some()
        }
        MetaFileKind::InstagramComments => {
            value.get("string_map_data").is_some_and(Value::is_object)
                || value.get("string_list_data").is_some_and(Value::is_array)
                || value.get("comment").is_some_and(Value::is_string)
        }
        MetaFileKind::FacebookPosts | MetaFileKind::FacebookGroupPosts => {
            value.get("data").is_some_and(Value::is_array)
                || value.get("post").is_some_and(Value::is_string)
                || value.get("attachments").is_some_and(Value::is_array)
                || value.get("title").is_some_and(Value::is_string)
                || value.get("timestamp").is_some()
                || value.get("creation_timestamp").is_some()
        }
        MetaFileKind::FacebookComments | MetaFileKind::FacebookGroupComments => {
            value.get("data").is_some_and(Value::is_array)
                || value.get("label_values").is_some_and(Value::is_array)
                || value.get("comment").is_some_and(Value::is_string)
                || value.get("string_map_data").is_some_and(Value::is_object)
        }
    }
}

fn emit_element(
    value: &Value,
    kind: MetaFileKind,
    import_id: Uuid,
    family: FormatFamily,
    source_file: &str,
    ordinal: u64,
    emit: &mut dyn FnMut(NormalizedArchiveRecord) -> Result<(), ImportError>,
) -> Result<(usize, bool), ImportError> {
    if !value.is_object() {
        return Ok((0, false));
    }
    let recognized = element_is_recognized(kind, value);
    let media_stems = identity_media_stems(value);
    let platform = kind.platform();
    let mut emitted = 0usize;
    let mut emit_record = |record_type: RecordType,
                           raw_body: &str,
                           created_at: Option<DateTime<Utc>>|
     -> Result<(), ImportError> {
        if let Some(record) = build_record(
            platform,
            import_id,
            family,
            source_file,
            ordinal,
            record_type,
            raw_body,
            created_at,
            &media_stems,
        )? {
            emit(record)?;
            emitted += 1;
        }
        Ok(())
    };
    match kind {
        MetaFileKind::InstagramPosts
        | MetaFileKind::InstagramArchivedPosts
        | MetaFileKind::InstagramStories
        | MetaFileKind::InstagramReels => {
            if let Some(caption) = instagram_caption(value) {
                let created_at = instagram_created_at(value);
                emit_record(RecordType::Post, &caption, created_at)?;
            }
        }
        MetaFileKind::InstagramComments => {
            let comments = instagram_comment_texts(value);
            for (text, time) in comments {
                emit_record(RecordType::Comment, &text, time)?;
            }
        }
        MetaFileKind::FacebookPosts => {
            if let Some(text) = facebook_post_text(value) {
                let created_at = timestamp_field_any(value);
                emit_record(RecordType::Post, text, created_at)?;
            }
        }
        MetaFileKind::FacebookGroupPosts => {
            if let Some(text) = facebook_post_text(value) {
                let created_at = timestamp_field_any(value);
                emit_record(RecordType::Post, text, created_at)?;
            }
            for (text, time) in facebook_comment_texts(value) {
                emit_record(RecordType::Comment, &text, time)?;
            }
        }
        MetaFileKind::FacebookComments | MetaFileKind::FacebookGroupComments => {
            let comments = facebook_comment_texts(value);
            for (text, time) in comments {
                emit_record(RecordType::Comment, &text, time)?;
            }
        }
    }
    Ok((emitted, recognized))
}

/// Parses one selected Meta JSON file, emitting normalized records in document
/// order. Returns the number emitted; files with only blank/media records emit
/// zero records without failing.
pub fn parse_file<R: Read>(
    reader: R,
    platform: ArchivePlatform,
    source_file: &str,
    import_id: Uuid,
    family: FormatFamily,
    emit: &mut dyn FnMut(NormalizedArchiveRecord) -> Result<(), ImportError>,
) -> Result<usize, ImportError> {
    let Some(found) = classify_file(source_file) else {
        return Ok(0);
    };
    if found.kind.platform() != platform {
        return Ok(0);
    }
    let mut ordinal = 0u64;
    let mut emitted = 0usize;
    let mut recognized = 0usize;
    let stream = MetaStream::new(reader);
    stream.parse(|value| {
        ordinal = ordinal.saturating_add(1);
        if ordinal as usize > MAX_NORMALIZED_RECORDS {
            return Err(ImportErrorCode::ResourceLimit.into());
        }
        let (count, is_recognized) = emit_element(
            &value,
            found.kind,
            import_id,
            family,
            source_file,
            ordinal,
            emit,
        )?;
        if is_recognized {
            recognized += 1;
        }
        emitted = emitted.saturating_add(count);
        if emitted > MAX_NORMALIZED_RECORDS {
            return Err(ImportErrorCode::ResourceLimit.into());
        }
        Ok(())
    })?;
    if ordinal > 0 && recognized == 0 {
        return Err(ImportErrorCode::InvalidSchema.into());
    }
    Ok(emitted)
}
