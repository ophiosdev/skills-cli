//! Ported from referenences/vendor/skills/tests/skills-field.test.ts
use serde_json::json;
use skills::skills::package_field::{parse_skills_field, NpmSkillsEntry};
use skills::types::SourceKind;

#[test]
fn parses_npm_strings_and_objects() {
    let parsed = parse_skills_field(
        &[
            json!("npm:@vueuse/skills"),
            json!({"source": "npm:my-lib", "skills": ["a", "b"]}),
        ],
        "my-pack",
    )
    .unwrap();
    assert_eq!(
        parsed.npm,
        vec![
            NpmSkillsEntry {
                package: "@vueuse/skills".to_string(),
                skills: Vec::new(),
            },
            NpmSkillsEntry {
                package: "my-lib".to_string(),
                skills: vec!["a".to_string(), "b".to_string()],
            },
        ]
    );
    assert!(parsed.remote.is_empty());
    assert!(parsed.local.is_empty());
    assert!(parsed.errors.is_empty());
}

#[test]
fn parses_git_sources_with_skill_and_ref() {
    let parsed = parse_skills_field(
        &[
            json!("owner/repo@one"),
            json!({"source": "owner/repo", "ref": "v1", "skills": ["two"]}),
            json!("https://gitlab.com/group/repo/-/tree/main/skills"),
        ],
        ".",
    )
    .unwrap();
    assert!(parsed.errors.is_empty());
    assert_eq!(parsed.remote.len(), 3);

    let first = parsed.remote[0].parsed.as_ref().unwrap();
    assert_eq!(first.kind, SourceKind::Github);
    assert_eq!(first.url, "https://github.com/owner/repo.git");
    assert_eq!(parsed.remote[0].skills, vec!["one"]);

    let second = parsed.remote[1].parsed.as_ref().unwrap();
    assert_eq!(second.kind, SourceKind::Github);
    assert_eq!(second.r#ref.as_deref(), Some("v1"));
    assert_eq!(parsed.remote[1].skills, vec!["two"]);

    let third = parsed.remote[2].parsed.as_ref().unwrap();
    assert_eq!(third.kind, SourceKind::Gitlab);
    assert_eq!(third.r#ref.as_deref(), Some("main"));
    assert_eq!(third.subpath.as_deref(), Some("skills"));
    assert_eq!(parsed.remote[2].skills, Vec::<String>::new());
}

#[test]
fn rejects_sources_not_git_hosted() {
    let parsed = parse_skills_field(
        &[json!("./local"), json!("https://example.com/skills")],
        "my-pack",
    )
    .unwrap();
    let messages = parsed
        .errors
        .iter()
        .map(|e| e.message.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        messages,
        [
            "my-pack: \"./local\" is not a git source",
            "my-pack: \"https://example.com/skills\" is not a git source",
        ]
    );
    let codes = parsed
        .errors
        .iter()
        .map(|e| e.code.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        codes,
        [
            "SKILLS_PACKAGE_SKILLS_NOT_GIT_SOURCE",
            "SKILLS_PACKAGE_SKILLS_NOT_GIT_SOURCE",
        ]
    );
    assert!(parsed.npm.is_empty());
    assert!(parsed.remote.is_empty());
    assert!(parsed.local.is_empty());
}

#[test]
fn rejects_ref_on_source_that_already_has_one() {
    let parsed = parse_skills_field(
        &[
            json!({"source": "owner/repo#v1", "ref": "v2"}),
            json!({"source": "https://github.com/o/r/tree/main/x", "ref": "v2"}),
        ],
        ".",
    )
    .unwrap();
    let messages = parsed
        .errors
        .iter()
        .map(|e| e.message.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        messages,
        [
            ".: \"owner/repo#v1\" already has a ref; remove \"ref\"",
            ".: \"https://github.com/o/r/tree/main/x\" already has a ref; remove \"ref\"",
        ]
    );
    let codes = parsed
        .errors
        .iter()
        .map(|e| e.code.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        codes,
        [
            "SKILLS_PACKAGE_SKILLS_DUPLICATE_REF",
            "SKILLS_PACKAGE_SKILLS_DUPLICATE_REF",
        ]
    );
    assert!(parsed.npm.is_empty());
    assert!(parsed.remote.is_empty());
    assert!(parsed.local.is_empty());
}

#[test]
fn rejects_ref_on_npm_entry() {
    let parsed = parse_skills_field(&[json!({"source": "npm:x", "ref": "v1"})], "my-pack").unwrap();
    let messages = parsed
        .errors
        .iter()
        .map(|e| e.message.as_str())
        .collect::<Vec<_>>();
    assert_eq!(messages, ["my-pack: \"ref\" cannot be used with \"npm:x\""]);
    let codes = parsed
        .errors
        .iter()
        .map(|e| e.code.as_str())
        .collect::<Vec<_>>();
    assert_eq!(codes, ["SKILLS_PACKAGE_SKILLS_REF_NOT_ALLOWED"]);
    assert!(parsed.npm.is_empty());
    assert!(parsed.remote.is_empty());
    assert!(parsed.local.is_empty());
}

#[test]
fn rejects_malformed_entries_and_keeps_valid_one() {
    let parsed = parse_skills_field(
        &[
            json!(42),
            json!({"skills": ["a"]}),
            json!({"source": "npm:x", "skills": "a"}),
            json!("npm:ok"),
        ],
        ".",
    )
    .unwrap();
    let messages = parsed
        .errors
        .iter()
        .map(|e| e.message.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        messages,
        [
            ".: invalid \"skills\" entry 42",
            ".: invalid \"skills\" entry {\"skills\":[\"a\"]}",
            ".: invalid \"skills\" entry {\"source\":\"npm:x\",\"skills\":\"a\"}",
        ]
    );
    let codes = parsed
        .errors
        .iter()
        .map(|e| e.code.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        codes,
        [
            "SKILLS_PACKAGE_SKILLS_INVALID_ENTRY",
            "SKILLS_PACKAGE_SKILLS_INVALID_ENTRY",
            "SKILLS_PACKAGE_SKILLS_INVALID_ENTRY",
        ]
    );
    assert_eq!(
        parsed.npm,
        vec![NpmSkillsEntry {
            package: "ok".to_string(),
            skills: Vec::new(),
        }]
    );
    assert!(parsed.remote.is_empty());
    assert!(parsed.local.is_empty());
}
