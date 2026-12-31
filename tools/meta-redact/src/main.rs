//! Local Meta export redaction tool.
//!
//! Reads one or more raw Meta JSON export ZIPs (Instagram and/or Facebook),
//! keeps only parser-relevant allowlisted JSON files, replaces every string
//! value and unknown object key with per-run keyed pseudonyms, maps plausible
//! timestamps to synthetic ordered values with a random start and random gaps,
//! replaces other numbers, samples one record per distinct shape, and writes a
//! small redacted ZIP, a draft provenance manifest, and a short summary.
//!
//! No network access. Raw entries are never extracted to disk. Excluded files
//! are never decompressed. Errors never include raw values or entry names.

use clap::Parser;
use hmac::{Hmac, Mac};
use rand::RngCore;
use serde::de::{MapAccess, SeqAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Number;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Cursor, Read, Write};
use std::path::{Path, PathBuf};
use unicode_normalization::UnicodeNormalization;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipArchive, ZipWriter};

type HmacSha256 = Hmac<Sha256>;

const MAX_INPUT_ZIP_BYTES: u64 = 8 * 1024 * 1024 * 1024;
const MAX_TOTAL_INPUT_BYTES: u64 = 16 * 1024 * 1024 * 1024;
const MAX_ZIP_ENTRIES_TOTAL: usize = 200_000;
const MAX_KEPT_FILE_BYTES: u64 = 128 * 1024 * 1024;
const MAX_TOTAL_KEPT_BYTES: u64 = 512 * 1024 * 1024;
const MAX_OUTPUT_ZIP_BYTES: u64 = 16 * 1024 * 1024;
const MAX_OUTPUT_JSON_BYTES: usize = 8 * 1024 * 1024;
const MAX_JSON_DEPTH: usize = 64;
const MAX_JSON_STRING_BYTES: usize = 1_048_576;
const MAX_REDACTED_TEXT_CHARS: usize = 8_192;
const MAX_SHARDS_PER_NUMBERED_FAMILY: usize = 2;
const MAX_PATH_SEGMENTS: usize = 12;

const KNOWN_LABEL_VALUES: &[&str] = &["Caption", "Comment"];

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

const REDACTION_TRANSFORM_DESCRIPTION: &str = "Per-run keyed HMAC-SHA256 pseudonymization of every string value and unknown object key; plausible timestamps that survive sampling mapped across the run to synthetic ordered values with a random synthetic start and random gaps unrelated to the originals (seconds/milliseconds correspondence and numeric type preserved; implausible and zero sentinels stay 0; mapping not recorded); non-timestamp numbers pseudonymized; known schema keys and structural constants pass through; one sample record per distinct shape; fresh ZIP metadata with fixed timestamps and no comments or extra fields; allowlisted paths only; self-check verifies no raw input string remains.";

const CATEGORY_LABELS: &[&str] = &[
    "posts",
    "archived_posts",
    "stories",
    "reels",
    "comments",
    "groups",
];

const KNOWN_SCHEMA_KEYS: &[&str] = &[
    "id",
    "timestamp",
    "timestamp_ms",
    "creation_timestamp",
    "update_timestamp",
    "backdated_timestamp",
    "upload_timestamp",
    "taken_timestamp",
    "modified_timestamp",
    "title",
    "description",
    "media",
    "uri",
    "media_metadata",
    "photo_metadata",
    "video_metadata",
    "exif_data",
    "latitude",
    "longitude",
    "date_time_original",
    "upload_ip",
    "data",
    "post",
    "attachments",
    "text",
    "external_context",
    "name",
    "url",
    "place",
    "coordinate",
    "address",
    "tags",
    "string_map_data",
    "string_list_data",
    "value",
    "href",
    "media_owner",
    "comment",
    "author",
    "media_list_data",
    "Comment",
    "Time",
    "Media Owner",
    "Comment Author",
    "comment_author",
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
    "other_photos_v2",
    "videos_v2",
    "lasso_videos_v2",
    "photos",
    "fbid",
    "label_values",
    "label",
    "message",
    "type",
    "media_type",
    "group",
    "group_name",
    "group_id",
    "post_id",
    "comment_id",
    "members",
    "member",
    "participants",
    "sender_name",
    "content",
    "videos",
    "gifs",
    "audio_files",
    "sticker",
    "reactions",
    "share",
    "link",
    "share_text",
    "is_unsent",
    "is_still_participant",
    "thread_type",
    "magic_words",
];

const PATH_CONSTANTS: &[&str] = &[
    "your_instagram_activity",
    "your_facebook_activity",
    "media",
    "content",
    "comments",
    "comments_and_reactions",
    "groups",
    "posts",
    "posts.json",
    "posts_",
    "igtv_videos.json",
    "igtv_videos_",
    "stories.json",
    "reels.json",
    "archived_posts.json",
    "reels_comments.json",
    "comments.json",
    "post_comments.json",
    "post_comments_",
    "group_posts_and_comments.json",
    "your_comments_in_groups.json",
    "status_updates.json",
    "posts_on_other_pages_and_profiles.json",
    "your_posts__check_ins__photos_and_videos.json",
    "your_posts__check_ins__photos_and_videos_",
    "your_posts.json",
    "your_posts_",
    "export-root",
    "unknown_key_",
];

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

const MANIFEST_KEYS: &[&str] = &[
    "family",
    "families",
    "fixture",
    "fixtureSha256",
    "exportGenerationDate",
    "observedPaths",
    "observedWrappers",
    "redactionTransform",
    "approvedForProduction",
    "unknownShapes",
    "unrecognizedJsonCounts",
    "missingCategories",
    "file",
    "paths",
    "InstagramJson",
    "FacebookJson",
    "MetaCombinedJson",
    "TBD",
    "false",
    "true",
];

const SUMMARY_FIXED_WORDS: &[&str] = &[
    "Redacted",
    "Meta",
    "export",
    "written",
    "files",
    "kept",
    "sampled",
    "records",
    "families",
    "unknown",
    "key",
    "shapes",
    "manifest",
    "approvedForProduction",
    "self-check",
    "passed",
    "Review",
    "by",
    "eye",
    "before",
    "sharing",
    "or",
    "committing",
    "Draft",
    "HTML",
    "ignored",
    "JSON",
    "used",
];

#[derive(Debug, Clone)]
struct ToolError {
    message: &'static str,
}

impl ToolError {
    fn new(message: &'static str) -> Self {
        Self { message }
    }
}

impl fmt::Display for ToolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message)
    }
}

impl std::error::Error for ToolError {}

type Result<T, E = ToolError> = std::result::Result<T, E>;

#[derive(Parser, Debug)]
#[command(
    name = "redact-meta-export",
    about = "Redact a raw Meta JSON export ZIP (Instagram/Facebook) for fixture use"
)]
struct Args {
    /// Output redacted ZIP path (must not exist).
    #[arg(long, short)]
    output: PathBuf,

    /// Draft manifest path (default: <output>.manifest.json).
    #[arg(long)]
    manifest: Option<PathBuf>,

    /// Allow writing output inside a git repository.
    #[arg(long)]
    allow_inside_repo: bool,

    /// Print unrecognized JSON file paths to the terminal only (may contain personal data).
    #[arg(long)]
    list_unrecognized: bool,

    /// One or more raw Meta export ZIPs (parts are merged).
    #[arg(required = true, value_name = "INPUT_ZIP")]
    inputs: Vec<PathBuf>,
}

#[derive(Debug, Clone, PartialEq)]
enum OrderedValue {
    Null,
    Bool(bool),
    Number(Number),
    String(String),
    Array(Vec<OrderedValue>),
    Object(Vec<(String, OrderedValue)>),
}

impl Serialize for OrderedValue {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match self {
            OrderedValue::Null => serializer.serialize_unit(),
            OrderedValue::Bool(value) => serializer.serialize_bool(*value),
            OrderedValue::Number(value) => value.serialize(serializer),
            OrderedValue::String(value) => serializer.serialize_str(value),
            OrderedValue::Array(values) => {
                use serde::ser::SerializeSeq;
                let mut seq = serializer.serialize_seq(Some(values.len()))?;
                for value in values {
                    seq.serialize_element(value)?;
                }
                seq.end()
            }
            OrderedValue::Object(entries) => {
                let mut map = serializer.serialize_map(Some(entries.len()))?;
                for (key, value) in entries {
                    map.serialize_entry(key, value)?;
                }
                map.end()
            }
        }
    }
}

impl<'de> Deserialize<'de> for OrderedValue {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct ValueVisitor;

        impl<'de> Visitor<'de> for ValueVisitor {
            type Value = OrderedValue;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a JSON value")
            }

            fn visit_bool<E>(self, value: bool) -> std::result::Result<Self::Value, E> {
                Ok(OrderedValue::Bool(value))
            }

            fn visit_i64<E>(self, value: i64) -> std::result::Result<Self::Value, E> {
                Ok(OrderedValue::Number(Number::from(value)))
            }

            fn visit_u64<E>(self, value: u64) -> std::result::Result<Self::Value, E> {
                Ok(OrderedValue::Number(Number::from(value)))
            }

            fn visit_f64<E: serde::de::Error>(
                self,
                value: f64,
            ) -> std::result::Result<Self::Value, E> {
                match Number::from_f64(value) {
                    Some(number) => Ok(OrderedValue::Number(number)),
                    None => Err(serde::de::Error::custom("non-finite JSON number")),
                }
            }

            fn visit_str<E>(self, value: &str) -> std::result::Result<Self::Value, E> {
                Ok(OrderedValue::String(value.to_owned()))
            }

            fn visit_string<E>(self, value: String) -> std::result::Result<Self::Value, E> {
                Ok(OrderedValue::String(value))
            }

            fn visit_none<E>(self) -> std::result::Result<Self::Value, E> {
                Ok(OrderedValue::Null)
            }

            fn visit_unit<E>(self) -> std::result::Result<Self::Value, E> {
                Ok(OrderedValue::Null)
            }

            fn visit_seq<A>(self, mut seq: A) -> std::result::Result<Self::Value, A::Error>
            where
                A: SeqAccess<'de>,
            {
                let mut values = Vec::new();
                while let Some(value) = seq.next_element::<OrderedValue>()? {
                    values.push(value);
                }
                Ok(OrderedValue::Array(values))
            }

            fn visit_map<A>(self, mut map: A) -> std::result::Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut entries = Vec::new();
                while let Some(key) = map.next_key::<String>()? {
                    let value = map.next_value::<OrderedValue>()?;
                    entries.push((key, value));
                }
                Ok(OrderedValue::Object(entries))
            }
        }

        deserializer.deserialize_any(ValueVisitor)
    }
}

fn validate_json_limits(value: &OrderedValue, depth: usize) -> Result<()> {
    if depth > MAX_JSON_DEPTH {
        return Err(ToolError::new("kept JSON exceeds nesting limit"));
    }
    match value {
        OrderedValue::String(text) => {
            if text.len() > MAX_JSON_STRING_BYTES {
                return Err(ToolError::new("kept JSON contains an oversized string"));
            }
        }
        OrderedValue::Array(values) => {
            for value in values {
                validate_json_limits(value, depth + 1)?;
            }
        }
        OrderedValue::Object(entries) => {
            for (key, value) in entries {
                if key.len() > MAX_JSON_STRING_BYTES {
                    return Err(ToolError::new("kept JSON contains an oversized key"));
                }
                validate_json_limits(value, depth + 1)?;
            }
        }
        _ => {}
    }
    Ok(())
}

struct LimitedReader<R> {
    inner: R,
    remaining: u64,
}

impl<R: Read> LimitedReader<R> {
    fn new(inner: R, limit: u64) -> Self {
        Self {
            inner,
            remaining: limit,
        }
    }
}

impl<R: Read> Read for LimitedReader<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.remaining == 0 {
            let mut probe = [0u8; 1];
            let read = self.inner.read(&mut probe)?;
            if read > 0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "entry exceeds limit",
                ));
            }
            return Ok(0);
        }
        let max = buffer.len().min(self.remaining as usize);
        let read = self.inner.read(&mut buffer[..max])?;
        self.remaining = self.remaining.saturating_sub(read as u64);
        Ok(read)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Family {
    Instagram,
    Facebook,
}

