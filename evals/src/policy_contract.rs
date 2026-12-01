use serde_json::Value;
use std::collections::HashSet;

fn enum_set(schema: &str, pointer: &str) -> HashSet<String> {
    let value: Value = serde_json::from_str(schema).expect("schema json");
    value
        .pointer(pointer)
        .unwrap_or_else(|| panic!("missing {pointer}"))
        .as_array()
        .unwrap_or_else(|| panic!("{pointer} is not an array"))
        .iter()
        .map(|item| {
            item.as_str()
                .unwrap_or_else(|| panic!("{pointer} has a non-string"))
                .to_string()
        })
        .collect()
}

#[test]
fn output_schema_enums_match_the_policy_table() {
    let schema = include_str!("../manifests/schemas/scan_output_v1.schema.json");
    let categories = enum_set(schema, "/$defs/category/enum");
    let expected: HashSet<String> = scan_policy::result_categories()
        .map(str::to_string)
        .collect();
    assert_eq!(categories, expected);
    let codes = enum_set(schema, "/$defs/reasonCode/enum");
    let expected_codes: HashSet<String> = scan_policy::reason_codes().map(str::to_string).collect();
    assert_eq!(codes, expected_codes);
}

#[test]
fn input_schema_concerns_are_result_categories_plus_other() {
    let schema = include_str!("../manifests/schemas/scan_input_v1.schema.json");
    let concerns = enum_set(schema, "/properties/policy/properties/concerns/items/enum");
    let mut expected: HashSet<String> = scan_policy::result_categories()
        .map(str::to_string)
        .collect();
    expected.insert(scan_policy::OTHER.to_string());
    assert_eq!(concerns, expected);
}
