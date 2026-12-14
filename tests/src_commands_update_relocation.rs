//! Ported from referenences/vendor/skills/src/commands/update/relocation.test.ts
use skills::commands::update::relocation::{
    resolve_skill_locations, resolve_tree_skill_path, DiscoveredSkillLocation, LockSkillLocation,
};
use std::collections::{HashMap, HashSet};

fn discovered(name: &str, path: &str) -> DiscoveredSkillLocation {
    DiscoveredSkillLocation {
        name: name.into(),
        skill_path: path.into(),
    }
}

fn locked(path: &str) -> HashMap<String, LockSkillLocation> {
    HashMap::from([(
        "swiftui-expert-skill".into(),
        LockSkillLocation {
            skill_path: Some(path.into()),
            ..Default::default()
        },
    )])
}

#[test]
fn keeps_unchanged_exact_path() {
    let result = resolve_skill_locations(
        &["swiftui-expert-skill".into()],
        &locked("skills/swiftui-expert-skill/SKILL.md"),
        &[discovered(
            "swiftui-expert-skill",
            "skills/swiftui-expert-skill/SKILL.md",
        )],
    );
    assert_eq!(
        result
            .resolved_paths
            .get("swiftui-expert-skill")
            .map(String::as_str),
        Some("skills/swiftui-expert-skill/SKILL.md")
    );
    assert_eq!(result.deleted_skills, Vec::<String>::new());
    assert_eq!(result.ambiguous_skills, Vec::<String>::new());
}

#[test]
fn resolves_unique_relocation_by_name() {
    let result = resolve_skill_locations(
        &["swiftui-expert-skill".into()],
        &locked("swiftui-expert-skill/SKILL.md"),
        &[discovered(
            "swiftui-expert-skill",
            "skills/swiftui-expert-skill/SKILL.md",
        )],
    );
    assert_eq!(
        result
            .resolved_paths
            .get("swiftui-expert-skill")
            .map(String::as_str),
        Some("skills/swiftui-expert-skill/SKILL.md")
    );
    assert_eq!(result.deleted_skills, Vec::<String>::new());
}

#[test]
fn matches_normalized_skill_names() {
    let lock = HashMap::from([(
        "SwiftUI Expert Skill".into(),
        LockSkillLocation {
            skill_path: Some("old/location/SKILL.md".into()),
            ..Default::default()
        },
    )]);
    let result = resolve_skill_locations(
        &["SwiftUI Expert Skill".into()],
        &lock,
        &[discovered("swiftui_expert_skill", "new/location/SKILL.md")],
    );
    assert_eq!(
        result
            .resolved_paths
            .get("SwiftUI Expert Skill")
            .map(String::as_str),
        Some("new/location/SKILL.md")
    );
}

#[test]
fn marks_missing_skill_as_deleted() {
    let result = resolve_skill_locations(
        &["swiftui-expert-skill".into()],
        &locked("swiftui-expert-skill/SKILL.md"),
        &[],
    );
    assert_eq!(result.deleted_skills, ["swiftui-expert-skill"]);
    assert_eq!(result.resolved_paths.len(), 0);
}

#[test]
fn fails_closed_when_multiple_paths_have_same_name() {
    let result = resolve_skill_locations(
        &["swiftui-expert-skill".into()],
        &locked("old/swiftui-expert-skill/SKILL.md"),
        &[
            discovered(
                "swiftui-expert-skill",
                "skills/swiftui-expert-skill/SKILL.md",
            ),
            discovered(
                "swiftui-expert-skill",
                "plugins/swiftui-expert-skill/SKILL.md",
            ),
        ],
    );
    assert_eq!(result.ambiguous_skills, ["swiftui-expert-skill"]);
    assert_eq!(result.deleted_skills, Vec::<String>::new());
    assert_eq!(result.resolved_paths.len(), 0);
}

#[test]
fn prefers_exact_locked_path_over_same_name_mirror() {
    let result = resolve_skill_locations(
        &["swiftui-expert-skill".into()],
        &locked("skills/swiftui-expert-skill/SKILL.md"),
        &[
            discovered(
                "swiftui-expert-skill",
                "skills/swiftui-expert-skill/SKILL.md",
            ),
            discovered(
                "swiftui-expert-skill",
                "plugins/swiftui-expert-skill/SKILL.md",
            ),
        ],
    );
    assert_eq!(
        result
            .resolved_paths
            .get("swiftui-expert-skill")
            .map(String::as_str),
        Some("skills/swiftui-expert-skill/SKILL.md")
    );
    assert_eq!(result.deleted_skills, Vec::<String>::new());
    assert_eq!(result.ambiguous_skills, Vec::<String>::new());
}