impl Family {
    fn manifest_family(self) -> &'static str {
        match self {
            Family::Instagram => "InstagramJson",
            Family::Facebook => "FacebookJson",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum FileKind {
    InstagramPosts,
    InstagramStories,
    InstagramReels,
    InstagramArchivedPosts,
    InstagramComments,
    FacebookPosts,
    FacebookComments,
    FacebookGroupPosts,
    FacebookGroupComments,
}

#[derive(Debug, Clone)]
struct CandidateFile {
    input_idx: usize,
    entry_idx: usize,
    canonical_path: String,
    prefix: Vec<String>,
    family: Family,
    kind: FileKind,
    size: u64,
    shard_number: Option<u32>,
}

#[derive(Debug, Clone)]
struct SelectedFile {
    input_idx: usize,
    entry_idx: usize,
    canonical_path: String,
    output_path: String,
    family: Family,
    kind: FileKind,
}

struct RedactionContext {
    key: [u8; 32],
    timestamp_map: HashMap<TimestampKey, i64>,
    unknown_keys: HashMap<String, String>,
    unknown_counter: usize,
    root_prefixes: HashMap<Vec<String>, String>,
    root_counter: usize,
}

impl RedactionContext {
    fn new() -> Self {
        let mut key = [0u8; 32];
        rand::rng().fill_bytes(&mut key);
        Self {
            key,
            timestamp_map: HashMap::new(),
            unknown_keys: HashMap::new(),
            unknown_counter: 0,
            root_prefixes: HashMap::new(),
            root_counter: 0,
        }
    }

    fn set_timestamp_map(&mut self, timestamp_map: HashMap<TimestampKey, i64>) {
        self.timestamp_map = timestamp_map;
    }

    fn hmac_bytes(&self, domain: &[u8], data: &[u8], counter: u64) -> [u8; 32] {
        let mut mac = HmacSha256::new_from_slice(&self.key).expect("hmac key");
        mac.update(domain);
        mac.update(&counter.to_le_bytes());
        mac.update(data);
        let out = mac.finalize().into_bytes();
        let mut bytes = [0u8; 32];
        bytes.copy_from_slice(&out);
        bytes
    }

    fn root_name(&mut self, prefix: &[String]) -> Option<String> {
        if prefix.is_empty() {
            return None;
        }
        if let Some(existing) = self.root_prefixes.get(prefix) {
            return Some(existing.clone());
        }
        self.root_counter += 1;
        let name = if self.root_counter == 1 {
            "export-root".to_owned()
        } else {
            format!("export-root-{}", self.root_counter)
        };
        self.root_prefixes.insert(prefix.to_vec(), name.clone());
        Some(name)
    }

    fn sanitize_key(
        &mut self,
        raw: &str,
        path: &str,
        unknown_paths: &mut BTreeSet<String>,
    ) -> String {
        if KNOWN_SCHEMA_KEYS.contains(&raw) {
            return raw.to_owned();
        }
        let placeholder = if let Some(existing) = self.unknown_keys.get(raw) {
            existing.clone()
        } else {
            self.unknown_counter += 1;
            let placeholder = format!("unknown_key_{}", self.unknown_counter);
            self.unknown_keys
                .insert(raw.to_owned(), placeholder.clone());
            placeholder
        };
        unknown_paths.insert(format!("{path}.unknown_key"));
        placeholder
    }

    fn pseudonym_uri(&self, value: &str) -> String {
        match media_reference_stem(value) {
            Some(stem) => self.pseudonym_string(&stem),
            None => String::new(),
        }
    }

    fn pseudonym_string(&self, value: &str) -> String {
        if value.is_empty() {
            return String::new();
        }
        if value.chars().all(|character| character.is_whitespace()) {
            return if value.contains('\n') || value.contains('\r') {
                "\n".to_owned()
            } else {
                " ".to_owned()
            };
        }
        let original_len = value.chars().count();
        let mojibake = looks_mojibake(value);
        let has_newline = value.contains('\n') || value.contains('\r');
        let newline_count = if !has_newline {
            0
        } else if value.matches(['\n', '\r']).count() > 1 {
            2
        } else {
            1
        };
        let tag = self.hmac_bytes(b"str", value.as_bytes(), 0);
        let target_len = target_text_len(original_len, &tag);
        let target_len = if has_newline && target_len < 2 {
            2
        } else {
            target_len
        };
        let mut stream = Vec::with_capacity(target_len);
        let mut counter = 0u64;
        while stream.len() < target_len {
            let block = self.hmac_bytes(b"str", value.as_bytes(), counter);
            stream.extend_from_slice(&block);
            counter += 1;
        }
        let mut output = String::with_capacity(target_len);
        let mut stream_index = 0usize;
        let break_step = if newline_count > 0 {
            (target_len / (newline_count + 1)).max(1)
        } else {
            usize::MAX
        };
        for index in 0..target_len {
            if newline_count > 0
                && index > 0
                && index % break_step == 0
                && output.matches('\n').count() < newline_count
            {
                output.push('\n');
                continue;
            }
            let byte = stream[stream_index];
            stream_index += 1;
            if byte % 5 == 0 {
                output.push(' ');
            } else {
                // Consonants only: synthetic text cannot accidentally contain
                // common vowel-bearing words or identifiers from the input.
                output.push(b"bcdfghjklmnpqrstvwxyz"[(byte as usize) % 21] as char);
            }
        }
        if !output.chars().any(|character| !character.is_whitespace()) {
            let mut chars_out: Vec<char> = output.chars().collect();
            if chars_out.is_empty() {
                chars_out.push('b');
            } else {
                chars_out[0] = 'b';
            }
            output = chars_out.into_iter().collect();
        }
        if mojibake {
            let mut chars_out: Vec<char> = output.chars().collect();
            if let Some(first) = chars_out
                .iter()
                .position(|character| !character.is_whitespace())
            {
                chars_out[first] = 'Ã';
                if first + 1 < chars_out.len() {
                    chars_out[first + 1] = '©';
                } else {
                    chars_out.push('©');
                }
                output = chars_out.into_iter().collect();
            }
        }
        if output == value {
            let mut chars_out: Vec<char> = output.chars().collect();
            let marker = if mojibake {
                output
                    .chars()
                    .position(|character| !character.is_whitespace())
            } else {
                None
            };
            let mut changed = false;
            for (index, character) in chars_out.iter_mut().enumerate() {
                if character.is_whitespace() {
                    continue;
                }
                if marker.is_some_and(|marker| index == marker || index == marker + 1) {
                    continue;
                }
                *character = if *character == 'b' { 'c' } else { 'b' };
                changed = true;
                break;
            }
            if !changed {
                chars_out.push('b');
            }
            output = chars_out.into_iter().collect();
        }
        output
    }

    fn pseudonym_number(&self, value: &Number) -> Number {
        let kind = if value.is_u64() {
            "u"
        } else if value.is_i64() {
            "i"
        } else {
            "f"
        };
        let text = value.to_string();
        let mut data = Vec::with_capacity(kind.len() + 1 + text.len());
        data.extend_from_slice(kind.as_bytes());
        data.push(0);
        data.extend_from_slice(text.as_bytes());
        let tag = self.hmac_bytes(b"num", &data, 0);
        let raw = u64::from_le_bytes(tag[0..8].try_into().expect("hmac bytes"));
        if value.is_u64() {
            let replacement = 1 + raw % 999_999_999;
            if value.as_u64() == Some(replacement) {
                Number::from(replacement + 1)
            } else {
                Number::from(replacement)
            }
        } else if value.is_i64() {
            let magnitude = (1 + raw % 999_999_999) as i64;
            let negative = value.as_i64().unwrap_or(0) < 0;
            let replacement = if negative { -magnitude } else { magnitude };
            if value.as_i64() == Some(replacement) {
                Number::from(replacement + 1)
            } else {
                Number::from(replacement)
            }
        } else {
            let magnitude = ((raw % 1_000_000) as f64) / 1000.0;
            let negative = value.as_f64().unwrap_or(0.0) < 0.0;
            let replacement = if negative { -magnitude } else { magnitude };
            Number::from_f64(replacement).unwrap_or_else(|| Number::from(0))
        }
    }

    fn map_timestamp(&self, value: &Number, unit: TimestampUnit) -> Number {
        let Some(canonical) = timestamp_canonical_key(value, unit) else {
            return Number::from(0);
        };
        let Some(synthetic_ms) = self.timestamp_map.get(&canonical).copied() else {
            return Number::from(0);
        };
        if value.is_f64() {
            let synthetic = match unit {
                TimestampUnit::Seconds => synthetic_ms as f64 / 1000.0,
                TimestampUnit::Milliseconds => synthetic_ms as f64,
            };
            Number::from_f64(synthetic).unwrap_or_else(|| Number::from(0))
        } else {
            let synthetic = match unit {
                TimestampUnit::Seconds => synthetic_ms / 1000,
                TimestampUnit::Milliseconds => synthetic_ms,
            };
            Number::from(synthetic as u64)
        }
    }

    fn sanitize_value(
        &mut self,
        value: OrderedValue,
        path: &str,
        field_hint: Option<&str>,
        unknown_paths: &mut BTreeSet<String>,
    ) -> OrderedValue {
        match value {
            OrderedValue::Null => OrderedValue::Null,
            OrderedValue::Bool(value) => OrderedValue::Bool(value),
            OrderedValue::Number(number) => {
                if let Some(unit) = field_hint.and_then(timestamp_unit) {
                    OrderedValue::Number(self.map_timestamp(&number, unit))
                } else if field_hint.is_some_and(|key| {
                    matches!(key.to_ascii_lowercase().as_str(), "latitude" | "longitude")
                }) {
                    OrderedValue::Number(Number::from_f64(0.0).unwrap_or_else(|| Number::from(0)))
                } else {
                    OrderedValue::Number(self.pseudonym_number(&number))
                }
            }
            OrderedValue::String(value) => OrderedValue::String(self.pseudonym_string(&value)),
            OrderedValue::Array(values) => {
                let child_path = format!("{path}[]");
                let mut seen_shapes = HashSet::new();
                let mut sanitized = Vec::new();
                for value in values {
                    let value = self.sanitize_value(value, &child_path, None, unknown_paths);
                    let signature = shape_signature(&value);
                    if seen_shapes.insert(signature) {
                        sanitized.push(value);
                    }
                }
                OrderedValue::Array(sanitized)
            }
            OrderedValue::Object(entries) => {
                let mut sanitized = Vec::with_capacity(entries.len());
                for (raw_key, value) in entries {
                    let key = self.sanitize_key(&raw_key, path, unknown_paths);
                    let child_path = format!("{path}.{key}");
                    let preserve_label = raw_key == "label"
                        && matches!(
                            &value,
                            OrderedValue::String(text) if KNOWN_LABEL_VALUES.contains(&text.as_str())
                        );
                    let value = if preserve_label {
                        value
                    } else if raw_key == "uri" {
                        match value {
                            OrderedValue::String(text) => {
                                OrderedValue::String(self.pseudonym_uri(&text))
                            }
                            other => self.sanitize_value(
                                other,
                                &child_path,
                                Some(&raw_key),
                                unknown_paths,
                            ),
                        }
                    } else {
                        self.sanitize_value(value, &child_path, Some(&raw_key), unknown_paths)
                    };
                    sanitized.push((key, value));
                }
                OrderedValue::Object(sanitized)
            }
        }
    }

    fn sample_file(
        &mut self,
        value: OrderedValue,
        unknown_paths: &mut BTreeSet<String>,
    ) -> (OrderedValue, usize, BTreeSet<String>) {
        let mut wrappers = BTreeSet::new();
        match value {
            OrderedValue::Array(values) => {
                let (sampled, count) = self.sample_array(values, "root[]", unknown_paths);
                (OrderedValue::Array(sampled), count, wrappers)
            }
            OrderedValue::Object(entries) => {
                let mut sanitized = Vec::with_capacity(entries.len());
                let mut count = 0usize;
                for (raw_key, value) in entries {
                    let key = self.sanitize_key(&raw_key, "root", unknown_paths);
                    if WRAPPER_KEYS.contains(&raw_key.as_str()) {
                        wrappers.insert(raw_key.clone());
                    }
                    let child_path = format!("root.{key}");
                    let value = match value {
                        OrderedValue::Array(values) => {
                            let (sampled, sampled_count) = self.sample_array(
                                values,
                                &format!("{child_path}[]"),
                                unknown_paths,
                            );
                            count += sampled_count;
                            OrderedValue::Array(sampled)
                        }
                        other => {
                            self.sanitize_value(other, &child_path, Some(&raw_key), unknown_paths)
                        }
                    };
                    sanitized.push((key, value));
                }
                (OrderedValue::Object(sanitized), count, wrappers)
            }
            other => (
                self.sanitize_value(other, "root", None, unknown_paths),
                0,
                wrappers,
            ),
        }
    }

    fn sample_array(
        &mut self,
        values: Vec<OrderedValue>,
        path: &str,
        unknown_paths: &mut BTreeSet<String>,
    ) -> (Vec<OrderedValue>, usize) {
        let mut seen_shapes = HashSet::new();
        let mut sampled = Vec::new();
        for value in values {
            let sanitized = self.sanitize_value(value, path, None, unknown_paths);
            let signature = shape_signature(&sanitized);
            if seen_shapes.insert(signature) {
                sampled.push(sanitized);
            }
        }
        let count = sampled.len();
        (sampled, count)
    }
}

fn target_text_len(original: usize, tag: &[u8; 32]) -> usize {
    let raw = u32::from_le_bytes(tag[0..4].try_into().expect("hmac bytes")) as usize;
    let (low, high) = if original <= 8 {
        (1usize, 8usize)
    } else if original <= 32 {
        (9, 32)
    } else if original <= 80 {
        (33, 80)
    } else if original <= 500 {
        (81, 500)
    } else if original <= 2_000 {
        (501, 2_000)
    } else {
        (2_001, MAX_REDACTED_TEXT_CHARS)
    };
    low + (raw % (high - low + 1))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TimestampUnit {
    Seconds,
    Milliseconds,
}

fn timestamp_unit(key: &str) -> Option<TimestampUnit> {
    match key.to_ascii_lowercase().as_str() {
        "timestamp_ms" => Some(TimestampUnit::Milliseconds),
        "timestamp"
        | "creation_timestamp"
        | "update_timestamp"
        | "backdated_timestamp"
        | "upload_timestamp"
        | "taken_timestamp"
        | "modified_timestamp" => Some(TimestampUnit::Seconds),
        _ => None,
    }
}

fn timestamp_plausible_range(unit: TimestampUnit) -> (f64, f64) {
    match unit {
        TimestampUnit::Seconds => (1_000_000_000.0, 2_147_483_647.0),
        TimestampUnit::Milliseconds => (1_000_000_000_000.0, 2_147_483_647_000.0),
    }
}

fn pow10_i128(exponent: u32) -> Option<i128> {
    if exponent > 38 {
        return None;
    }
    let mut value = 1i128;
    for _ in 0..exponent {
        value = value.checked_mul(10)?;
    }
    Some(value)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct TimestampKey {
    numerator: i128,
    scale: u32,
}

impl TimestampKey {
    fn integer(milliseconds: i128) -> Self {
        Self {
            numerator: milliseconds,
            scale: 0,
        }
    }

    fn from_decimal(text: &str, multiply_by_1000: bool) -> Option<Self> {
        let (mantissa, exponent) = match text.find(['e', 'E']) {
            Some(index) => (&text[..index], text[index + 1..].parse::<i32>().ok()?),
            None => (text, 0),
        };
        if mantissa.starts_with('-') {
            return None;
        }
        let mantissa = mantissa.strip_prefix('+').unwrap_or(mantissa);
        let (whole, fraction) = match mantissa.split_once('.') {
            Some((whole, fraction)) => (whole, fraction),
            None => (mantissa, ""),
        };
        if (whole.is_empty() && fraction.is_empty())
            || !whole.bytes().all(|byte| byte.is_ascii_digit())
            || !fraction.bytes().all(|byte| byte.is_ascii_digit())
        {
            return None;
        }
        let digits = format!("{whole}{fraction}");
        let digits = digits.trim_start_matches('0');
        let mut numerator: i128 = if digits.is_empty() {
            0
        } else {
            digits.parse().ok()?
        };
        let mut scale: i32 = fraction.len() as i32 - exponent;
        if scale < 0 {
            numerator = numerator.checked_mul(pow10_i128((-scale) as u32)?)?;
            scale = 0;
        }
        if multiply_by_1000 {
            numerator = numerator.checked_mul(1000)?;
        }
        let mut scale = scale as u32;
        if scale > 38 {
            return None;
        }
        while scale > 0 && numerator % 10 == 0 {
            numerator /= 10;
            scale -= 1;
        }
        Some(Self { numerator, scale })
    }

    fn as_f64_milliseconds(self) -> f64 {
        self.numerator as f64 / 10f64.powi(self.scale as i32)
    }
}

impl Ord for TimestampKey {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        let max_scale = self.scale.max(other.scale);
        let lhs = pow10_i128(max_scale - self.scale)
            .and_then(|factor| self.numerator.checked_mul(factor));
        let rhs = pow10_i128(max_scale - other.scale)
            .and_then(|factor| other.numerator.checked_mul(factor));
        if let (Some(lhs), Some(rhs)) = (lhs, rhs) {
            return lhs.cmp(&rhs);
        }
        self.as_f64_milliseconds()
            .total_cmp(&other.as_f64_milliseconds())
            .then_with(|| (self.numerator, self.scale).cmp(&(other.numerator, other.scale)))
    }
}

impl PartialOrd for TimestampKey {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

fn timestamp_canonical_key(value: &Number, unit: TimestampUnit) -> Option<TimestampKey> {
    let raw = if let Some(raw) = value.as_u64() {
        raw as f64
    } else if let Some(raw) = value.as_i64() {
        if raw < 0 {
            return None;
        }
        raw as f64
    } else {
        let raw = value.as_f64()?;
        if !raw.is_finite() || raw < 0.0 {
            return None;
        }
        raw
    };
    let (min, max) = timestamp_plausible_range(unit);
    if !(min..max).contains(&raw) {
        return None;
    }
    if let Some(raw) = value.as_u64() {
        let milliseconds = match unit {
            TimestampUnit::Seconds => (raw as i128).checked_mul(1000)?,
            TimestampUnit::Milliseconds => raw as i128,
        };
        return Some(TimestampKey::integer(milliseconds));
    }
    if let Some(raw) = value.as_i64() {
        let milliseconds = match unit {
            TimestampUnit::Seconds => (raw as i128).checked_mul(1000)?,
            TimestampUnit::Milliseconds => raw as i128,
        };
        return Some(TimestampKey::integer(milliseconds));
    }
    TimestampKey::from_decimal(&value.to_string(), matches!(unit, TimestampUnit::Seconds))
}

fn build_timestamp_map(keys: &BTreeSet<TimestampKey>) -> HashMap<TimestampKey, i64> {
    let mut map = HashMap::new();
    if keys.is_empty() {
        return map;
    }
    let mut rng = rand::rng();
    let mut start_bytes = [0u8; 8];
    rng.fill_bytes(&mut start_bytes);
    let start_secs = 1_100_000_000i64 + (u64::from_le_bytes(start_bytes) % 200_000_000) as i64;
    let count = keys.len() as i64;
    let available = (2_147_483_647i64 - start_secs).max(1);
    let max_gap = (available / (count + 1)).clamp(1, 3_600);
    let mut current_secs = start_secs;
    for (index, key) in keys.iter().enumerate() {
        if index > 0 {
            let mut gap_bytes = [0u8; 8];
            rng.fill_bytes(&mut gap_bytes);
            let gap = 1 + (u64::from_le_bytes(gap_bytes) % max_gap as u64) as i64;
            current_secs = current_secs.saturating_add(gap);
        }
        loop {
            let synthetic_ms = current_secs.saturating_mul(1000);
            if keys.contains(&TimestampKey::integer(synthetic_ms as i128)) {
                current_secs = current_secs.saturating_add(1);
                continue;
            }
            map.insert(*key, synthetic_ms);
            break;
        }
    }
    map
}

fn collect_surviving_timestamps(value: &OrderedValue, keys: &mut BTreeSet<TimestampKey>) {
    match value {
        OrderedValue::Array(values) => {
            let mut seen_shapes = HashSet::new();
            for value in values {
                let signature = raw_shape_signature(value);
                if seen_shapes.insert(signature) {
                    collect_surviving_timestamps(value, keys);
                }
            }
        }
        OrderedValue::Object(entries) => {
            for (key, value) in entries {
                if let Some(unit) = timestamp_unit(key) {
                    if let OrderedValue::Number(number) = value {
                        if let Some(canonical) = timestamp_canonical_key(number, unit) {
                            keys.insert(canonical);
                        }
                    }
                }
                collect_surviving_timestamps(value, keys);
            }
        }
        _ => {}
    }
}

fn looks_mojibake(value: &str) -> bool {
    value
        .chars()
        .any(|character| matches!(character, 'Ã' | 'Â' | 'ð' | 'â' | 'Å'))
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

fn known_label_shape(key: &str, value: &OrderedValue) -> Option<String> {
    if key != "label" {
        return None;
    }
    let OrderedValue::String(text) = value else {
        return None;
    };
    KNOWN_LABEL_VALUES
        .contains(&text.as_str())
        .then(|| format!("known_label:{text}"))
}

fn shape_signature(value: &OrderedValue) -> String {
    match value {
        OrderedValue::Null => "null".to_owned(),
        OrderedValue::Bool(_) => "bool".to_owned(),
        OrderedValue::Number(number) => {
            if number.is_f64() {
                "num:float".to_owned()
            } else {
                "num:int".to_owned()
            }
        }
        OrderedValue::String(text) => {
            let mut flags = Vec::new();
            if text.is_empty() {
                flags.push("empty");
            } else if text.chars().all(|character| character.is_whitespace()) {
                flags.push("blank");
            } else {
                if text.contains('\n') || text.contains('\r') {
                    flags.push("newline");
                }
                if looks_mojibake(text) {
                    flags.push("mojibake");
                }
                let chars = text.chars().count();
                flags.push(if chars <= 80 {
                    "short"
                } else if chars <= 500 {
                    "medium"
                } else {
                    "long"
                });
            }
            format!("str:{}", flags.join("+"))
        }
        OrderedValue::Array(values) => {
            let len_bucket = if values.is_empty() {
                "0"
            } else if values.len() == 1 {
                "1"
            } else {
                "2+"
            };
            let mut element_shapes: Vec<String> = values.iter().map(shape_signature).collect();
            element_shapes.sort();
            element_shapes.dedup();
            format!("arr[{len_bucket}:{}]", element_shapes.join("|"))
        }
        OrderedValue::Object(entries) => {
            let mut parts: Vec<String> = entries
                .iter()
                .map(|(key, value)| {
                    let key_name = if key.starts_with("unknown_key_") {
                        "unknown_key"
                    } else {
                        key.as_str()
                    };
                    let value_shape =
                        known_label_shape(key, value).unwrap_or_else(|| shape_signature(value));
                    format!("{key_name}:{value_shape}")
                })
                .collect();
            parts.sort();
            format!("obj{{{}}}", parts.join(","))
        }
    }
}

fn number_shape(number: &Number) -> &'static str {
    if number.is_f64() {
        "num:float"
    } else {
        "num:int"
    }
}

fn raw_field_shape(key: &str, value: &OrderedValue) -> String {
    if key == "uri" {
        if let OrderedValue::String(text) = value {
            return match media_reference_stem(text) {
                Some(stem) => shape_signature(&OrderedValue::String(stem)),
                None => shape_signature(&OrderedValue::String(String::new())),
            };
        }
    }
    if let OrderedValue::Number(number) = value {
        if let Some(unit) = timestamp_unit(key) {
            if timestamp_canonical_key(number, unit).is_some() {
                return number_shape(number).to_owned();
            }
            return "num:int".to_owned();
        }
        if matches!(key.to_ascii_lowercase().as_str(), "latitude" | "longitude") {
            return "num:float".to_owned();
        }
        return number_shape(number).to_owned();
    }
    raw_shape_signature(value)
}

fn raw_shape_signature(value: &OrderedValue) -> String {
    match value {
        OrderedValue::Null => "null".to_owned(),
        OrderedValue::Bool(_) => "bool".to_owned(),
        OrderedValue::Number(number) => number_shape(number).to_owned(),
        OrderedValue::String(text) => {
            let mut flags = Vec::new();
            if text.is_empty() {
                flags.push("empty");
            } else if text.chars().all(|character| character.is_whitespace()) {
                flags.push("blank");
            } else {
                if text.contains('\n') || text.contains('\r') {
                    flags.push("newline");
                }
                if looks_mojibake(text) {
                    flags.push("mojibake");
                }
                let chars = text.chars().count();
                flags.push(if chars <= 80 {
                    "short"
                } else if chars <= 500 {
                    "medium"
                } else {
                    "long"
                });
            }
            format!("str:{}", flags.join("+"))
        }
        OrderedValue::Array(values) => {
            let mut element_shapes: Vec<String> = values.iter().map(raw_shape_signature).collect();
            element_shapes.sort();
            element_shapes.dedup();
            let len_bucket = if element_shapes.is_empty() {
                "0"
            } else if element_shapes.len() == 1 {
                "1"
            } else {
                "2+"
            };
            format!("arr[{len_bucket}:{}]", element_shapes.join("|"))
        }
        OrderedValue::Object(entries) => {
            let mut parts: Vec<String> = entries
                .iter()
                .map(|(key, value)| {
                    let key_name = if KNOWN_SCHEMA_KEYS.contains(&key.as_str()) {
                        key.as_str()
                    } else {
                        "unknown_key"
                    };
                    let value_shape = known_label_shape(key, value)
                        .unwrap_or_else(|| raw_field_shape(key, value));
                    format!("{key_name}:{value_shape}")
                })
                .collect();
            parts.sort();
            format!("obj{{{}}}", parts.join(","))
        }
    }
}

fn is_macos_metadata_path(segments: &[String]) -> bool {
    segments.iter().any(|segment| segment == "__MACOSX")
        || segments
            .last()
            .is_some_and(|segment| segment.starts_with("._"))
}

fn normalize_segments(name: &str) -> Option<Vec<String>> {
    if name.is_empty() || name.starts_with('/') || name.contains('\\') || name.contains('\0') {
        return None;
    }
    let mut segments = Vec::new();
    for segment in name.split('/') {
        if segment.is_empty() {
            continue;
        }
        if segment == "." || segment == ".." {
            return None;
        }
        segments.push(segment.to_owned());
    }
    if segments.is_empty() || segments.len() > MAX_PATH_SEGMENTS {
        return None;
    }
    Some(segments)
}

fn numbered(segment: &str, prefix: &str, suffix: &str) -> Option<u32> {
    let rest = segment.strip_prefix(prefix)?.strip_suffix(suffix)?;
    if rest.is_empty() || rest.len() > 4 || !rest.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let value: u32 = rest.parse().ok()?;
    (value > 0).then_some(value)
}

fn numbered_or_exact(file: &str, exact: &str, prefix: &str) -> Option<Option<u32>> {
    if file == exact {
        Some(None)
    } else {
        numbered(file, prefix, ".json").map(Some)
    }
}

fn instagram_media_file(file: &str) -> Option<(FileKind, Option<u32>)> {
    if let Some(shard) = numbered_or_exact(file, "posts.json", "posts_") {
        return Some((FileKind::InstagramPosts, shard));
    }
    if let Some(shard) = numbered_or_exact(file, "igtv_videos.json", "igtv_videos_") {
        return Some((FileKind::InstagramReels, shard));
    }
    match file {
        "archived_posts.json" => Some((FileKind::InstagramArchivedPosts, None)),
        "stories.json" => Some((FileKind::InstagramStories, None)),
        "reels.json" => Some((FileKind::InstagramReels, None)),
        _ => None,
    }
}

fn instagram_comments_file(file: &str) -> Option<(FileKind, Option<u32>)> {
    if let Some(shard) = numbered_or_exact(file, "post_comments.json", "post_comments_") {
        return Some((FileKind::InstagramComments, shard));
    }
    match file {
        "comments.json" | "reels_comments.json" => Some((FileKind::InstagramComments, None)),
        _ => None,
    }
}

fn facebook_posts_file(file: &str) -> Option<Option<u32>> {
    if file == "status_updates.json" || file == "posts_on_other_pages_and_profiles.json" {
        return Some(None);
    }
    if let Some(shard) = numbered_or_exact(
        file,
        "your_posts__check_ins__photos_and_videos.json",
        "your_posts__check_ins__photos_and_videos_",
    ) {
        return Some(shard);
    }
    numbered_or_exact(file, "your_posts.json", "your_posts_")
}

fn facebook_activity_file(middle: &str, file: &str) -> Option<(Family, FileKind, Option<u32>)> {
    match middle {
        "posts" => facebook_posts_file(file)
            .map(|shard| (Family::Facebook, FileKind::FacebookPosts, shard)),
        "comments_and_reactions" if file == "comments.json" => {
            Some((Family::Facebook, FileKind::FacebookComments, None))
        }
        "groups" => match file {
            "group_posts_and_comments.json" => {
                Some((Family::Facebook, FileKind::FacebookGroupPosts, None))
            }
            "your_comments_in_groups.json" => {
                Some((Family::Facebook, FileKind::FacebookGroupComments, None))
            }
            _ => None,
        },
        _ => None,
    }
}

fn match_suffix(suffix: &[String]) -> Option<(Family, FileKind, Option<u32>)> {
    let first = suffix.first()?.as_str();
    match first {
        "your_instagram_activity" if suffix.len() == 3 => match suffix[1].as_str() {
            "media" | "content" => instagram_media_file(&suffix[2])
                .map(|(kind, shard)| (Family::Instagram, kind, shard)),
            "comments" => instagram_comments_file(&suffix[2])
                .map(|(kind, shard)| (Family::Instagram, kind, shard)),
            _ => None,
        },
        "content" if suffix.len() == 2 => {
            instagram_media_file(&suffix[1]).map(|(kind, shard)| (Family::Instagram, kind, shard))
        }
        "comments" if suffix.len() == 2 => instagram_comments_file(&suffix[1])
            .map(|(kind, shard)| (Family::Instagram, kind, shard)),
        "your_facebook_activity" if suffix.len() == 3 => {
            facebook_activity_file(&suffix[1], &suffix[2])
        }
        "posts" if suffix.len() == 2 => facebook_posts_file(&suffix[1])
            .map(|shard| (Family::Facebook, FileKind::FacebookPosts, shard)),
        "comments_and_reactions" if suffix.len() == 2 && suffix[1] == "comments.json" => {
            Some((Family::Facebook, FileKind::FacebookComments, None))
        }
        "groups" if suffix.len() == 2 => match suffix[1].as_str() {
            "group_posts_and_comments.json" => {
                Some((Family::Facebook, FileKind::FacebookGroupPosts, None))
            }
            "your_comments_in_groups.json" => {
                Some((Family::Facebook, FileKind::FacebookGroupComments, None))
            }
            _ => None,
        },
        _ => None,
    }
}
fn kind_rank(kind: FileKind) -> u8 {
    match kind {
        FileKind::InstagramPosts => 0,
        FileKind::InstagramStories => 1,
        FileKind::InstagramReels => 2,
        FileKind::InstagramArchivedPosts => 3,
        FileKind::InstagramComments => 4,
        FileKind::FacebookPosts => 5,
        FileKind::FacebookComments => 6,
        FileKind::FacebookGroupPosts => 7,
        FileKind::FacebookGroupComments => 8,
    }
}

type AllowlistMatch = (Family, FileKind, String, Vec<String>, Option<u32>);

fn allowlist_match(segments: &[String]) -> Option<AllowlistMatch> {
    for prefix_len in 0..segments.len() {
        let suffix = &segments[prefix_len..];
        if let Some((family, kind, number)) = match_suffix(suffix) {
            let prefix = segments[..prefix_len].to_vec();
            if prefix.iter().any(|segment| {
                let lower = segment.to_ascii_lowercase();
                lower == "messages" || lower == "message_requests"
            }) {
                return None;
            }
            return Some((family, kind, suffix.join("/"), prefix, number));
        }
    }
    None
}

fn category_for_kind(kind: FileKind) -> &'static str {
    match kind {
        FileKind::InstagramPosts => "posts",
        FileKind::InstagramStories => "stories",
        FileKind::InstagramReels => "reels",
        FileKind::InstagramArchivedPosts => "archived_posts",
        FileKind::InstagramComments => "comments",
        FileKind::FacebookPosts => "posts",
        FileKind::FacebookComments => "comments",
        FileKind::FacebookGroupPosts | FileKind::FacebookGroupComments => "groups",
    }
}

fn expected_categories(family: Family) -> &'static [&'static str] {
    match family {
        Family::Instagram => &["posts", "archived_posts", "stories", "reels", "comments"],
        Family::Facebook => &["posts", "comments", "groups"],
    }
}

fn relevant_json_family(segments: &[String]) -> Option<Family> {
    let last = segments.last()?;
    if !last.to_ascii_lowercase().ends_with(".json") {
        return None;
    }
    let lower: Vec<String> = segments
        .iter()
        .map(|segment| segment.to_ascii_lowercase())
        .collect();
    if lower
        .iter()
        .any(|segment| matches!(segment.as_str(), "messages" | "message_requests"))
    {
        return None;
    }
    let has = |name: &str| lower.iter().any(|segment| segment == name);
    let in_relevant_folder = has("posts")
        || has("media")
        || has("content")
        || has("comments")
        || has("comments_and_reactions")
        || has("groups");
    if !in_relevant_folder {
        return None;
    }
    if has("your_instagram_activity") {
        return Some(Family::Instagram);
    }
    if has("your_facebook_activity") {
        return Some(Family::Facebook);
    }
    if has("comments_and_reactions") || has("groups") || has("posts") {
        return Some(Family::Facebook);
    }
    if has("content") || has("media") || has("comments") {
        return Some(Family::Instagram);
    }
    None
}

fn is_html_activity_path(segments: &[String]) -> bool {
    let Some(last) = segments.last() else {
        return false;
    };
    let lower = last.to_ascii_lowercase();
    if !lower.ends_with(".html") {
        return false;
    }
    segments.iter().any(|segment| {
        matches!(
            segment.as_str(),
            "your_instagram_activity"
                | "your_facebook_activity"
                | "content"
                | "comments"
                | "posts"
                | "comments_and_reactions"
                | "groups"
        )
    }) || lower.starts_with("your_posts")
        || lower.starts_with("posts_")
        || lower.starts_with("comments")
        || lower.contains("stories")
        || lower.contains("reels")
}

struct Discovery {
    selected: Vec<SelectedFile>,
    html_seen: bool,
    unrecognized_counts: BTreeMap<Family, usize>,
    unrecognized_paths: Vec<String>,
}

fn format_missing_categories(missing: &BTreeMap<&'static str, Vec<&'static str>>) -> String {
    if missing.is_empty() {
        return "none".to_owned();
    }
    missing
        .iter()
        .map(|(family, categories)| {
            if categories.is_empty() {
                format!("{family}: none")
            } else {
                format!("{family}: {}", categories.join(", "))
            }
        })
        .collect::<Vec<_>>()
        .join("; ")
}

fn print_unrecognized_paths(paths: &[String]) {
    if paths.is_empty() {
        eprintln!("No unrecognized JSON files were found in relevant folders.");
        return;
    }
    eprintln!("WARNING: --list-unrecognized prints raw file paths that may contain personal data. Do not paste or share this output.");
    let mut paths = paths.to_vec();
    paths.sort();
    paths.dedup();
    for path in paths {
        eprintln!("{path}");
    }
}

fn missing_categories(discovery: &Discovery) -> BTreeMap<&'static str, Vec<&'static str>> {
    let mut present: BTreeMap<Family, BTreeSet<&'static str>> = BTreeMap::new();
    for file in &discovery.selected {
        present
            .entry(file.family)
            .or_default()
            .insert(category_for_kind(file.kind));
    }
    for family in discovery.unrecognized_counts.keys() {
        present.entry(*family).or_default();
    }
    let mut missing = BTreeMap::new();
    for (family, found) in present {
        let categories: Vec<&'static str> = expected_categories(family)
            .iter()
            .copied()
            .filter(|category| !found.contains(category))
            .collect();
        missing.insert(family.manifest_family(), categories);
    }
    missing
}

fn discover(inputs: &[PathBuf], ctx: &mut RedactionContext) -> Result<Discovery> {
    let mut total_input_bytes = 0u64;
    let mut total_entries = 0usize;
    let mut candidates = Vec::new();
    let mut html_seen = false;
    let mut unrecognized_counts: BTreeMap<Family, usize> = BTreeMap::new();
    let mut unrecognized_paths = Vec::new();
    let mut unrecognized_seen = HashSet::new();

    for (input_idx, path) in inputs.iter().enumerate() {
        let metadata = fs::metadata(path)
            .map_err(|_| ToolError::new("an input archive could not be opened"))?;
        if !metadata.is_file() {
            return Err(ToolError::new("an input path is not a regular file"));
        }
        if metadata.len() > MAX_INPUT_ZIP_BYTES {
            return Err(ToolError::new("an input archive exceeds the size limit"));
        }
        total_input_bytes = total_input_bytes.saturating_add(metadata.len());
        if total_input_bytes > MAX_TOTAL_INPUT_BYTES {
            return Err(ToolError::new("input archives exceed the total size limit"));
        }
        let file =
            File::open(path).map_err(|_| ToolError::new("an input archive could not be opened"))?;
        let mut archive = ZipArchive::new(file)
            .map_err(|_| ToolError::new("an input is not a readable ZIP archive"))?;
        total_entries = total_entries.saturating_add(archive.len());
        if total_entries > MAX_ZIP_ENTRIES_TOTAL {
            return Err(ToolError::new("input archives contain too many entries"));
        }
        for entry_idx in 0..archive.len() {
            let entry = archive
                .by_index_raw(entry_idx)
                .map_err(|_| ToolError::new("an input ZIP entry could not be read"))?;
            let name = std::str::from_utf8(entry.name_raw())
                .map_err(|_| ToolError::new("an input ZIP entry name is not valid UTF-8"))?;
            let is_dir = entry.is_dir() || name.ends_with('/');
            let Some(segments) = normalize_segments(name) else {
                return Err(ToolError::new("an input ZIP entry has an unsafe path"));
            };
            if is_dir || is_macos_metadata_path(&segments) {
                continue;
            }
            if is_html_activity_path(&segments) {
                html_seen = true;
                continue;
            }
            let Some((family, kind, canonical_path, prefix, shard_number)) =
                allowlist_match(&segments)
            else {
                if let Some(unrecognized_family) = relevant_json_family(&segments) {
                    let path = segments.join("/");
                    if unrecognized_seen.insert(path.clone()) {
                        *unrecognized_counts.entry(unrecognized_family).or_insert(0) += 1;
                        unrecognized_paths.push(path);
                    }
                }
                continue;
            };
            if entry.size() > MAX_KEPT_FILE_BYTES {
                return Err(ToolError::new("a kept export file exceeds the size limit"));
            }
            if entry.encrypted() || entry.is_symlink() {
                return Err(ToolError::new(
                    "a kept export entry is encrypted or a symlink",
                ));
            }
            if !matches!(
                entry.compression(),
                CompressionMethod::Stored | CompressionMethod::Deflated
            ) {
                return Err(ToolError::new(
                    "a kept export entry uses unsupported compression",
                ));
            }
            candidates.push(CandidateFile {
                input_idx,
                entry_idx,
                canonical_path,
                prefix,
                family,
                kind,
                size: entry.size(),
                shard_number,
            });
        }
    }

    // Deterministic order: family, kind, path, root prefix, then source order.
    candidates.sort_by(|left, right| {
        left.family
            .manifest_family()
            .cmp(right.family.manifest_family())
            .then(kind_rank(left.kind).cmp(&kind_rank(right.kind)))
            .then(
                left.shard_number
                    .unwrap_or(u32::MAX)
                    .cmp(&right.shard_number.unwrap_or(u32::MAX)),
            )
            .then(left.canonical_path.cmp(&right.canonical_path))
            .then(left.prefix.cmp(&right.prefix))
            .then(left.input_idx.cmp(&right.input_idx))
            .then(left.entry_idx.cmp(&right.entry_idx))
    });

    let mut selected = Vec::new();
    let mut seen_output = HashSet::new();
    let mut numbered_groups: BTreeMap<String, usize> = BTreeMap::new();
    let mut total_kept_bytes = 0u64;

    for candidate in candidates {
        let mut output_path = String::new();
        if let Some(root) = ctx.root_name(&candidate.prefix) {
            output_path.push_str(&root);
            output_path.push('/');
        }
        output_path.push_str(&candidate.canonical_path);
        if !seen_output.insert(output_path.clone()) {
            continue;
        }
        if candidate.shard_number.is_some() {
            let group_key = format!(
                "{}:{:?}",
                candidate.family.manifest_family(),
                candidate.kind
            );
            let count = numbered_groups.entry(group_key).or_insert(0);
            if *count >= MAX_SHARDS_PER_NUMBERED_FAMILY {
                continue;
            }
            *count += 1;
        }
        total_kept_bytes = total_kept_bytes.saturating_add(candidate.size);
        if total_kept_bytes > MAX_TOTAL_KEPT_BYTES {
            return Err(ToolError::new(
                "kept export files exceed the total size limit",
            ));
        }
        selected.push(SelectedFile {
            input_idx: candidate.input_idx,
            entry_idx: candidate.entry_idx,
            canonical_path: candidate.canonical_path,
            output_path,
            family: candidate.family,
            kind: candidate.kind,
        });
    }

    Ok(Discovery {
        selected,
        html_seen,
        unrecognized_counts,
        unrecognized_paths,
    })
}

fn parse_selected_file(inputs: &[PathBuf], selected: &SelectedFile) -> Result<OrderedValue> {
    let file = File::open(&inputs[selected.input_idx])
        .map_err(|_| ToolError::new("an input archive could not be opened"))?;
    let mut archive = ZipArchive::new(file)
        .map_err(|_| ToolError::new("an input is not a readable ZIP archive"))?;
    let entry = archive
        .by_index(selected.entry_idx)
        .map_err(|_| ToolError::new("a kept export entry could not be read"))?;
    if entry.size() > MAX_KEPT_FILE_BYTES || entry.encrypted() || entry.is_symlink() {
        return Err(ToolError::new("a kept export entry failed safety checks"));
    }
    if !matches!(
        entry.compression(),
        CompressionMethod::Stored | CompressionMethod::Deflated
    ) {
        return Err(ToolError::new(
            "a kept export entry uses unsupported compression",
        ));
    }
    let limited = LimitedReader::new(entry, MAX_KEPT_FILE_BYTES);
    let mut deserializer = serde_json::Deserializer::from_reader(limited);
    let value = OrderedValue::deserialize(&mut deserializer)
        .map_err(|_| ToolError::new("a kept JSON export file could not be parsed within limits"))?;
    deserializer
        .end()
        .map_err(|_| ToolError::new("a kept JSON export file has trailing data"))?;
    validate_json_limits(&value, 1)?;
    Ok(value)
}

fn is_inside_git_repo(path: &Path) -> bool {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };
    let mut existing = absolute.clone();
    let mut suffix = Vec::new();
    while !existing.exists() {
        let Some(name) = existing.file_name().map(|name| name.to_os_string()) else {
            break;
        };
        suffix.push(name);
        if !existing.pop() {
            break;
        }
    }
    let mut current = fs::canonicalize(&existing).unwrap_or(existing);
    for part in suffix.into_iter().rev() {
        current.push(part);
    }
    loop {
        if current.join(".git").exists() {
            return true;
        }
        if !current.pop() {
            return false;
        }
    }
}

fn ensure_parent_dir(path: &Path) -> Result<()> {
    let Some(parent) = path.parent() else {
        return Ok(());
    };
    if parent.as_os_str().is_empty() {
        return Ok(());
    }
    fs::create_dir_all(parent)
        .map_err(|_| ToolError::new("could not create the output directory"))?;
    Ok(())
}

fn sha256_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

fn write_noclobber(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|error| {
            if error.kind() == io::ErrorKind::AlreadyExists {
                ToolError::new("refusing to overwrite an existing output file")
            } else {
                ToolError::new("could not write the output file")
            }
        })?;
    if file.write_all(bytes).and_then(|_| file.sync_all()).is_err() {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(ToolError::new("could not write the output file"));
    }
    Ok(())
}

