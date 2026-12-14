//! Ported from referenences/vendor/skills/tests/resolve-skills-to-remove.test.ts - step 1: tests only, lib is todo!() stubs.
use skills::commands::remove::resolve_skills_to_remove;
use std::collections::HashMap;

#[test]
fn matches_plugin_lock_key_against_sanitized_folder() {
    assert_eq!(
        resolve_skills_to_remove(
            &["ce:review".into()],
            &["ce-review".into()],
            &["ce:review".into()],
            &HashMap::new()
        ),
        ["ce:review"]
    );
}

#[test]
fn sanitized_request_resolves_to_lock_key() {
    assert_eq!(
        resolve_skills_to_remove(
            &["ce-review".into()],
            &["ce-review".into()],
            &["ce:review".into()],
            &HashMap::new()
        ),
        ["ce:review"]
    );
}

#[test]
fn resolves_stale_lock_entry_without_folder() {
    assert_eq!(
        resolve_skills_to_remove(
            &["ce:review".into()],
            &[],
            &["ce:review".into()],
            &HashMap::new()
        ),
        ["ce:review"]
    );
}

#[test]
fn prefers_lock_key_over_folder_identity() {
    assert!(!resolve_skills_to_remove(
        &["ce:review".into()],
        &["ce-review".into()],
        &["ce:review".into()],
        &HashMap::new()
    )
    .contains(&"ce-review".to_string()));
}

#[test]
fn resolves_ordinary_skill() {
    assert_eq!(
        resolve_skills_to_remove(
            &["my-skill".into()],
            &["my-skill".into()],
            &["my-skill".into()],
            &HashMap::new()
        ),
        ["my-skill"]
    );
}

#[test]
fn falls_back_to_folder_when_lock_empty() {
    assert_eq!(
        resolve_skills_to_remove(
            &["ce:review".into()],
            &["ce-review".into()],
            &[],
            &HashMap::new()
        ),
        ["ce-review"]
    );
}

#[test]
fn matches_case_insensitively() {
    assert_eq!(
        resolve_skills_to_remove(
            &["CE:Review".into()],
            &["ce-review".into()],
            &["ce:review".into()],
            &HashMap::new()
        ),
        ["ce:review"]
    );
}

#[test]
fn returns_empty_when_nothing_matches() {
    assert!(resolve_skills_to_remove(
        &["does-not-exist".into()],
        &["ce-review".into()],
        &["ce:review".into()],
        &HashMap::new()
    )
    .is_empty());
}

#[test]
fn deduplicates_requests_for_same_identity() {
    assert_eq!(
        resolve_skills_to_remove(
            &["ce:review".into(), "ce-review".into()],
            &["ce-review".into()],
            &["ce:review".into()],
            &HashMap::new()
        ),
        ["ce:review"]
    );
}

#[test]
fn resolves_all_candidates_for_bulk_request() {
    let installed = vec!["ce-review".to_string(), "my-skill".to_string()];
    let lock_keys = vec!["ce:review".to_string(), "my-skill".to_string()];
    let requested = [installed.clone(), lock_keys.clone()].concat();
    let mut result = resolve_skills_to_remove(&requested, &installed, &lock_keys, &HashMap::new());
    result.sort();
    assert_eq!(result, ["ce:review", "my-skill"]);
}

#[test]
fn expands_exact_source_and_prefers_skill_name() {
    let keys = vec!["a".to_string(), "b".to_string(), "c".to_string()];
    let sources = HashMap::from([
        ("a".to_string(), Some("owner/repo".to_string())),
        ("b".to_string(), Some("owner/repo".to_string())),
        ("c".to_string(), Some("other".to_string())),
    ]);
    let mut result = resolve_skills_to_remove(&["owner/repo".into()], &[], &keys, &sources);
    result.sort();
    assert_eq!(result, ["a", "b"]);
    assert_eq!(
        resolve_skills_to_remove(
            &["c".into()],
            &["c".into()],
            &keys,
            &HashMap::from([("c".to_string(), Some("c".to_string()))])
        ),
        ["c"]
    );
}
