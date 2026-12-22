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

// Keep fixture paths native to the OS that runs the test.
fn temp_path(relative: &str) -> String {
    let mut path = std::env::temp_dir();
    path.extend(relative.split('/'));
    path.to_string_lossy().into_owned()
}

#[test]
fn temp_path_preserves_os_temp_directory() {
    assert_eq!(
        std::path::Path::new(&temp_path("abc123/skills/my-skill")),
        std::env::temp_dir()
            .join("abc123")
            .join("skills")
            .join("my-skill")
    );
}

#[cfg(unix)]
#[test]
fn skill_at_unix_repo_root() {
    assert_eq!(
        calculate_relative_path(Some(&temp_path("abc123")), &temp_path("abc123"), "/"),
        Some("SKILL.md".into())
    );
}
#[cfg(unix)]
#[test]
fn skill_in_unix_skills_subdirectory() {
    assert_eq!(
        calculate_relative_path(
            Some(&temp_path("abc123")),
            &temp_path("abc123/skills/my-skill"),
            "/"
        ),
        Some("skills/my-skill/SKILL.md".into())
    );
}
#[cfg(unix)]
#[test]
fn skill_in_unix_claude_skills_directory() {
    assert_eq!(
        calculate_relative_path(
            Some(&temp_path("abc123")),
            &temp_path("abc123/.claude/skills/my-skill"),
            "/"
        ),
        Some(".claude/skills/my-skill/SKILL.md".into())
    );
}
#[cfg(unix)]
#[test]
fn skill_in_unix_nested_directory() {
    assert_eq!(
        calculate_relative_path(
            Some(&temp_path("abc123")),
            &temp_path("abc123/skills/.curated/advanced-skill"),
            "/"
        ),
        Some("skills/.curated/advanced-skill/SKILL.md".into())
    );
}
#[cfg(unix)]
#[test]
fn local_unix_path_returns_null() {
    assert_eq!(
        calculate_relative_path(None, "/Users/me/projects/my-skill", "/"),
        None
    );
}
#[cfg(unix)]
#[test]
fn unix_path_outside_temp_dir_returns_null() {
    assert_eq!(
        calculate_relative_path(
            Some(&temp_path("abc123")),
            &temp_path("other/my-skill"),
            "/"
        ),
        None
    );
}
#[test]
fn onmax_nuxt_skill_has_repo_relative_path() {
    assert_eq!(
        calculate_relative_path(
            Some(&temp_path("clone-xyz")),
            &temp_path("clone-xyz/skills/tslibrary"),
            std::path::MAIN_SEPARATOR_STR
        ),
        Some("skills/tslibrary/SKILL.md".into())
    );
}
#[cfg(windows)]
#[test]
fn skill_at_windows_repo_root() {
    assert_eq!(
        calculate_relative_path(Some(&temp_path("abc123")), &temp_path("abc123"), "\\"),
        Some("SKILL.md".into())
    );
}
#[cfg(windows)]
#[test]
fn skill_in_windows_skills_subdirectory() {
    assert_eq!(
        calculate_relative_path(
            Some(&temp_path("abc123")),
            &temp_path("abc123/skills/my-skill"),
            "\\"
        ),
        Some("skills/my-skill/SKILL.md".into())
    );
}
#[cfg(windows)]
#[test]
fn skill_in_windows_claude_skills_directory() {
    assert_eq!(
        calculate_relative_path(
            Some(&temp_path("abc123")),
            &temp_path("abc123/.claude/skills/my-skill"),
            "\\"
        ),
        Some(".claude/skills/my-skill/SKILL.md".into())
    );
}
#[cfg(windows)]
#[test]
fn skill_in_windows_nested_directory() {
    assert_eq!(
        calculate_relative_path(
            Some(&temp_path("abc123")),
            &temp_path("abc123/skills/.curated/advanced-skill"),
            "\\"
        ),
        Some("skills/.curated/advanced-skill/SKILL.md".into())
    );
}
#[cfg(windows)]
#[test]
fn windows_path_outside_temp_dir_returns_null() {
    assert_eq!(
        calculate_relative_path(
            Some(&temp_path("abc123")),
            &temp_path("other/my-skill"),
            "\\"
        ),
        None
    );
}
#[cfg(windows)]
#[test]
fn similar_windows_prefix_does_not_match() {
    assert_eq!(
        calculate_relative_path(
            Some(&temp_path("abc")),
            &temp_path("abc123/skills/my-skill"),
            "\\"
        ),
        None
    );
}
#[cfg(unix)]
#[test]
fn unix_path_cases() {
    for (base, path, expected) in [
        (temp_path("abc123"), temp_path("abc123"), Some("SKILL.md")),
        (
            temp_path("abc123"),
            temp_path("abc123/skills/my-skill"),
            Some("skills/my-skill/SKILL.md"),
        ),
        (
            temp_path("abc123"),
            temp_path("abc123/.claude/skills/my-skill"),
            Some(".claude/skills/my-skill/SKILL.md"),
        ),
        (
            temp_path("abc123"),
            temp_path("abc123/skills/.curated/advanced-skill"),
            Some("skills/.curated/advanced-skill/SKILL.md"),
        ),
        (temp_path("abc123"), temp_path("other/my-skill"), None),
        (
            temp_path("clone-xyz"),
            temp_path("clone-xyz/skills/tslibrary"),
            Some("skills/tslibrary/SKILL.md"),
        ),
    ] {
        assert_eq!(
            calculate_relative_path(Some(&base), &path, "/"),
            expected.map(str::to_owned)
        );
    }
    assert_eq!(
        calculate_relative_path(None, "/Users/me/projects/my-skill", "/"),
        None
    );
}
#[cfg(windows)]
#[test]
fn windows_path_cases() {
    let b = temp_path("abc123");
    for (path, expected) in [
        (b.clone(), "SKILL.md"),
        (
            temp_path("abc123/skills/my-skill"),
            "skills/my-skill/SKILL.md",
        ),
        (
            temp_path("abc123/.claude/skills/my-skill"),
            ".claude/skills/my-skill/SKILL.md",
        ),
        (
            temp_path("abc123/skills/.curated/advanced-skill"),
            "skills/.curated/advanced-skill/SKILL.md",
        ),
    ] {
        assert_eq!(
            calculate_relative_path(Some(&b), &path, "\\").as_deref(),
            Some(expected)
        );
    }
    assert_eq!(
        calculate_relative_path(Some(&b), &temp_path("other/my-skill"), "\\"),
        None
    );
    assert_eq!(
        calculate_relative_path(
            Some(&temp_path("abc")),
            &temp_path("abc123/skills/my-skill"),
            "\\"
        ),
        None
    );
}
