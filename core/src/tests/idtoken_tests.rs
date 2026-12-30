use super::*;

#[test]
fn email_verified_accepts_bool_and_string() {
    assert!(parse_email_verified(Some(&Value::Bool(true))));
    assert!(!parse_email_verified(Some(&Value::Bool(false))));
    assert!(parse_email_verified(Some(&Value::String("TRUE".into()))));
    assert!(!parse_email_verified(Some(&Value::String("no".into()))));
    assert!(!parse_email_verified(None));
}

#[test]
fn groups_accept_array_string_and_junk() {
    let mut extra = Map::new();
    extra.insert("groups".into(), serde_json::json!(["a", 1, "b"]));
    assert_eq!(extract_groups(&extra, "groups"), vec!["a", "b"]);

    extra.insert("groups".into(), serde_json::json!("solo"));
    assert_eq!(extract_groups(&extra, "groups"), vec!["solo"]);

    extra.insert("groups".into(), serde_json::json!({"nested": true}));
    assert!(extract_groups(&extra, "groups").is_empty());
}

#[test]
fn group_count_and_length_are_capped() {
    let mut extra = Map::new();
    let many: Vec<String> = (0..300).map(|i| format!("g{i}")).collect();
    extra.insert("groups".into(), serde_json::json!(many));
    assert_eq!(extract_groups(&extra, "groups").len(), MAX_GROUPS);

    extra.insert("groups".into(), serde_json::json!(["x".repeat(1000)]));
    assert_eq!(extract_groups(&extra, "groups")[0].len(), MAX_GROUP_LEN);
}

#[test]
fn control_characters_are_stripped_from_names() {
    assert_eq!(clean_text("a\nb\tc", 100), "abc");
    assert_eq!(clean_text("  padded  ", 100), "padded");
    assert_eq!(clean_text("truncate-me", 4), "trun");
}