fn build_output_zip(processed: &[ProcessedFile]) -> Result<(Vec<u8>, usize)> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .last_modified_time(DateTime::default())
        .unix_permissions(0o644);
    let mut total_bytes = 0usize;
    let mut total_records = 0usize;
    for file in processed {
        let bytes = serde_json::to_vec_pretty(&file.value)
            .map_err(|_| ToolError::new("could not serialize the redacted JSON"))?;
        total_bytes = total_bytes.saturating_add(bytes.len());
        if total_bytes > MAX_OUTPUT_JSON_BYTES {
            return Err(ToolError::new(
                "redacted JSON exceeds the output size limit",
            ));
        }
        writer
            .start_file(&file.output_path, options)
            .map_err(|_| ToolError::new("could not write the redacted ZIP"))?;
        writer
            .write_all(&bytes)
            .map_err(|_| ToolError::new("could not write the redacted ZIP"))?;
        total_records = total_records.saturating_add(file.sampled_records);
    }
    let cursor = writer
        .finish()
        .map_err(|_| ToolError::new("could not finish the redacted ZIP"))?;
    let bytes = cursor.into_inner();
    if bytes.len() as u64 > MAX_OUTPUT_ZIP_BYTES {
        return Err(ToolError::new("redacted output exceeds the size limit"));
    }
    Ok((bytes, total_records))
}

