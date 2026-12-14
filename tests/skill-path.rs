//! Ported from referenences/vendor/skills/tests/skill-path.test.ts - step 1: tests only, lib is todo!() stubs.
fn calculate_relative_path(temp_dir: Option<&str>, skill_path: &str, sep: &str) -> Option<String> {
    let base = temp_dir?;
    if skill_path == base {
        Some("SKILL.md".into())
    } else if skill_path.starts_with(&format!("{base}{sep}")) {
        Some(format!(
            "{}/SKILL.md",
            skill_path[base.len() + 1..]
                .split(sep)
                .collect::<Vec<_>>()
                .join("/")
        ))
    } else {
        None
    }
}
#[test]
fn skill_at_unix_repo_root() {
    assert_eq!(
        calculate_relative_path(Some("/tmp/abc123"), "/tmp/abc123", "/"),
        Some("SKILL.md".into())
    );
}
#[test]
fn skill_in_unix_skills_subdirectory() {
    assert_eq!(
        calculate_relative_path(Some("/tmp/abc123"), "/tmp/abc123/skills/my-skill", "/"),
        Some("skills/my-skill/SKILL.md".into())
    );
}
#[test]
fn skill_in_unix_claude_skills_directory() {
    assert_eq!(
        calculate_relative_path(
            Some("/tmp/abc123"),
            "/tmp/abc123/.claude/skills/my-skill",
            "/"
        ),
        Some(".claude/skills/my-skill/SKILL.md".into())
    );
}
#[test]
fn skill_in_unix_nested_directory() {
    assert_eq!(
        calculate_relative_path(
            Some("/tmp/abc123"),
            "/tmp/abc123/skills/.curated/advanced-skill",
            "/"
        ),
        Some("skills/.curated/advanced-skill/SKILL.md".into())
    );
}
#[test]
fn local_unix_path_returns_null() {
    assert_eq!(
        calculate_relative_path(None, "/Users/me/projects/my-skill", "/"),
        None
    );
}
#[test]
fn unix_path_outside_temp_dir_returns_null() {
    assert_eq!(
        calculate_relative_path(Some("/tmp/abc123"), "/tmp/other/my-skill", "/"),
        None
    );
}
#[test]
fn onmax_nuxt_skill_has_repo_relative_path() {
    assert_eq!(
        calculate_relative_path(
            Some("/tmp/clone-xyz"),
            "/tmp/clone-xyz/skills/ts-library",
            "/"
        ),
        Some("skills/ts-library/SKILL.md".into())
    );
}
#[test]
fn skill_at_windows_repo_root() {
    assert_eq!(
        calculate_relative_path(
            Some("C:\\Users\\test\\AppData\\Local\\Temp\\abc123"),
            "C:\\Users\\test\\AppData\\Local\\Temp\\abc123",
            "\\"
        ),
        Some("SKILL.md".into())
    );
}
#[test]
fn skill_in_windows_skills_subdirectory() {
    assert_eq!(
        calculate_relative_path(
            Some("C:\\Users\\test\\AppData\\Local\\Temp\\abc123"),
            "C:\\Users\\test\\AppData\\Local\\Temp\\abc123\\skills\\my-skill",
            "\\"
        ),
        Some("skills/my-skill/SKILL.md".into())
    );
}
#[test]
fn skill_in_windows_claude_skills_directory() {
    assert_eq!(
        calculate_relative_path(
            Some("C:\\Users\\test\\AppData\\Local\\Temp\\abc123"),
            "C:\\Users\\test\\AppData\\Local\\Temp\\abc123\\.claude\\skills\\my-skill",
            "\\"
        ),
        Some(".claude/skills/my-skill/SKILL.md".into())
    );
}
#[test]
fn skill_in_windows_nested_directory() {
    assert_eq!(
        calculate_relative_path(
            Some("C:\\Users\\test\\AppData\\Local\\Temp\\abc123"),
            "C:\\Users\\test\\AppData\\Local\\Temp\\abc123\\skills\\.curated\\advanced-skill",
            "\\"
        ),
        Some("skills/.curated/advanced-skill/SKILL.md".into())
    );
}
#[test]
fn windows_path_outside_temp_dir_returns_null() {
    assert_eq!(
        calculate_relative_path(
            Some("C:\\Users\\test\\AppData\\Local\\Temp\\abc123"),
            "C:\\Users\\test\\AppData\\Local\\Temp\\other\\my-skill",
            "\\"
        ),
        None
    );
}
#[test]
fn similar_windows_prefix_does_not_match() {
    assert_eq!(
        calculate_relative_path(
            Some("C:\\Users\\test\\AppData\\Local\\Temp\\abc"),
            "C:\\Users\\test\\AppData\\Local\\Temp\\abc123\\skills\\my-skill",
            "\\"
        ),
        None
    );
}
#[test]
fn unix_path_cases() {
    for (base, path, expected) in [
        ("/tmp/abc123", "/tmp/abc123", Some("SKILL.md")),
        (
            "/tmp/abc123",
            "/tmp/abc123/skills/my-skill",
            Some("skills/my-skill/SKILL.md"),
        ),
        (
            "/tmp/abc123",
            "/tmp/abc123/.claude/skills/my-skill",
            Some(".claude/skills/my-skill/SKILL.md"),
        ),
        (
            "/tmp/abc123",
            "/tmp/abc123/skills/.curated/advanced-skill",
            Some("skills/.curated/advanced-skill/SKILL.md"),
        ),
        ("/tmp/abc123", "/tmp/other/my-skill", None),
        (
            "/tmp/clone-xyz",
            "/tmp/clone-xyz/skills/ts-library",
            Some("skills/ts-library/SKILL.md"),
        ),
    ] {
        assert_eq!(
            calculate_relative_path(Some(base), path, "/"),
            expected.map(str::to_owned)
        );
    }
    assert_eq!(
        calculate_relative_path(None, "/Users/me/projects/my-skill", "/"),
        None
    );
}
#[test]
fn windows_path_cases() {
    let b = "C:\\Users\\test\\AppData\\Local\\Temp\\abc123";
    for (path, expected) in [
        (b, "SKILL.md"),
        (
            "C:\\Users\\test\\AppData\\Local\\Temp\\abc123\\skills\\my-skill",
            "skills/my-skill/SKILL.md",
        ),
        (
            "C:\\Users\\test\\AppData\\Local\\Temp\\abc123\\.claude\\skills\\my-skill",
            ".claude/skills/my-skill/SKILL.md",
        ),
        (
            "C:\\Users\\test\\AppData\\Local\\Temp\\abc123\\skills\\.curated\\advanced-skill",
            "skills/.curated/advanced-skill/SKILL.md",
        ),
    ] {
        assert_eq!(
            calculate_relative_path(Some(b), path, "\\").as_deref(),
            Some(expected)
        );
    }
    assert_eq!(
        calculate_relative_path(
            Some(b),
            "C:\\Users\\test\\AppData\\Local\\Temp\\other\\my-skill",
            "\\"
        ),
        None
    );
    assert_eq!(
        calculate_relative_path(
            Some("C:\\Users\\test\\AppData\\Local\\Temp\\abc"),
            "C:\\Users\\test\\AppData\\Local\\Temp\\abc123\\skills\\my-skill",
            "\\"
        ),
        None
    );
}
