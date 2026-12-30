//! Context-weighted review ranking (CRO-19).
//!
//! Risk remains the primary sort key in the review list. Within one risk
//! level, flags are ordered by a deterministic `rank_score` computed from the
//! scan-time concern selection and coming-up context:
//!
//! * concern selection is a set ("choose all that apply"), so order never
//!   matters; each selected concern in the flag's concern domain adds a small
//!   equal weight, which lets selecting an additional concern in the same
//!   domain move existing flags up without overriding coming-up context;
//! * coming-up adds a fixed boost per category and audience group; selecting
//!   several events in the same audience group counts once;
//! * unknown ids and duplicates are ignored.
//!
//! `RankingContext::new` canonicalizes arrays with the same `sort_concerns`
//! and `sort_coming_up` used by the scan policy, so input order is irrelevant
//! and stored snapshots are stable.

use crate::scan::dto::{sort_coming_up, sort_concerns};
use serde::Serialize;

/// Kept below the smallest coming-up boost gap (20) so concern breadth only
/// breaks ties or orders flags under neutral coming-up context.
const CONCERN_EMPHASIS_STEP: i32 = 2;

const CONCERN_DOMAINS: &[&[&str]] = &[
    &["inappropriate_language", "hate", "negativity"],
    &["underage_drinking", "drug_use", "drinking_drugs"],
    &["public_image"],
    &["political_takes", "controversial_topics"],
];

const PROFESSIONAL_BOOSTS: &[(&str, i32)] = &[
    ("public_image", 200),
    ("hate", 140),
    ("inappropriate_language", 120),
    ("drug_use", 100),
    ("underage_drinking", 100),
    ("drinking_drugs", 80),
    ("negativity", 60),
];

const COLLEGE_BOOSTS: &[(&str, i32)] = &[
    ("underage_drinking", 200),
    ("drug_use", 200),
    ("drinking_drugs", 160),
    ("public_image", 140),
    ("hate", 120),
    ("inappropriate_language", 80),
    ("negativity", 60),
    ("political_takes", 20),
    ("controversial_topics", 20),
];

const RUSH_BOOSTS: &[(&str, i32)] = &[
    ("underage_drinking", 200),
    ("drug_use", 200),
    ("drinking_drugs", 160),
    ("inappropriate_language", 120),
    ("hate", 100),
    ("negativity", 80),
    ("public_image", 60),
];

const SOCIAL_BOOSTS: &[(&str, i32)] = &[
    ("inappropriate_language", 160),
    ("hate", 140),
    ("political_takes", 140),
    ("controversial_topics", 120),
    ("negativity", 80),
    ("public_image", 80),
    ("underage_drinking", 60),
    ("drug_use", 60),
    ("drinking_drugs", 60),
];

/// Canonical scan-time context used for ranking and shown to clients.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RankingContext {
    pub concerns: Vec<String>,
    pub coming_up: Vec<String>,
}

impl RankingContext {
    pub fn new(concerns: &[String], coming_up: &[String]) -> Self {
        Self {
            concerns: sort_concerns(concerns),
            coming_up: sort_coming_up(coming_up),
        }
    }
}

fn domain_emphasis(category: &str, concerns: &[String]) -> i32 {
    let Some(domain) = CONCERN_DOMAINS
        .iter()
        .find(|domain| domain.contains(&category))
    else {
        return 0;
    };
    let selected = domain
        .iter()
        .filter(|concern| concerns.iter().any(|value| value == *concern))
        .count() as i32;
    CONCERN_EMPHASIS_STEP * selected
}

fn boost_for(boosts: &[(&str, i32)], category: &str) -> i32 {
    boosts
        .iter()
        .find(|(boosted_category, _)| *boosted_category == category)
        .map(|(_, boost)| *boost)
        .unwrap_or(0)
}

fn coming_up_boost(coming_up: &[String], category: &str) -> i32 {
    let has = |id: &str| coming_up.iter().any(|value| value == id);
    let mut boost = 0;
    if has("job_interviews")
        || has("internships")
        || has("career_change")
        || has("background_check")
    {
        boost += boost_for(PROFESSIONAL_BOOSTS, category);
    }
    if has("college_apps") {
        boost += boost_for(COLLEGE_BOOSTS, category);
    }
    if has("rush") {
        boost += boost_for(RUSH_BOOSTS, category);
    }
    if has("friends_family") {
        boost += boost_for(SOCIAL_BOOSTS, category);
    }
    boost
}

/// Context score within one risk level. Higher ranks first.
pub fn score(category: &str, context: &RankingContext) -> i32 {
    domain_emphasis(category, &context.concerns) + coming_up_boost(&context.coming_up, category)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context(concerns: &[&str], coming_up: &[&str]) -> RankingContext {
        let concerns: Vec<String> = concerns.iter().map(|v| v.to_string()).collect();
        let coming_up: Vec<String> = coming_up.iter().map(|v| v.to_string()).collect();
        RankingContext::new(&concerns, &coming_up)
    }

    #[test]
    fn context_is_canonical_for_any_selection_order() {
        let forward = context(
            &["negativity", "hate", "public_image", "other", "negativity"],
            &["job_interviews", "college_apps", "job_interviews"],
        );
        let reversed = context(
            &["other", "public_image", "negativity", "hate"],
            &["college_apps", "job_interviews"],
        );
        assert_eq!(forward, reversed);
        assert_eq!(
            score("negativity", &forward),
            score("negativity", &reversed)
        );
        assert_eq!(score("other", &forward), score("other", &reversed));
    }

    #[test]
    fn unknown_and_neutral_ids_do_not_change_a_category_score() {
        let with_extras = context(
            &["public_image", "not_a_concern"],
            &["just_concerned", "something_else", "not_an_event"],
        );
        let without_extras = context(&["public_image"], &[]);
        assert_eq!(
            score("public_image", &with_extras),
            score("public_image", &without_extras)
        );
        let with_other = context(&["public_image", "other"], &[]);
        assert_eq!(
            score("public_image", &with_other),
            score("public_image", &without_extras)
        );
        assert_eq!(score("other", &with_other), score("other", &without_extras));
    }

    #[test]
    fn same_audience_events_count_once_and_concerns_never_override_coming_up() {
        let one_event = context(&["public_image"], &["job_interviews"]);
        let same_group = context(
            &["public_image"],
            &[
                "job_interviews",
                "internships",
                "career_change",
                "background_check",
            ],
        );
        assert_eq!(
            score("public_image", &one_event),
            score("public_image", &same_group)
        );

        let all_concerns = context(
            &[
                "inappropriate_language",
                "underage_drinking",
                "drug_use",
                "hate",
                "drinking_drugs",
                "political_takes",
                "controversial_topics",
                "negativity",
                "public_image",
                "other",
            ],
            &["job_interviews"],
        );
        assert!(
            score("public_image", &all_concerns) > score("negativity", &all_concerns),
            "selecting every concern must not override the coming-up audience order"
        );
    }
}