struct ProcessedFile {
    output_path: String,
    family: Family,
    value: OrderedValue,
    sampled_records: usize,
    wrappers: BTreeSet<String>,
    unknown_paths: BTreeSet<String>,
}

fn read_archive_comment(path: &Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let window = len.min(22 + u16::MAX as u64) as usize;
    use std::io::{Seek, SeekFrom};
    file.seek(SeekFrom::Start(len.saturating_sub(window as u64)))
        .ok()?;
    let mut tail = vec![0u8; window];
    file.read_exact(&mut tail).ok()?;
    let mut offset = None;
    for index in (0..tail.len().saturating_sub(3)).rev() {
        if &tail[index..index + 4] == b"PK\x05\x06" {
            offset = Some(index);
            break;
        }
    }
    let offset = offset?;
    if offset + 22 > tail.len() {
        return None;
    }
    let comment_len = u16::from_le_bytes([tail[offset + 20], tail[offset + 21]]) as usize;
    if offset + 22 + comment_len != tail.len() || comment_len == 0 {
        return None;
    }
    String::from_utf8(tail[offset + 22..].to_vec()).ok()
}

fn printable_runs(bytes: &[u8]) -> Vec<String> {
    let mut runs = Vec::new();
    let mut current = String::new();
    for &byte in bytes {
        if (0x20..=0x7e).contains(&byte) {
            current.push(byte as char);
        } else {
            if current.len() >= 4 {
                runs.push(std::mem::take(&mut current));
            } else {
                current.clear();
            }
        }
    }
    if current.len() >= 4 {
        runs.push(current);
    }
    runs
}

