mod common;
use common::*;
use std::path::MAIN_SEPARATOR;

// upstream mocks `readLocalLock` + `fetchSources`/`installFromSource` and asserts
// the source handed to install. The CLI equivalent is `--dry-run`: the plan
// prints each restore group's source and nothing is fetched or installed, so
// the gitlab URL (or its absence) is observable offline.

#[test]
fn restores_self_hosted_gitlab_project_locks_from_source_url() {
    let dir = tempfile::tempdir().unwrap();
    let lock = r#"{"version":2,"skills":{"skill-a":{"source":"acme/skills","sourceUrl":"https://gitlab.example.com/acme/skills.git","sourceType":"git","skillPath":"skills/skill-a/SKILL.md","computedHash":"hash"}}}"#;
    write_file(&dir.path().join("skills-lock.json"), lock);

    let result = run_cli(
        &["install", "--dry-run"],
        Some(dir.path()),
        None,
        None,
        None,
    );

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(
        result.stdout.contains("Would restore 1 skill"),
        "stdout={}",
        result.stdout
    );
    assert!(
        result.stdout.contains("skill-a"),
        "stdout={}",
        result.stdout
    );
    assert!(
        result
            .stdout
            .contains("https://gitlab.example.com/acme/skills.git"),
        "stdout={}",
        result.stdout
    );
    assert!(!dir
        .path()
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}skill-a{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
    assert_eq!(
        std::fs::read_to_string(dir.path().join("skills-lock.json")).unwrap(),
        lock
    );
}

#[test]
fn does_not_restore_generic_git_shorthands_as_github_without_source_url() {
    let dir = tempfile::tempdir().unwrap();
    let lock = r#"{"version":2,"skills":{"skill-a":{"source":"acme/skills","sourceType":"git","skillPath":"skills/skill-a/SKILL.md","computedHash":"hash"}}}"#;
    write_file(&dir.path().join("skills-lock.json"), lock);

    let result = run_cli(
        &["install", "--dry-run"],
        Some(dir.path()),
        None,
        None,
        None,
    );

    let combined = format!("{}{}", result.stdout, result.stderr);
    assert_eq!(
        result.exit_code, 1,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(
        combined.contains("missing sourceUrl"),
        "combined={combined}"
    );
    assert!(combined.contains("skill-a"), "combined={combined}");
    assert!(
        combined.contains("Failed to restore 1 skill from skills-lock.json: skill-a"),
        "combined={combined}"
    );
    assert!(!dir
        .path()
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}skill-a{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
    assert_eq!(
        std::fs::read_to_string(dir.path().join("skills-lock.json")).unwrap(),
        lock
    );
}
