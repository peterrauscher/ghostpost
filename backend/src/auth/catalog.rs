//! Static platform / onboarding catalog aligned with app domain unions.

use serde::Serialize;

pub const CURRENT_DISCLOSURE_VERSION: &str = "2026-07-23";
pub const PLATFORMS_REVISION: &str = "2026-11-18";

pub const COMING_UP_IDS: &[&str] = &[
    "rush",
    "college_apps",
    "job_interviews",
    "friends_family",
    "just_concerned",
    "something_else",
    "internships",
    "career_change",
    "background_check",
];

pub fn is_known_concern(id: &str) -> bool {
    scan_policy::offered().any(|category| category.id == id)
}

pub const ARCHIVE_ENABLED_PLATFORMS: &[&str] = &["reddit", "x", "instagram", "tiktok"];

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlatformOption {
    pub id: &'static str,
    pub label: &'static str,
    pub glyph: &'static str,
    pub color: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub use_image: Option<bool>,
    pub archive_enabled: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct LabeledOption {
    pub id: &'static str,
    pub label: &'static str,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlatformsCatalog {
    pub revision: &'static str,
    pub platforms: Vec<PlatformOption>,
    pub coming_up_options: Vec<LabeledOption>,
    pub concern_options: Vec<LabeledOption>,
}

pub fn platforms_catalog() -> PlatformsCatalog {
    PlatformsCatalog {
        revision: PLATFORMS_REVISION,
        platforms: vec![
            PlatformOption {
                id: "facebook",
                label: "Facebook",
                glyph: "f",
                color: "#0866FF",
                use_image: None,
                archive_enabled: false,
            },
            PlatformOption {
                id: "reddit",
                label: "Reddit",
                glyph: "●",
                color: "#FF4500",
                use_image: None,
                archive_enabled: true,
            },
            PlatformOption {
                id: "instagram",
                label: "Instagram",
                glyph: "ig",
                color: "#E1306C",
                use_image: Some(true),
                archive_enabled: true,
            },
            PlatformOption {
                id: "tiktok",
                label: "TikTok",
                glyph: "♪",
                color: "#111111",
                use_image: Some(true),
                archive_enabled: true,
            },
            PlatformOption {
                id: "x",
                label: "X",
                glyph: "𝕏",
                color: "#111111",
                use_image: Some(true),
                archive_enabled: true,
            },
        ],
        coming_up_options: vec![
            LabeledOption {
                id: "rush",
                label: "Rush",
            },
            LabeledOption {
                id: "college_apps",
                label: "College applications",
            },
            LabeledOption {
                id: "job_interviews",
                label: "Job interviews",
            },
            LabeledOption {
                id: "friends_family",
                label: "Social or family events",
            },
            LabeledOption {
                id: "just_concerned",
                label: "Nothing specific yet",
            },
            LabeledOption {
                id: "something_else",
                label: "Another upcoming event",
            },
            LabeledOption {
                id: "internships",
                label: "Internships",
            },
            LabeledOption {
                id: "career_change",
                label: "A new job or career move",
            },
            LabeledOption {
                id: "background_check",
                label: "A background check",
            },
        ],
        concern_options: vec![
            LabeledOption {
                id: "inappropriate_language",
                label: "Inappropriate language",
            },
            LabeledOption {
                id: "underage_drinking",
                label: "Underage drinking",
            },
            LabeledOption {
                id: "drug_use",
                label: "Drug use",
            },
            LabeledOption {
                id: "hate",
                label: "Hate or harassment",
            },
            LabeledOption {
                id: "political_takes",
                label: "Political posts",
            },
            LabeledOption {
                id: "controversial_topics",
                label: "Controversial posts",
            },
            LabeledOption {
                id: "negativity",
                label: "Negative posts",
            },
            LabeledOption {
                id: "public_image",
                label: "Risky or unprofessional behavior",
            },
        ],
    }
}

pub fn is_known_coming_up(id: &str) -> bool {
    COMING_UP_IDS.contains(&id)
}

pub fn is_archive_enabled_platform(id: &str) -> bool {
    ARCHIVE_ENABLED_PLATFORMS.contains(&id)
}

pub fn is_known_platform(id: &str) -> bool {
    matches!(id, "facebook" | "reddit" | "instagram" | "tiktok" | "x")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_offered_concern_has_one_label() {
        let catalog = platforms_catalog();
        let labels: HashSet<&str> = catalog
            .concern_options
            .iter()
            .map(|option| option.id)
            .collect();
        let offered: HashSet<&str> = scan_policy::offered().map(|category| category.id).collect();
        assert_eq!(labels, offered);
        assert!(catalog
            .concern_options
            .iter()
            .all(|option| !option.label.is_empty()));
    }
}