struct OutputIndex {
    haystacks: Vec<Vec<u8>>,
    grams: HashSet<[u8; 4]>,
    structural_vocab: Vec<String>,
}

impl OutputIndex {
    fn new(haystacks: Vec<Vec<u8>>, summary: &str, extra_tokens: &[String]) -> Self {
        let mut grams = HashSet::new();
        for haystack in &haystacks {
            if haystack.len() >= 4 {
                for window in haystack.windows(4) {
                    let mut gram = [0u8; 4];
                    gram.copy_from_slice(window);
                    grams.insert(gram);
                }
            }
        }
        let mut structural_vocab: Vec<String> = Vec::new();
        for item in KNOWN_SCHEMA_KEYS
            .iter()
            .chain(KNOWN_LABEL_VALUES.iter())
            .chain(PATH_CONSTANTS.iter())
            .chain(CATEGORY_LABELS.iter())
            .chain(WRAPPER_KEYS.iter())
            .chain(MANIFEST_KEYS.iter())
            .chain(SUMMARY_FIXED_WORDS.iter())
        {
            structural_vocab.push((*item).to_owned());
        }
        structural_vocab.extend(extra_tokens.iter().cloned());
        for text in [summary, REDACTION_TRANSFORM_DESCRIPTION] {
            for token in text.split(|character: char| {
                !(character.is_ascii_alphanumeric() || character == '_' || character == '-')
            }) {
                if !token.is_empty() {
                    structural_vocab.push(token.to_owned());
                }
            }
        }
        Self {
            haystacks,
            grams,
            structural_vocab,
        }
    }

    fn is_structural(&self, value: &str) -> bool {
        if value.chars().count() < 4 {
            return true;
        }
        self.structural_vocab
            .iter()
            .any(|token| token == value || token.contains(value))
    }

    fn contains(&self, value: &str) -> bool {
        let bytes = value.as_bytes();
        if bytes.len() < 4 {
            return false;
        }
        let mut gram = [0u8; 4];
        gram.copy_from_slice(&bytes[..4]);
        if !self.grams.contains(&gram) {
            return false;
        }
        self.haystacks.iter().any(|haystack| {
            haystack.len() >= bytes.len()
                && haystack.windows(bytes.len()).any(|window| window == bytes)
        })
    }

    fn contains_exact(&self, value: &str) -> bool {
        let bytes = value.as_bytes();
        !bytes.is_empty() && self.haystacks.iter().any(|haystack| haystack == bytes)
    }

    fn check(&self, value: &str) -> Result<()> {
        let mut candidates = vec![value, value.trim()];
        for token in value.split(|character: char| !character.is_alphanumeric()) {
            if token.chars().count() >= 6 {
                candidates.push(token);
            }
        }
        for candidate in candidates {
            let length = candidate.chars().count();
            if length < 4 || self.is_structural(candidate) {
                continue;
            }
            let has_vowel = candidate.chars().any(|character| {
                matches!(
                    character,
                    'a' | 'e' | 'i' | 'o' | 'u' | 'A' | 'E' | 'I' | 'O' | 'U'
                )
            });
            let found = if length >= 8 || has_vowel {
                self.contains(candidate)
            } else {
                self.contains_exact(candidate)
            };
            if found {
                return Err(ToolError::new(
                    "self-check failed: raw input text would remain in the output",
                ));
            }
        }
        Ok(())
    }

