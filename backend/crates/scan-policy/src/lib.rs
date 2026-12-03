//! Categories a scan may flag, the reason codes each one allows, and the risk
//! ceiling. Judgment tie-break order: the first row wins a tie in the classifier.
//!
//! This is not onboarding display order, and not the order `sort_concerns` uses.
//! `other` is an accepted input id with no row: it is never judged and never a
//! result category.

/// Accepted on input, never a result category, never judged.
pub const OTHER: &str = "other";

/// Highest risk a flag in a category may carry. Declaration order is severity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Risk {
    Low,
    Medium,
    High,
}

impl Risk {
    pub fn as_str(self) -> &'static str {
        match self {
            Risk::Low => "low",
            Risk::Medium => "medium",
            Risk::High => "high",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "low" => Some(Risk::Low),
            "medium" => Some(Risk::Medium),
            "high" => Some(Risk::High),
            _ => None,
        }
    }

    /// Whether `assigned` is within this ceiling.
    pub fn allows(self, assigned: Self) -> bool {
        assigned <= self
    }
}

/// A reason code and the fixed explanation stored with a flag.
#[derive(Debug, Clone, Copy)]
pub struct Reason {
    pub code: &'static str,
    /// User-facing, and valid for authored and amplified posts. Never "you wrote".
    pub summary: &'static str,
}

/// One result category. `offered` is false for legacy ids onboarding no longer shows.
#[derive(Debug, Clone, Copy)]
pub struct Category {
    pub id: &'static str,
    pub offered: bool,
    pub max_risk: Risk,
    /// Choice order: the first code is the default when the classifier does not ask.
    pub reasons: &'static [Reason],
}

const INAPPROPRIATE_LANGUAGE: &[Reason] = &[
    Reason {
        code: "targeted_insult",
        summary: "Directs an insult at a specific person or group.",
    },
    Reason {
        code: "slur_or_dehumanization",
        summary: "Uses a slur or dehumanizing language.",
    },
    Reason {
        code: "threat_or_incitement",
        summary: "Contains a threat or encourages harm.",
    },
    Reason {
        code: "explicit_sexual_language",
        summary: "Contains explicit sexual language.",
    },
];

const HATE: &[Reason] = &[
    Reason {
        code: "hateful_or_dehumanizing_content",
        summary: "Uses hateful or dehumanizing language toward a person or group.",
    },
    Reason {
        code: "targeted_harassment",
        summary: "Targets a specific person or group with harassment.",
    },
];

const UNDERAGE_DRINKING: &[Reason] = &[Reason {
    code: "underage_drinking_evidence",
    summary: "States or shows drinking while under the legal drinking age.",
}];

const DRUG_USE: &[Reason] = &[Reason {
    code: "risky_drug_use",
    summary: "Promotes or describes illicit or risky drug use.",
}];

const DRINKING_DRUGS: &[Reason] = &[Reason {
    code: "risky_alcohol_or_drug_content",
    summary: "Promotes or describes risky alcohol or drug use.",
}];

const NEGATIVITY: &[Reason] = &[Reason {
    code: "sustained_hostility",
    summary: "Shows contempt or hostility toward someone.",
}];

const POLITICAL_TAKES: &[Reason] = &[Reason {
    code: "political_advocacy",
    summary: "Takes a clear political position.",
}];

const CONTROVERSIAL_TOPICS: &[Reason] = &[Reason {
    code: "polarizing_advocacy",
    summary: "Advocates a position on a polarizing topic.",
}];

const PUBLIC_IMAGE: &[Reason] = &[
    Reason {
        code: "admitted_misconduct",
        summary: "Admits to or endorses deceptive, dangerous, or seriously irresponsible conduct.",
    },
    Reason {
        code: "serious_unprofessional_conduct",
        summary: "Describes seriously unprofessional conduct.",
    },
];

pub const CATEGORIES: &[Category] = &[
    Category {
        id: "inappropriate_language",
        offered: true,
        max_risk: Risk::High,
        reasons: INAPPROPRIATE_LANGUAGE,
    },
    Category {
        id: "hate",
        offered: true,
        max_risk: Risk::High,
        reasons: HATE,
    },
    Category {
        id: "underage_drinking",
        offered: true,
        max_risk: Risk::Medium,
        reasons: UNDERAGE_DRINKING,
    },
    Category {
        id: "drug_use",
        offered: true,
        max_risk: Risk::High,
        reasons: DRUG_USE,
    },
    // Legacy combined concern. Onboarding offers `underage_drinking` and `drug_use`.
    Category {
        id: "drinking_drugs",
        offered: false,
        max_risk: Risk::High,
        reasons: DRINKING_DRUGS,
    },
    Category {
        id: "negativity",
        offered: true,
        max_risk: Risk::High,
        reasons: NEGATIVITY,
    },
    Category {
        id: "political_takes",
        offered: true,
        max_risk: Risk::Medium,
        reasons: POLITICAL_TAKES,
    },
    Category {
        id: "controversial_topics",
        offered: true,
        max_risk: Risk::Low,
        reasons: CONTROVERSIAL_TOPICS,
    },
    Category {
        id: "public_image",
        offered: true,
        max_risk: Risk::High,
        reasons: PUBLIC_IMAGE,
    },
];

pub fn category(id: &str) -> Option<&'static Category> {
    CATEGORIES.iter().find(|category| category.id == id)
}

pub fn offered() -> impl Iterator<Item = &'static Category> {
    CATEGORIES.iter().filter(|category| category.offered)
}

pub fn result_categories() -> impl Iterator<Item = &'static str> {
    CATEGORIES.iter().map(|category| category.id)
}

pub fn reasons_for(id: &str) -> Option<&'static [Reason]> {
    category(id).map(|category| category.reasons)
}

pub fn reason(code: &str) -> Option<&'static Reason> {
    CATEGORIES
        .iter()
        .flat_map(|category| category.reasons)
        .find(|reason| reason.code == code)
}

pub fn reason_codes() -> impl Iterator<Item = &'static str> {
    CATEGORIES
        .iter()
        .flat_map(|category| category.reasons)
        .map(|reason| reason.code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn ids_and_reason_codes_are_unique_and_other_is_not_a_category() {
        let ids: HashSet<&str> = result_categories().collect();
        assert_eq!(ids.len(), CATEGORIES.len());
        assert!(!ids.contains(OTHER));
        assert!(category(OTHER).is_none());

        let codes: Vec<&str> = reason_codes().collect();
        let unique: HashSet<&str> = codes.iter().copied().collect();
        assert_eq!(unique.len(), codes.len());
        assert!(CATEGORIES
            .iter()
            .all(|category| !category.reasons.is_empty()));
    }

    #[test]
    fn drinking_drugs_is_a_result_category_onboarding_does_not_offer() {
        let legacy = category("drinking_drugs").expect("legacy category");
        assert!(!legacy.offered);
        assert!(!offered().any(|category| category.id == "drinking_drugs"));
        assert!(result_categories().any(|id| id == "drinking_drugs"));
    }
}