#[test]
fn normalizes_separators_before_exact_matching() {
    let result = resolve_skill_locations(
        &["swiftui-expert-skill".into()],
        &locked("skills\\swiftui-expert-skill\\SKILL.md"),
        &[discovered(
            "different-frontmatter-name",
            "skills/swiftui-expert-skill/SKILL.md",
        )],
    );
    assert_eq!(
        result
            .resolved_paths
            .get("swiftui-expert-skill")
            .map(String::as_str),
        Some("skills/swiftui-expert-skill/SKILL.md")
    );
    assert_eq!(result.deleted_skills, Vec::<String>::new());
}

#[test]
fn finds_renamed_skill_by_source_name() {
    let lock = HashMap::from([(
        "beta".into(),
        LockSkillLocation {
            skill_path: Some("skills/alpha/SKILL.md".into()),
            skill_name: Some("alpha".into()),
        },
    )]);
    let result = resolve_skill_locations(
        &["beta".into()],
        &lock,
        &[discovered("alpha", "skills/moved/alpha/SKILL.md")],
    );
    assert_eq!(
        result.resolved_paths.get("beta").map(String::as_str),
        Some("skills/moved/alpha/SKILL.md")
    );
    assert_eq!(result.deleted_skills, Vec::<String>::new());
}

#[test]
fn resolves_unique_case_insensitive_path_even_with_same_name_mirror() {
    let lock = HashMap::from([(
        "logs-support".into(),
        LockSkillLocation {
            skill_path: Some("logs-support/SKILL.md".into()),
            ..Default::default()
        },
    )]);
    let result = resolve_skill_locations(
        &["logs-support".into()],
        &lock,
        &[
            discovered("logs-support", "logs-support/skill.md"),
            discovered("logs-support", "mirrors/logs-support/skill.md"),
        ],
    );
    assert_eq!(
        result
            .resolved_paths
            .get("logs-support")
            .map(String::as_str),
        Some("logs-support/skill.md")
    );
    assert_eq!(result.deleted_skills, Vec::<String>::new());
    assert_eq!(result.ambiguous_skills, Vec::<String>::new());
}

#[test]
fn fails_closed_when_multiple_case_colliding_paths_match() {
    let lock = HashMap::from([(
        "logs-support".into(),
        LockSkillLocation {
            skill_path: Some("logs-support/SKILL.md".into()),
            ..Default::default()
        },
    )]);
    let result = resolve_skill_locations(
        &["logs-support".into()],
        &lock,
        &[
            discovered("renamed-a", "logs-support/skill.md"),
            discovered("renamed-b", "logs-support/Skill.md"),
            discovered("logs-support", "mirrors/logs-support/SKILL.md"),
        ],
    );
    assert_eq!(result.resolved_paths.len(), 0);
    assert_eq!(result.deleted_skills, Vec::<String>::new());
    assert_eq!(result.ambiguous_skills, ["logs-support"]);
}

#[test]
fn prefers_exact_path_over_case_variant() {
    let paths = HashSet::from([
        "logs-support/SKILL.md".into(),
        "logs-support/skill.md".into(),
    ]);
    assert_eq!(
        resolve_tree_skill_path(&paths, "logs-support/SKILL.md").as_deref(),
        Some("logs-support/SKILL.md")
    );
}

#[test]
fn resolves_unique_case_insensitive_filename_or_directory() {
    let paths = HashSet::from(["logs-support/skill.md".into(), "other/SKILL.md".into()]);
    assert_eq!(
        resolve_tree_skill_path(&paths, "logs-support/SKILL.md").as_deref(),
        Some("logs-support/skill.md")
    );
    assert_eq!(
        resolve_tree_skill_path(&paths, "Logs-Support/SKILL.md").as_deref(),
        Some("logs-support/skill.md")
    );
}

#[test]
fn returns_none_for_multiple_case_variants_without_exact_match() {
    let paths = HashSet::from([
        "logs-support/skill.md".into(),
        "logs-support/Skill.md".into(),
    ]);
    assert_eq!(
        resolve_tree_skill_path(&paths, "logs-support/SKILL.md"),
        None
    );
}

#[test]
fn returns_none_when_no_tree_path_matches() {
    let paths = HashSet::from(["other/skill.md".into()]);
    assert_eq!(
        resolve_tree_skill_path(&paths, "logs-support/SKILL.md"),
        None
    );
}