    fn check_value(&self, value: &OrderedValue) -> Result<()> {
        match value {
            OrderedValue::String(text) => self.check(text),
            OrderedValue::Number(number) => {
                let text = number.to_string();
                if text.len() >= 8 {
                    self.check(&text)?;
                }
                Ok(())
            }
            OrderedValue::Array(values) => {
                for value in values {
                    self.check_value(value)?;
                }
                Ok(())
            }
            OrderedValue::Object(entries) => {
                for (key, value) in entries {
                    self.check(key)?;
                    self.check_value(value)?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

fn push_decoded_strings(value: &OrderedValue, haystacks: &mut Vec<Vec<u8>>) {
    match value {
        OrderedValue::String(text) => haystacks.push(text.as_bytes().to_vec()),
        OrderedValue::Array(values) => {
            for value in values {
                push_decoded_strings(value, haystacks);
            }
        }
        OrderedValue::Object(entries) => {
            for (key, value) in entries {
                haystacks.push(key.as_bytes().to_vec());
                push_decoded_strings(value, haystacks);
            }
        }
        _ => {}
    }
}

fn build_output_index(
    output_zip_bytes: &[u8],
    manifest_bytes: &[u8],
    summary: &str,
    selected: &[SelectedFile],
) -> Result<OutputIndex> {
    if output_zip_bytes.len() as u64 > MAX_OUTPUT_ZIP_BYTES {
        return Err(ToolError::new("redacted output exceeds the size limit"));
    }
    let mut haystacks = Vec::new();
    {
        let mut archive = ZipArchive::new(Cursor::new(output_zip_bytes))
            .map_err(|_| ToolError::new("redacted output is not a readable ZIP"))?;
        for index in 0..archive.len() {
            let mut entry = archive
                .by_index(index)
                .map_err(|_| ToolError::new("redacted output entry could not be read"))?;
            haystacks.push(entry.name_raw().to_vec());
            haystacks.push(entry.comment().as_bytes().to_vec());
            if let Some(extra) = entry.extra_data() {
                haystacks.push(extra.to_vec());
            }
            let mut content = Vec::new();
            entry
                .read_to_end(&mut content)
                .map_err(|_| ToolError::new("redacted output entry could not be read"))?;
            if content.len() > MAX_OUTPUT_JSON_BYTES {
                return Err(ToolError::new(
                    "redacted output entry exceeds the size limit",
                ));
            }
            haystacks.push(content.clone());
            if let Ok(value) = serde_json::from_slice::<OrderedValue>(&content) {
                push_decoded_strings(&value, &mut haystacks);
            }
        }
    }
    if let Ok(value) = serde_json::from_slice::<OrderedValue>(manifest_bytes) {
        push_decoded_strings(&value, &mut haystacks);
    }
    haystacks.push(manifest_bytes.to_vec());
    haystacks.push(summary.as_bytes().to_vec());
    let mut extra_tokens = Vec::new();
    for file in selected {
        extra_tokens.push(file.output_path.clone());
        extra_tokens.push(file.canonical_path.clone());
        for segment in file
            .output_path
            .split('/')
            .chain(file.canonical_path.split('/'))
        {
            if !segment.is_empty() {
                extra_tokens.push(segment.to_owned());
            }
        }
    }
    Ok(OutputIndex::new(haystacks, summary, &extra_tokens))
}

fn self_check(
    inputs: &[PathBuf],
    selected: &[SelectedFile],
    output_zip_bytes: &[u8],
    manifest_bytes: &[u8],
    summary: &str,
) -> Result<()> {
    let index = build_output_index(output_zip_bytes, manifest_bytes, summary, selected)?;

    // Raw strings from kept JSON files (allowlisted entries only; dropped
    // entries are never decompressed).
    for file in selected {
        let value = parse_selected_file(inputs, file)?;
        index.check_value(&value)?;
    }

    // Raw path segments, entry comments, extra fields, and archive comments
    // from all input entries (metadata only; no dropped entry is decompressed).
    for input in inputs {
        if let Some(comment) = read_archive_comment(input) {
            index.check(&comment)?;
        }
        let file = File::open(input)
            .map_err(|_| ToolError::new("an input archive could not be opened"))?;
        let mut archive = ZipArchive::new(file)
            .map_err(|_| ToolError::new("an input is not a readable ZIP archive"))?;
        for index_entry in 0..archive.len() {
            let entry = archive
                .by_index_raw(index_entry)
                .map_err(|_| ToolError::new("an input ZIP entry could not be read"))?;
            if let Ok(name) = std::str::from_utf8(entry.name_raw()) {
                if let Some(segments) = normalize_segments(name) {
                    for segment in &segments {
                        index.check(segment)?;
                    }
                }
            }
            index.check(entry.comment())?;
            if let Some(extra) = entry.extra_data() {
                for run in printable_runs(extra) {
                    index.check(&run)?;
                }
            }
        }
    }
    Ok(())
}

fn run(args: Args) -> Result<()> {
    let manifest_path = args.manifest.unwrap_or_else(|| {
        let mut os = args.output.as_os_str().to_os_string();
        os.push(".manifest.json");
        PathBuf::from(os)
    });

    if args.output == manifest_path {
        return Err(ToolError::new("output and manifest paths must differ"));
    }
    if !args.allow_inside_repo
        && (is_inside_git_repo(&args.output) || is_inside_git_repo(&manifest_path))
    {
        return Err(ToolError::new(
            "refusing to write output inside a git repository without --allow-inside-repo",
        ));
    }
    if args.output.exists() || manifest_path.exists() {
        return Err(ToolError::new(
            "refusing to overwrite an existing output file",
        ));
    }
    ensure_parent_dir(&args.output)?;
    ensure_parent_dir(&manifest_path)?;

    let mut ctx = RedactionContext::new();
    let discovery = discover(&args.inputs, &mut ctx)?;
    if discovery.selected.is_empty() {
        let missing = missing_categories(&discovery);
        let missing_summary = if missing.is_empty() {
            "unknown (no recognized JSON)".to_owned()
        } else {
            format_missing_categories(&missing)
        };
        eprintln!(
            "Unrecognized JSON in relevant folders: Instagram={}, Facebook={}; missing expected categories: {}",
            discovery.unrecognized_counts.get(&Family::Instagram).copied().unwrap_or(0),
            discovery.unrecognized_counts.get(&Family::Facebook).copied().unwrap_or(0),
            missing_summary,
        );
        if args.list_unrecognized {
            print_unrecognized_paths(&discovery.unrecognized_paths);
        }
        if discovery.html_seen {
            return Err(ToolError::new(
                "This looks like an HTML export. Meta requires JSON for this tool: in Accounts Center, change the export format from HTML to JSON and run the tool again.",
            ));
        }
        return Err(ToolError::new(
            "No supported Instagram or Facebook JSON export files were found.",
        ));
    }

    // Collect plausible timestamps across all kept files first so seconds and
    // milliseconds representing the same instant share one synthetic value.
    let mut timestamp_keys = BTreeSet::new();
    for selected in &discovery.selected {
        let value = parse_selected_file(&args.inputs, selected)?;
        collect_surviving_timestamps(&value, &mut timestamp_keys);
    }
    ctx.set_timestamp_map(build_timestamp_map(&timestamp_keys));

    let mut processed = Vec::with_capacity(discovery.selected.len());
    for selected in &discovery.selected {
        let value = parse_selected_file(&args.inputs, selected)?;
        let mut unknown_paths = BTreeSet::new();
        let (sampled, sampled_records, wrappers) = ctx.sample_file(value, &mut unknown_paths);
        processed.push(ProcessedFile {
            output_path: selected.output_path.clone(),
            family: selected.family,
            value: sampled,
            sampled_records,
            wrappers,
            unknown_paths,
        });
    }
    processed.sort_by(|left, right| left.output_path.cmp(&right.output_path));

    let (output_bytes, total_records) = build_output_zip(&processed)?;
    let fixture_sha256 = sha256_bytes(&output_bytes);

    let mut families: BTreeSet<&'static str> = BTreeSet::new();
    let mut observed_paths: BTreeSet<String> = BTreeSet::new();
    let mut observed_wrappers: BTreeSet<String> = BTreeSet::new();
    let mut unknown_shapes = Vec::new();
    for file in &processed {
        families.insert(file.family.manifest_family());
        observed_paths.insert(file.output_path.clone());
        observed_wrappers.extend(file.wrappers.iter().cloned());
        if !file.unknown_paths.is_empty() {
            unknown_shapes.push(serde_json::json!({
                "file": file.output_path,
                "paths": file.unknown_paths.iter().collect::<Vec<_>>(),
            }));
        }
    }
    let family = if families.len() == 1 {
        families
            .iter()
            .next()
            .copied()
            .unwrap_or("InstagramJson")
            .to_owned()
    } else {
        "MetaCombinedJson".to_owned()
    };
    let missing = missing_categories(&discovery);
    let unrecognized_counts = serde_json::json!({
        "InstagramJson": discovery.unrecognized_counts.get(&Family::Instagram).copied().unwrap_or(0),
        "FacebookJson": discovery.unrecognized_counts.get(&Family::Facebook).copied().unwrap_or(0),
    });
    let manifest = serde_json::json!({
        "family": family,
        "families": families.iter().copied().collect::<Vec<_>>(),
        "fixture": "TBD",
        "fixtureSha256": fixture_sha256,
        "exportGenerationDate": "YYYY-MM-DD",
        "observedPaths": observed_paths.iter().collect::<Vec<_>>(),
        "observedWrappers": observed_wrappers.iter().collect::<Vec<_>>(),
        "redactionTransform": REDACTION_TRANSFORM_DESCRIPTION,
        "approvedForProduction": false,
        "unknownShapes": unknown_shapes,
        "unrecognizedJsonCounts": unrecognized_counts,
        "missingCategories": missing,
    });
    let manifest_bytes = serde_json::to_vec_pretty(&manifest)
        .map_err(|_| ToolError::new("could not serialize the draft manifest"))?;

    let missing_summary = format_missing_categories(&missing);
    let mut summary = format!(
        "Redacted Meta export written. files kept: {}; sampled records: {}; families: {}; unknown key shapes: {}; unrecognized JSON in relevant folders: Instagram={}, Facebook={}; missing expected categories: {}; manifest approvedForProduction=false; self-check passed. Review the draft manifest and redacted ZIP by eye before sharing or committing.",
        processed.len(),
        total_records,
        families.iter().copied().collect::<Vec<_>>().join(", "),
        processed
            .iter()
            .map(|file| file.unknown_paths.len())
            .sum::<usize>(),
        discovery.unrecognized_counts.get(&Family::Instagram).copied().unwrap_or(0),
        discovery.unrecognized_counts.get(&Family::Facebook).copied().unwrap_or(0),
        missing_summary,
    );
    if discovery.html_seen {
        summary.push_str(" HTML files were ignored; JSON files were used.");
    }

    self_check(
        &args.inputs,
        &discovery.selected,
        &output_bytes,
        &manifest_bytes,
        &summary,
    )?;

    write_noclobber(&args.output, &output_bytes)?;
    if let Err(error) = write_noclobber(&manifest_path, &manifest_bytes) {
        let _ = fs::remove_file(&args.output);
        return Err(error);
    }
    println!("{summary}");
    if args.list_unrecognized {
        print_unrecognized_paths(&discovery.unrecognized_paths);
    }
    Ok(())
}

fn main() {
    let args = Args::parse();
    if let Err(error) = run(args) {
        eprintln!("error: {error}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::write::{FullFileOptions, SimpleFileOptions};

    fn zip_bytes(entries: &[(&str, &[u8])], comment: Option<&str>) -> Vec<u8> {
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for (name, bytes) in entries {
            writer.start_file(*name, options).expect("start file");
            writer.write_all(bytes).expect("write file");
        }
        if let Some(comment) = comment {
            writer.set_comment(comment).expect("set comment");
        }
        writer.finish().expect("finish zip").into_inner()
    }

    fn read_zip_json(path: &Path) -> (Vec<String>, Vec<OrderedValue>, String) {
        let file = File::open(path).expect("open output");
        let mut archive = ZipArchive::new(file).expect("open zip");
        let mut names = Vec::new();
        let mut values = Vec::new();
        for index in 0..archive.len() {
            let mut entry = archive.by_index(index).expect("entry");
            names.push(entry.name().to_owned());
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).expect("read entry");
            let mut deserializer = serde_json::Deserializer::from_slice(&bytes);
            let value = OrderedValue::deserialize(&mut deserializer).expect("json");
            deserializer.end().expect("end");
            values.push(value);
        }
        let mut manifest_os = path.as_os_str().to_os_string();
        manifest_os.push(".manifest.json");
        let manifest = fs::read_to_string(PathBuf::from(manifest_os)).expect("manifest");
        (names, values, manifest)
    }

    fn run_to_temp(inputs: &[PathBuf], dir: &Path, name: &str) -> Result<(PathBuf, PathBuf)> {
        let output = dir.join(format!("{name}.zip"));
        let args = Args {
            output: output.clone(),
            manifest: None,
            allow_inside_repo: true,
            list_unrecognized: false,
            inputs: inputs.to_vec(),
        };
        run(args)?;
        let mut os = output.as_os_str().to_os_string();
        os.push(".manifest.json");
        Ok((output, PathBuf::from(os)))
    }

    fn find_strings(value: &OrderedValue, needle: &str) -> bool {
        match value {
            OrderedValue::String(text) => text.contains(needle),
            OrderedValue::Array(values) => values.iter().any(|value| find_strings(value, needle)),
            OrderedValue::Object(entries) => entries
                .iter()
                .any(|(key, value)| key.contains(needle) || find_strings(value, needle)),
            _ => false,
        }
    }

    #[test]
    fn redacts_instagram_current_and_legacy_layouts_and_preserves_features() {
        let dir = tempfile::tempdir().expect("tempdir");
        let current_root = "instagram-alice-secret-20260101-token/your_instagram_activity";
        let posts = r#"[
          {"title":"Caf\u00c3\u00a9 caption with a newline\nsecond line","creation_timestamp":1700000000,"media":[{"uri":"media/posts/202601/secret_photo.jpg","creation_timestamp":1700000000,"title":""}]},
          {"title":"","creation_timestamp":1700000001,"media":[{"uri":"media/posts/202601/other.jpg","creation_timestamp":1700000001,"title":"Media caption"}]},
          {"title":"","creation_timestamp":1700000002,"media":[]},
          {"title":"","creation_timestamp":1700000002,"media":[]}
        ]"#;
        let stories = r#"{"ig_stories":[{"uri":"media/stories/secret.jpg","creation_timestamp":1700000010,"title":"Story text"}]}"#;
        let comments = r#"[{"media_owner":"alice_secret","string_map_data":{"Comment":{"value":"Alice Secret comment"},"Time":{"value":"","timestamp":1700000020},"Media Owner":{"value":"alice_secret","timestamp":0}}}]"#;
        let legacy_posts = r#"[{"title":"Legacy Alice caption","creation_timestamp":1700000030,"media":[{"uri":"media/posts/legacy.jpg","creation_timestamp":1700000030,"title":""}]}]"#;
        let legacy_comments = r#"{"comments_media_comments":[{"title":"alice_secret","string_list_data":[{"value":"Legacy comment secret","timestamp":1700000040}],"media_list_data":[]}]}"#;
        let input = dir.path().join("raw-instagram.zip");
        fs::write(
            &input,
            zip_bytes(
                &[
                    (
                        &format!("{current_root}/media/posts_1.json"),
                        posts.as_bytes(),
                    ),
                    (
                        &format!("{current_root}/media/stories.json"),
                        stories.as_bytes(),
                    ),
                    (
                        &format!("{current_root}/comments/post_comments_1.json"),
                        comments.as_bytes(),
                    ),
                    (
                        "instagram-alice-secret-20260101-token/content/posts_1.json",
                        legacy_posts.as_bytes(),
                    ),
                    (
                        "instagram-alice-secret-20260101-token/comments/comments.json",
                        legacy_comments.as_bytes(),
                    ),
                    (
                        "instagram-alice-secret-20260101-token/messages/inbox/secret.json",
                        b"\"Alice Secret DM\"",
                    ),
                ],
                Some("Alice Secret ZIP comment"),
            ),
        )
        .expect("write input");
        let before = fs::read(&input).expect("read input before");

        let (output, _manifest_path) =
            run_to_temp(std::slice::from_ref(&input), dir.path(), "out").expect("run");
        assert_eq!(before, fs::read(&input).expect("read input after"));
        let (names, values, manifest) = read_zip_json(&output);
        assert!(names
            .iter()
            .all(|name| !name.contains("alice-secret") && !name.contains("alice_secret")));
        assert!(names.iter().all(|name| name.starts_with("export-root/")));
        assert_eq!(names.len(), 5);
        assert!(manifest.contains("\"approvedForProduction\": false"));
        assert!(!manifest.contains("Alice Secret"));
        assert!(!manifest.contains("alice_secret"));

        let posts_value = values
            .iter()
            .find(|value| find_strings(value, "Ã©") || shape_signature(value).contains("mojibake"))
            .expect("mojibake sample");
        let serialized = serde_json::to_string(posts_value).expect("serialize");
        assert!(!serialized.contains("Alice Secret"));
        assert!(!serialized.contains("CafÃ©"));
        assert!(!serialized.contains("secret_photo"));
        assert!(serialized.contains("Ã©"));
        assert!(serialized.contains("\\n"));
        // Blank and media-only shapes are preserved.
        assert!(values.iter().any(|value| {
            match value {
                OrderedValue::Array(items) => items.iter().any(|item| match item {
                    OrderedValue::Object(entries) => entries.iter().any(|(key, value)| {
                        key == "media"
                            && matches!(value, OrderedValue::Array(items) if items.is_empty())
                    }),
                    _ => false,
                }),
                _ => false,
            }
        }));
        // Repeated records collapse to one representative.
        let post_value = values.iter().find(|value| {
            names.iter().any(|name| name.ends_with("posts_1.json"))
                && matches!(value, OrderedValue::Array(_))
        });
        assert!(post_value.is_some());
    }

    #[test]
    fn redacts_facebook_posts_comments_and_groups_and_numbers() {
        let dir = tempfile::tempdir().expect("tempdir");
        let posts = r#"[
          {"timestamp":1700000000,"title":"Alice updated her status.","data":[{"post":"Alice Secret post text","update_timestamp":1700000001}],"attachments":[{"data":[{"media":{"uri":"media/posts/secret.jpg","creation_timestamp":1700000000,"media_metadata":{"photo_metadata":{"exif_data":[{"latitude":45.5,"longitude":-122.6}]}}}}]}]},
          {"timestamp":1700000010,"title":"Alice added a photo.","data":[],"attachments":[]},
          {"timestamp":1700000010,"title":"Alice added a photo.","data":[],"attachments":[]}
        ]"#;
        let comments = r#"{"comments_v2":[{"timestamp":1700000020,"title":"Alice Secret context","data":[{"comment":{"timestamp":1700000020,"comment":"Alice Secret comment","author":"Alice Secret"}}]},{"timestamp":1700000030,"title":"empty"},{"timestamp":1700000030,"title":"empty"}]}"#;
        let group_posts = r#"[{"timestamp":1700000040,"title":"Alice group post","data":[{"post":"Group post secret"}]}]"#;
        let group_comments = r#"[{"timestamp":1700000050,"comment":"Group comment secret","author":"Alice Secret"}]"#;
        let input = dir.path().join("raw-facebook.zip");
        fs::write(
            &input,
            zip_bytes(
                &[
                    ("your_facebook_activity/posts/your_posts__check_ins__photos_and_videos_1.json", posts.as_bytes()),
                    ("your_facebook_activity/comments_and_reactions/comments.json", comments.as_bytes()),
                    ("your_facebook_activity/groups/group_posts_and_comments.json", group_posts.as_bytes()),
                    ("your_facebook_activity/groups/your_comments_in_groups.json", group_comments.as_bytes()),
                    ("your_facebook_activity/messages/inbox/secret.json", b"\"DM Alice Secret\""),
                    ("your_facebook_activity/likes/liked_posts.json", b"[]"),
                ],
                None,
            ),
        )
        .expect("write input");
        let (output, _manifest_path) = run_to_temp(&[input], dir.path(), "fb").expect("run");
        let (names, values, manifest) = read_zip_json(&output);
        assert_eq!(names.len(), 4);
        assert!(names
            .iter()
            .all(|name| name.starts_with("your_facebook_activity/")));
        assert!(!manifest.contains("Alice Secret"));
        let serialized = values
            .iter()
            .map(|value| serde_json::to_string(value).expect("serialize"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!serialized.contains("Alice Secret"));
        assert!(!serialized.contains("Alice updated"));
        assert!(!serialized.contains("45.5"));
        assert!(!serialized.contains("1700000000"));
        // Duplicate shape collapsed: two identical empty posts -> one.
        let posts_value = values
            .iter()
            .find(|value| matches!(value, OrderedValue::Array(items) if items.len() == 2))
            .expect("posts sample with two distinct shapes");
        assert!(matches!(posts_value, OrderedValue::Array(items) if items.len() == 2));
    }

    #[test]
    fn combined_meta_and_multiple_parts_merge_and_sanitize_root_names() {
        let dir = tempfile::tempdir().expect("tempdir");
        let part1 = dir.path().join("facebook-alice-20260101-part1.zip");
        let part2 = dir.path().join("instagram-alice-20260101-part2.zip");
        let ig = r#"[{"title":"Instagram caption","creation_timestamp":1700000000,"media":[]}]"#;
        let fb = r#"[{"timestamp":1700000000,"title":"Facebook title","data":[{"post":"Facebook post"}]}]"#;
        fs::write(
            &part1,
            zip_bytes(
                &[(
                    "alice-root/your_instagram_activity/media/posts_1.json",
                    ig.as_bytes(),
                )],
                None,
            ),
        )
        .expect("part1");
        fs::write(
            &part2,
            zip_bytes(
                &[
                    ("alice-root/your_facebook_activity/posts/your_posts__check_ins__photos_and_videos_1.json", fb.as_bytes()),
                ],
                None,
            ),
        )
        .expect("part2");
        let (output, _manifest) =
            run_to_temp(&[part1, part2], dir.path(), "combined").expect("run");
        let (names, _values, manifest) = read_zip_json(&output);
        assert_eq!(names.len(), 2);
        assert!(names.iter().all(|name| name.starts_with("export-root/")));
        assert!(manifest.contains("MetaCombinedJson"));
        assert!(!manifest.contains("alice-root"));
    }

    #[test]
    fn names_as_keys_and_unknown_nested_shapes_are_placeholdered_and_reported() {
        let dir = tempfile::tempdir().expect("tempdir");
        let posts = r#"[{"title":"Caption","creation_timestamp":1700000000,"Alice Secret Key":{"Alice Secret Nested":"value","nested":{"Alice Secret Deep":123}},"unknown_array":[{"Alice Secret Array Key":"x"}]}]"#;
        let input = dir.path().join("raw.zip");
        fs::write(
            &input,
            zip_bytes(
                &[(
                    "your_instagram_activity/media/posts_1.json",
                    posts.as_bytes(),
                )],
                None,
            ),
        )
        .expect("write");
        let (output, _manifest_path) = run_to_temp(&[input], dir.path(), "unknown").expect("run");
        let (_names, values, manifest) = read_zip_json(&output);
        let serialized = serde_json::to_string(&values).expect("serialize");
        assert!(!serialized.contains("Alice Secret"));
        assert!(serialized.contains("unknown_key_1"));
        assert!(manifest.contains("unknown_key"));
        assert!(!manifest.contains("Alice Secret"));
        assert!(!manifest.contains("unknown_array"));
    }

    #[test]
    fn html_export_is_detected_and_explains_json_is_needed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let input = dir.path().join("html.zip");
        fs::write(
            &input,
            zip_bytes(
                &[(
                    "your_instagram_activity/content/posts_1.html",
                    b"<html>secret</html>",
                )],
                None,
            ),
        )
        .expect("write");
        let output = dir.path().join("out.zip");
        let err = run(Args {
            output,
            manifest: None,
            allow_inside_repo: true,
            list_unrecognized: false,
            inputs: vec![input],
        })
        .expect_err("html should fail");
        assert!(err.to_string().contains("JSON"));
    }

    #[test]
    fn refuses_repo_output_and_overwrite() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::create_dir_all(dir.path().join("repo/.git")).expect("git dir");
        let input = dir.path().join("raw.zip");
        fs::write(
            &input,
            zip_bytes(
                &[(
                    "your_instagram_activity/media/posts_1.json",
                    br#"[{"title":"Caption","creation_timestamp":1700000000,"media":[]}]"#,
                )],
                None,
            ),
        )
        .expect("write");
        let output_inside = dir.path().join("repo/out.zip");
        let err = run(Args {
            output: output_inside.clone(),
            manifest: None,
            allow_inside_repo: false,
            list_unrecognized: false,
            inputs: vec![input.clone()],
        })
        .expect_err("repo output should fail");
        assert!(err.to_string().contains("repository"));
        assert!(!output_inside.exists());

        let output = dir.path().join("out.zip");
        let manifest = dir.path().join("out.zip.manifest.json");
        fs::write(&output, b"keep").expect("precreate output");
        let err = run(Args {
            output: output.clone(),
            manifest: Some(manifest),
            allow_inside_repo: true,
            list_unrecognized: false,
            inputs: vec![input],
        })
        .expect_err("overwrite should fail");
        assert!(err.to_string().contains("overwrite"));
        assert_eq!(fs::read(&output).expect("read"), b"keep");
    }

    #[test]
    fn self_check_catches_a_planted_leak_and_leaves_no_output() {
        let dir = tempfile::tempdir().expect("tempdir");
        let raw =
            r#"[{"title":"LEAK_SECRET_ALICE_42","creation_timestamp":1700000000,"media":[]}]"#;
        let input = dir.path().join("raw.zip");
        fs::write(
            &input,
            zip_bytes(
                &[("your_instagram_activity/media/posts_1.json", raw.as_bytes())],
                None,
            ),
        )
        .expect("write");
        let output_bytes = zip_bytes(
            &[(
                "your_instagram_activity/media/posts_1.json",
                br#"[{"title":"LEAK_SECRET_ALICE_42"}]"#,
            )],
            None,
        );
        let selected = vec![SelectedFile {
            input_idx: 0,
            entry_idx: 0,
            canonical_path: "your_instagram_activity/media/posts_1.json".into(),
            output_path: "your_instagram_activity/media/posts_1.json".into(),
            family: Family::Instagram,
            kind: FileKind::InstagramPosts,
        }];
        let err = self_check(&[input], &selected, &output_bytes, b"{}", "summary")
            .expect_err("leak must be caught");
        assert!(err.to_string().contains("self-check"));
    }

    fn object_number<'a>(entries: &'a [(String, OrderedValue)], key: &str) -> Option<&'a Number> {
        entries.iter().find_map(|(name, value)| {
            if name == key {
                if let OrderedValue::Number(number) = value {
                    return Some(number);
                }
            }
            None
        })
    }

    #[test]
    fn timestamps_are_synthetically_mapped_preserving_order_equality_and_units() {
        let dir = tempfile::tempdir().expect("tempdir");
        let posts = r#"[
          {"timestamp":1700000000,"title":"A","data":[{"post":"a","timestamp":1700000000,"timestamp_ms":1700000000000}]},
          {"timestamp":1701000000,"title":"B","data":[{"post":"b","timestamp_ms":1701000000000}],"creation_timestamp":1701000000.0}
        ]"#;
        let input = dir.path().join("raw.zip");
        fs::write(
            &input,
            zip_bytes(
                &[(
                    "your_facebook_activity/posts/your_posts__check_ins__photos_and_videos_1.json",
                    posts.as_bytes(),
                )],
                None,
            ),
        )
        .expect("write");
        let (output, _manifest_path) = run_to_temp(&[input], dir.path(), "nums").expect("run");
        let (_, values, manifest) = read_zip_json(&output);
        let serialized = serde_json::to_string(&values).expect("serialize");
        for original in ["1700000000", "1701000000", "1700000000000", "1701000000000"] {
            assert!(!serialized.contains(original));
        }
        assert!(!manifest.contains("1700000000"));
        assert!(manifest.contains("synthetic ordered values"));

        let value = values.first().expect("value");
        let OrderedValue::Array(items) = value else {
            panic!("expected array");
        };
        assert_eq!(items.len(), 2);
        let mut outer_seconds = Vec::new();
        let mut ms_pairs = Vec::new();
        let mut float_timestamp = None;
        for item in items {
            let OrderedValue::Object(entries) = item else {
                panic!("record object");
            };
            let outer = object_number(entries, "timestamp").expect("outer timestamp");
            assert!(!outer.is_f64());
            let outer_sec = outer.as_i64().expect("integer seconds");
            outer_seconds.push(outer_sec);
            if let Some(creation) = object_number(entries, "creation_timestamp") {
                assert!(creation.is_f64());
                float_timestamp = Some(creation.as_f64().expect("float seconds"));
            }
            let data = entries
                .iter()
                .find_map(|(name, value)| {
                    if name == "data" {
                        if let OrderedValue::Array(values) = value {
                            values.first()
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                })
                .expect("data record");
            let OrderedValue::Object(data_entries) = data else {
                panic!("data object");
            };
            if let Some(inner_seconds) = object_number(data_entries, "timestamp") {
                assert!(!inner_seconds.is_f64());
                assert_eq!(inner_seconds.as_i64().expect("integer"), outer_sec);
            }
            if let Some(inner_ms) = object_number(data_entries, "timestamp_ms") {
                assert!(!inner_ms.is_f64());
                let inner_ms = inner_ms.as_i64().expect("integer milliseconds");
                assert_eq!(inner_ms, outer_sec * 1000);
                ms_pairs.push((outer_sec, inner_ms));
            }
        }
        assert_eq!(outer_seconds.len(), 2);
        let first = outer_seconds[0];
        let second = outer_seconds[1];
        assert!(first > 0);
        assert!(second > first);
        assert_ne!(first, 1_700_000_000);
        assert_ne!(second, 1_701_000_000);
        let synthetic_gap = second - first;
        assert!((1..=3_600).contains(&synthetic_gap));
        assert_ne!(synthetic_gap, 1_000_000);
        assert_eq!(ms_pairs.len(), 2);
        for (seconds, milliseconds) in ms_pairs {
            assert_eq!(milliseconds, seconds * 1000);
        }
        assert_eq!(float_timestamp, Some(second as f64));
    }

    #[test]
    fn all_distinct_shapes_are_kept_while_duplicates_collapse() {
        let dir = tempfile::tempdir().expect("tempdir");
        let posts = r#"[
          {"title":"Caption with newline\nline two","creation_timestamp":1700000000,"media":[{"uri":"a","creation_timestamp":1700000000,"title":""}]},
          {"title":"","creation_timestamp":1700000001,"media":[{"uri":"b","creation_timestamp":1700000001,"title":"Inner"}]},
          {"title":"","creation_timestamp":1700000002,"media":[]},
          {"title":"","creation_timestamp":1700000002,"media":[]},
          {"title":"","creation_timestamp":1700000002,"media":[]}
        ]"#;
        let input = dir.path().join("raw.zip");
        fs::write(
            &input,
            zip_bytes(
                &[(
                    "your_instagram_activity/media/posts_1.json",
                    posts.as_bytes(),
                )],
                None,
            ),
        )
        .expect("write");
        let (output, _manifest) = run_to_temp(&[input], dir.path(), "shapes").expect("run");
        let (_, values, _) = read_zip_json(&output);
        let posts_value = values.first().expect("posts value");
        let OrderedValue::Array(items) = posts_value else {
            panic!("expected array");
        };
        assert_eq!(
            items.len(),
            3,
            "three distinct shapes, duplicates collapsed"
        );
    }

    #[test]
    fn legacy_facebook_layout_is_supported() {
        let dir = tempfile::tempdir().expect("tempdir");
        let posts = r#"[{"timestamp":1700000000,"title":"Legacy Alice","data":[{"post":"Legacy Facebook secret post"}]}]"#;
        let comments = r#"{"comments":[{"timestamp":1700000010,"title":"Legacy context","data":[{"comment":{"timestamp":1700000010,"comment":"Legacy Facebook secret comment","author":"Alice Secret"}}]}]}"#;
        let input = dir.path().join("legacy-facebook.zip");
        fs::write(
            &input,
            zip_bytes(
                &[
                    ("posts/your_posts_1.json", posts.as_bytes()),
                    ("comments_and_reactions/comments.json", comments.as_bytes()),
                ],
                None,
            ),
        )
        .expect("write");
        let (output, _manifest) = run_to_temp(&[input], dir.path(), "legacy").expect("run");
        let (names, values, manifest) = read_zip_json(&output);
        assert_eq!(names.len(), 2);
        assert!(names.contains(&"posts/your_posts_1.json".to_owned()));
        assert!(names.contains(&"comments_and_reactions/comments.json".to_owned()));
        let serialized = serde_json::to_string(&values).expect("serialize");
        assert!(!serialized.contains("Alice Secret"));
        assert!(!serialized.contains("Legacy Facebook"));
        assert!(!manifest.contains("Alice Secret"));
    }

    #[test]
    fn fractional_seconds_and_milliseconds_map_to_the_same_timestamp() {
        let seconds = Number::from_f64(1700000000.123).expect("float");
        let milliseconds = Number::from(1700000000123u64);
        let seconds_key =
            timestamp_canonical_key(&seconds, TimestampUnit::Seconds).expect("seconds key");
        let milliseconds_key =
            timestamp_canonical_key(&milliseconds, TimestampUnit::Milliseconds).expect("ms key");
        assert_eq!(seconds_key, milliseconds_key);
        let seconds_fraction = Number::from_f64(1700000000.1234).expect("float");
        let milliseconds_fraction = Number::from_f64(1700000000123.4).expect("float");
        let fraction_key = timestamp_canonical_key(&seconds_fraction, TimestampUnit::Seconds)
            .expect("fraction seconds key");
        assert_eq!(
            fraction_key,
            timestamp_canonical_key(&milliseconds_fraction, TimestampUnit::Milliseconds)
                .expect("fraction ms key")
        );
        assert!(seconds_key < fraction_key);
        let later = Number::from_f64(1700000000.124).expect("float");
        assert_ne!(
            timestamp_canonical_key(&later, TimestampUnit::Seconds),
            Some(seconds_key)
        );

        let mut keys = BTreeSet::new();
        keys.insert(seconds_key);
        let mut ctx = RedactionContext::new();
        ctx.set_timestamp_map(build_timestamp_map(&keys));
        let seconds_out = ctx.map_timestamp(&seconds, TimestampUnit::Seconds);
        let milliseconds_out = ctx.map_timestamp(&milliseconds, TimestampUnit::Milliseconds);
        assert!(seconds_out.is_f64());
        assert!(!milliseconds_out.is_f64());
        assert_eq!(
            seconds_out.as_f64().expect("float seconds") * 1000.0,
            milliseconds_out.as_i64().expect("int ms") as f64
        );
    }

    #[test]
    fn timestamp_collection_ignores_records_dropped_by_shape_sampling() {
        let raw: OrderedValue = serde_json::from_str(
            r#"[
              {"title":"A","timestamp":1700000000},
              {"title":"B","timestamp":1700500000},
              {"title":"A","extra":true,"timestamp":1701000000}
            ]"#,
        )
        .expect("json");
        let mut keys = BTreeSet::new();
        collect_surviving_timestamps(&raw, &mut keys);
        assert_eq!(keys.len(), 2);
        assert!(keys.contains(
            &timestamp_canonical_key(&Number::from(1700000000u64), TimestampUnit::Seconds)
                .expect("first key")
        ));
        assert!(!keys.contains(
            &timestamp_canonical_key(&Number::from(1700500000u64), TimestampUnit::Seconds)
                .expect("dropped key")
        ));
        assert!(keys.contains(
            &timestamp_canonical_key(&Number::from(1701000000u64), TimestampUnit::Seconds)
                .expect("last key")
        ));
    }

    #[test]
    fn raw_shape_signature_matches_sanitized_shape_signature() {
        let raw: OrderedValue = serde_json::from_str(
            r#"[
              {"title":"Short","creation_timestamp":1700000000,"latitude":12,"media":[{"uri":"a"},{"uri":"a"}]},
              {"title":"Short","creation_timestamp":1700000001,"media":[]},
              {"title":"","latitude":12.5,"unknown":{"x":1}}
            ]"#,
        )
        .expect("json");
        let mut ctx = RedactionContext::new();
        let mut unknown_paths = BTreeSet::new();
        let sanitized = ctx.sanitize_value(raw.clone(), "root", None, &mut unknown_paths);
        assert_eq!(raw_shape_signature(&raw), shape_signature(&sanitized));
    }

    #[test]
    fn blank_text_length_newlines_repeated_values_and_timestamp_order_are_preserved() {
        let dir = tempfile::tempdir().expect("tempdir");
        let posts = r#"[
          {"timestamp":1700000000,"title":"Repeat me","data":[{"post":"Repeat me","id":12345,"timestamp":1704000000}]},
          {"timestamp":1701000000,"title":"Repeat me","extra":true,"data":[{"post":"Repeat me","id":12345,"timestamp":1704000000}]},
          {"timestamp":1702000000,"title":"","extra":true,"data":[{"post":"line one\nline two\nline three","id":12345,"timestamp":1704000000}]},
          {"timestamp":1703000000,"title":"   ","extra":true,"data":[{"post":"Caf\u00c3\u00a9","id":12345,"timestamp":1704000000}]}
        ]"#;
        let input = dir.path().join("raw.zip");
        fs::write(
            &input,
            zip_bytes(
                &[(
                    "your_facebook_activity/posts/your_posts__check_ins__photos_and_videos_1.json",
                    posts.as_bytes(),
                )],
                None,
            ),
        )
        .expect("write");
        let (output, _manifest) = run_to_temp(&[input], dir.path(), "features").expect("run");
        let (_, values, _) = read_zip_json(&output);
        let value = values.first().expect("value");
        let OrderedValue::Array(items) = value else {
            panic!("expected array");
        };
        assert_eq!(items.len(), 4);
        let mut strings = Vec::new();
        collect_strings(value, &mut strings);
        let repeat = strings.iter().filter(|text| *text == "Repeat me").count();
        assert_eq!(repeat, 0);
        // Same raw string ("Repeat me") repeated four times maps to one pseudonym.
        let pseudonym = strings
            .iter()
            .find(|text| {
                !text.is_empty() && strings.iter().filter(|other| *other == *text).count() == 4
            })
            .expect("pseudonym");
        assert_eq!(strings.iter().filter(|text| *text == pseudonym).count(), 4);
        // Blank strings and whitespace-only strings remain blank.
        assert!(strings.iter().any(|text| text.is_empty()));
        assert!(strings
            .iter()
            .any(|text| !text.is_empty() && text.chars().all(|c| c.is_whitespace())));
        // Newlines are preserved.
        assert!(strings.iter().any(|text| text.contains('\n')));
        // Mis-encoded characters are preserved.
        assert!(strings.iter().any(|text| text.contains("Ã©")));
        let mut timestamps = Vec::new();
        collect_timestamp_values(value, &mut timestamps);
        timestamps.sort_unstable();
        timestamps.dedup();
        assert_eq!(timestamps.len(), 5);
        for pair in timestamps.windows(2) {
            assert!(pair[1] > pair[0]);
            assert!(pair[1] - pair[0] <= 3_600);
        }
        assert!(timestamps
            .iter()
            .all(|value| !(1_700_000_000..=1_700_400_000).contains(value)));
    }

    fn collect_strings(value: &OrderedValue, out: &mut Vec<String>) {
        match value {
            OrderedValue::String(text) => out.push(text.clone()),
            OrderedValue::Array(values) => {
                for value in values {
                    collect_strings(value, out);
                }
            }
            OrderedValue::Object(entries) => {
                for (_, value) in entries {
                    collect_strings(value, out);
                }
            }
            _ => {}
        }
    }

    fn collect_timestamp_values(value: &OrderedValue, out: &mut Vec<i64>) {
        match value {
            OrderedValue::Array(values) => {
                for value in values {
                    collect_timestamp_values(value, out);
                }
            }
            OrderedValue::Object(entries) => {
                for (key, value) in entries {
                    if timestamp_unit(key).is_some() {
                        if let OrderedValue::Number(number) = value {
                            if let Some(value) = number.as_i64() {
                                out.push(value);
                            }
                        }
                    }
                    collect_timestamp_values(value, out);
                }
            }
            _ => {}
        }
    }

    #[test]
    fn zip_metadata_comments_extra_fields_and_entry_timestamps_are_sanitized() {
        let dir = tempfile::tempdir().expect("tempdir");
        let input = dir.path().join("raw.zip");
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        let mut options = FullFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .last_modified_time(
                DateTime::from_date_and_time(2024, 1, 2, 3, 4, 6).expect("valid datetime"),
            )
            .with_file_comment("Alice Secret entry comment");
        options
            .add_extra_data(0x5455, [1u8, 0, 0, 0, 0], false)
            .expect("extra data");
        writer
            .start_file("your_instagram_activity/media/posts_1.json", options)
            .expect("start");
        writer
            .write_all(
                br#"[{"title":"Alice Secret caption","creation_timestamp":1700000000,"media":[]}]"#,
            )
            .expect("write");
        writer
            .set_comment("Alice Secret archive comment")
            .expect("archive comment");
        let bytes = writer.finish().expect("finish").into_inner();
        fs::write(&input, bytes).expect("write input");
        let (output, _manifest) = run_to_temp(&[input], dir.path(), "metadata").expect("run");
        let raw_output = fs::read(&output).expect("read output");
        assert!(!String::from_utf8_lossy(&raw_output).contains("Alice Secret"));
        let mut archive = ZipArchive::new(Cursor::new(raw_output)).expect("output zip");
        for index in 0..archive.len() {
            let entry = archive.by_index(index).expect("entry");
            assert_eq!(entry.comment(), "");
            assert!(entry
                .extra_data()
                .map(|extra| extra.is_empty())
                .unwrap_or(true));
            assert_eq!(entry.last_modified(), Some(DateTime::default()));
        }
    }

    #[test]
    fn self_check_catches_raw_string_in_output_filename() {
        let dir = tempfile::tempdir().expect("tempdir");
        let raw =
            r#"[{"title":"LEAK_FILENAME_SECRET_99","creation_timestamp":1700000000,"media":[]}]"#;
        let input = dir.path().join("raw.zip");
        fs::write(
            &input,
            zip_bytes(
                &[("your_instagram_activity/media/posts_1.json", raw.as_bytes())],
                None,
            ),
        )
        .expect("write");
        let output_bytes = zip_bytes(&[("LEAK_FILENAME_SECRET_99.json", b"[]")], None);
        let selected = vec![SelectedFile {
            input_idx: 0,
            entry_idx: 0,
            canonical_path: "your_instagram_activity/media/posts_1.json".into(),
            output_path: "your_instagram_activity/media/posts_1.json".into(),
            family: Family::Instagram,
            kind: FileKind::InstagramPosts,
        }];
        let err = self_check(&[input], &selected, &output_bytes, b"{}", "summary")
            .expect_err("filename leak must be caught");
        assert!(err.to_string().contains("self-check"));
    }

    #[test]
    fn html_files_alongside_json_are_ignored() {
        let dir = tempfile::tempdir().expect("tempdir");
        let input = dir.path().join("mixed-input.zip");
        fs::write(
            &input,
            zip_bytes(
                &[
                    (
                        "your_instagram_activity/media/posts_1.json",
                        br#"[{"title":"Caption","creation_timestamp":1700000000,"media":[]}]"#,
                    ),
                    (
                        "your_instagram_activity/content/posts_1.html",
                        b"<html>Alice Secret html</html>",
                    ),
                ],
                None,
            ),
        )
        .expect("write");
        let (output, _manifest) = run_to_temp(&[input], dir.path(), "mixed-out").expect("run");
        let (names, _, _) = read_zip_json(&output);
        assert_eq!(names.len(), 1);
        assert!(names[0].ends_with("posts_1.json"));
    }

    #[test]
    fn zero_and_implausible_timestamp_sentinels_stay_zero() {
        let dir = tempfile::tempdir().expect("tempdir");
        let posts = r#"[{"title":"Caption","creation_timestamp":1700000000,"update_timestamp":2147483647,"timestamp_ms":2147483647000,"media":[]}]"#;
        let comments = r#"[{"media_owner":"alice","string_map_data":{"Comment":{"value":"Comment"},"Time":{"value":"","timestamp":0},"Media Owner":{"value":"alice","timestamp":0}}}]"#;
        let input = dir.path().join("raw.zip");
        fs::write(
            &input,
            zip_bytes(
                &[
                    (
                        "your_instagram_activity/media/posts_1.json",
                        posts.as_bytes(),
                    ),
                    (
                        "your_instagram_activity/comments/post_comments_1.json",
                        comments.as_bytes(),
                    ),
                ],
                None,
            ),
        )
        .expect("write");
        let (output, _manifest) = run_to_temp(&[input], dir.path(), "zero-ts").expect("run");
        let (_, values, _) = read_zip_json(&output);
        let mut timestamps = Vec::new();
        for value in &values {
            collect_timestamp_values(value, &mut timestamps);
        }
        assert!(timestamps.contains(&0));
        assert!(timestamps.iter().any(|value| *value > 0));
        assert!(timestamps.iter().all(|value| *value != 1_700_000_000));
    }

    #[test]
    fn preserves_only_contextual_parser_constants_and_matches_parser_paths() {
        let dir = tempfile::tempdir().expect("tempdir");
        let input = dir.path().join("raw.zip");
        fs::write(
            &input,
            zip_bytes(
                &[
                    (
                        "your_instagram_activity/media/posts.json",
                        br#"[{"title":"Caption","creation_timestamp":1700000000,"label_values":[{"label":"Has collaborators","value":"No"},{"label":"Caption","value":"Secret caption"},{"label":"You edited the caption after posting","value":"Yes"},{"label":"Comment","value":"Comment","timestamp":1700000000}]}]"#,
                    ),
                    (
                        "your_instagram_activity/media/igtv_videos_1.json",
                        br#"{"ig_igtv_media":[{"media":[{"uri":"media/igtv/secret.mp4","title":"Secret IGTV"}]}]}"#,
                    ),
                    (
                        "your_instagram_activity/media/archived_posts.json",
                        br#"{"archived_posts":[{"title":"Secret archived"}]}"#,
                    ),
                    (
                        "your_instagram_activity/media/stories.json",
                        br#"{"stories":[{"title":"Secret story"}]}"#,
                    ),
                    (
                        "your_instagram_activity/media/reels.json",
                        br#"{"reels":[{"title":"Secret reel"}]}"#,
                    ),
                    (
                        "your_facebook_activity/posts/your_posts.json",
                        br#"[{"timestamp":1700000010,"data":[{"post":"Secret FB post"}]}]"#,
                    ),
                    (
                        "your_facebook_activity/posts/status_updates.json",
                        br#"{"status_updates":[{"timestamp":1700000011,"data":[{"post":"Secret status"}]}]}"#,
                    ),
                    (
                        "posts/posts_on_other_pages_and_profiles.json",
                        br#"[{"timestamp":1700000012,"data":[{"post":"Secret other page"}]}]"#,
                    ),
                    (
                        "your_facebook_activity/groups/group_posts_and_comments.json",
                        br#"{"group_posts_v2":[{"timestamp":1700000013,"data":[{"post":"Secret group post"}]}]}"#,
                    ),
                    (
                        "your_facebook_activity/groups/your_comments_in_groups.json",
                        br#"{"group_comments_v2":[{"timestamp":1700000014,"data":[{"comment":{"comment":"Secret group comment"}}]}]}"#,
                    ),
                    (
                        "your_facebook_activity/comments_and_reactions/comments.json",
                        br#"{"comments_v2":[{"timestamp":1700000015,"data":[{"comment":{"comment":"Secret comment"}}]}]}"#,
                    ),
                ],
                None,
            ),
        )
        .expect("write");
        let (output, _manifest) = run_to_temp(&[input], dir.path(), "constants").expect("run");
        let (names, values, manifest) = read_zip_json(&output);
        for expected in [
            "your_instagram_activity/media/posts.json",
            "your_instagram_activity/media/igtv_videos_1.json",
            "your_instagram_activity/media/archived_posts.json",
            "your_instagram_activity/media/stories.json",
            "your_instagram_activity/media/reels.json",
            "your_facebook_activity/posts/your_posts.json",
            "your_facebook_activity/posts/status_updates.json",
            "posts/posts_on_other_pages_and_profiles.json",
            "your_facebook_activity/groups/group_posts_and_comments.json",
            "your_facebook_activity/groups/your_comments_in_groups.json",
            "your_facebook_activity/comments_and_reactions/comments.json",
        ] {
            assert!(
                names.iter().any(|name| name == expected),
                "missing {expected} in {names:?}"
            );
        }
        let serialized = serde_json::to_string(&values).expect("serialize");
        for wrapper in [
            "ig_igtv_media",
            "archived_posts",
            "stories",
            "reels",
            "status_updates",
            "group_posts_v2",
            "group_comments_v2",
            "comments_v2",
        ] {
            assert!(serialized.contains(wrapper), "missing wrapper {wrapper}");
        }
        assert!(!serialized.contains("Secret"));
        let index = names
            .iter()
            .position(|name| name == "your_instagram_activity/media/posts.json")
            .expect("posts output");
        let posts: serde_json::Value =
            serde_json::from_str(&serde_json::to_string(&values[index]).expect("serialize"))
                .expect("json");
        let record = &posts[0];
        assert_ne!(
            record["title"], "Caption",
            "user text must be pseudonymized"
        );
        let labels = record["label_values"].as_array().expect("labels");
        let caption = labels
            .iter()
            .find(|entry| entry["label"] == "Caption")
            .expect("Caption label survives sampling");
        let comment = labels
            .iter()
            .find(|entry| entry["label"] == "Comment")
            .expect("Comment label survives sampling");
        assert_ne!(caption["value"], "Secret caption");
        assert_ne!(
            comment["value"], "Comment",
            "known label constants pass only in a label field"
        );
        assert!(!manifest.contains("Secret"));
        assert!(!serialized.contains("Has collaborators"));
        assert!(!serialized.contains("You edited"));
        assert!(!manifest.contains("Has collaborators"));
        assert!(!manifest.contains("You edited"));
    }

    #[test]
    fn media_uri_redaction_preserves_normalized_stem_equality() {
        let dir = tempfile::tempdir().expect("tempdir");
        let input = dir.path().join("raw.zip");
        fs::write(
            &input,
            zip_bytes(
                &[
                    (
                        "your_instagram_activity/media/posts.json",
                        br#"[{"title":"A","creation_timestamp":1700000000,"media":[{"uri":"media/posts/album/My_Photo.JPG?token=1"}]}]"#,
                    ),
                    (
                        "your_instagram_activity/media/archived_posts.json",
                        br#"{"archived_posts":[{"title":"B","creation_timestamp":1700000001,"media":[{"uri":"photos_and_videos/other/My_Photo.webp"}]}]}"#,
                    ),
                    (
                        "your_instagram_activity/media/stories.json",
                        br#"{"stories":[{"title":"C","uri":"media/stories/image.jpg"}]}"#,
                    ),
                ],
                None,
            ),
        )
        .expect("write");
        let (output, _manifest) = run_to_temp(&[input], dir.path(), "media-stems").expect("run");
        let (names, values, manifest) = read_zip_json(&output);
        let uri_for = |path: &str| -> String {
            let index = names
                .iter()
                .position(|name| name == path)
                .expect("output path");
            let value: serde_json::Value =
                serde_json::from_str(&serde_json::to_string(&values[index]).expect("serialize"))
                    .expect("json");
            if path.ends_with("archived_posts.json") {
                value["archived_posts"][0]["media"][0]["uri"]
                    .as_str()
                    .expect("archived uri")
                    .to_owned()
            } else if path.ends_with("posts.json") {
                value[0]["media"][0]["uri"]
                    .as_str()
                    .expect("posts uri")
                    .to_owned()
            } else {
                value["stories"][0]["uri"]
                    .as_str()
                    .expect("story uri")
                    .to_owned()
            }
        };
        let posts_uri = uri_for("your_instagram_activity/media/posts.json");
        let archived_uri = uri_for("your_instagram_activity/media/archived_posts.json");
        assert!(!posts_uri.is_empty());
        assert_eq!(
            posts_uri, archived_uri,
            "directory, query and extension are ignored"
        );
        assert_eq!(
            uri_for("your_instagram_activity/media/stories.json"),
            "",
            "generic media stems are dropped"
        );
        let serialized = serde_json::to_string(&values).expect("serialize");
        for raw in [
            "My_Photo",
            "album",
            "photos_and_videos",
            "image.jpg",
            "token=1",
        ] {
            assert!(!serialized.contains(raw));
            assert!(!manifest.contains(raw));
        }
    }

    #[test]
    fn unrecognized_json_counts_and_missing_categories_are_reported_without_names_in_output() {
        let dir = tempfile::tempdir().expect("tempdir");
        let input = dir.path().join("raw.zip");
        fs::write(
            &input,
            zip_bytes(
                &[
                    (
                        "your_instagram_activity/media/posts_1.json",
                        br#"[{"title":"Caption","creation_timestamp":1700000000,"media":[]}]"#,
                    ),
                    (
                        "your_instagram_activity/media/igtv_videos.json",
                        br#"{"ig_igtv_media":[{"media":[{"uri":"media/igtv/secret.mp4","title":"Secret IGTV caption"}]}]}"#,
                    ),
                    (
                        "your_instagram_activity/media/unknown_ig_new.json",
                        br#"[{"title":"Secret IG unknown"}]"#,
                    ),
                    (
                        "your_facebook_activity/posts/unknown_new.json",
                        br#"[{"title":"Secret FB unknown"}]"#,
                    ),
                    (
                        "your_facebook_activity/messages/thread.json",
                        br#"[{"title":"Secret DM ignored"}]"#,
                    ),
                    (
                        "your_instagram_activity/ads_information/ads.json",
                        br#"[{"title":"Secret ads"}]"#,
                    ),
                    (
                        "__MACOSX/your_instagram_activity/media/._igtv_videos.json",
                        br#"[{"title":"Secret mac metadata"}]"#,
                    ),
                    ("random/other.json", br#"[{"title":"Secret irrelevant"}]"#),
                ],
                None,
            ),
        )
        .expect("write");
        let output = dir.path().join("unrecognized-out.zip");
        run(Args {
            output: output.clone(),
            manifest: None,
            allow_inside_repo: true,
            list_unrecognized: true,
            inputs: vec![input.clone(), input],
        })
        .expect("run");
        let (names, values, manifest) = read_zip_json(&output);
        assert_eq!(names.len(), 2);
        let manifest_json: serde_json::Value =
            serde_json::from_str(&manifest).expect("manifest json");
        assert_eq!(manifest_json["unrecognizedJsonCounts"]["InstagramJson"], 1);
        assert_eq!(manifest_json["unrecognizedJsonCounts"]["FacebookJson"], 1);
        let instagram_missing = manifest_json["missingCategories"]["InstagramJson"]
            .as_array()
            .expect("instagram missing");
        assert_eq!(
            instagram_missing,
            &vec![
                serde_json::json!("archived_posts"),
                serde_json::json!("stories"),
                serde_json::json!("comments"),
            ]
        );
        let facebook_missing = manifest_json["missingCategories"]["FacebookJson"]
            .as_array()
            .expect("facebook missing");
        assert_eq!(
            facebook_missing,
            &vec![
                serde_json::json!("posts"),
                serde_json::json!("comments"),
                serde_json::json!("groups"),
            ]
        );
        let serialized = serde_json::to_string(&values).expect("serialize");
        for raw in [
            "unknown_ig_new.json",
            "unknown_new.json",
            "thread.json",
            "other.json",
            "ads.json",
            "._igtv_videos.json",
            "Secret IGTV caption",
            "Secret IG unknown",
            "Secret FB unknown",
            "Secret DM ignored",
            "Secret irrelevant",
            "Secret ads",
            "Secret mac metadata",
        ] {
            assert!(!manifest.contains(raw));
            assert!(!serialized.contains(raw));
        }
    }
}
