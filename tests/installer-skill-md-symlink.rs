use skills::agents::installer::{install_skill_for_agent, InstallOptions};
use skills::types::{AgentType, InstallMode, Skill};
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::symlink;
#[cfg(unix)]
use std::path::MAIN_SEPARATOR;
use std::path::{Path, PathBuf};

const SKILL_MD: &str = "---\nname: alpha\ndescription: test\n---\n# alpha\n";

/// A repo whose agent-facing skill folder is made of links into the real skill
/// folder beside it, the way getsentry/toolkit publishes sentry-cli.
#[cfg(unix)]
fn make_fixture(repo: &Path) -> (PathBuf, PathBuf) {
    let real = repo.join(format!(
        "plugins{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    ));
    let alias = repo.join(format!(
        ".cursor{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    ));
    fs::create_dir_all(real.join("references")).expect("mkdir real references");
    fs::create_dir_all(&alias).expect("mkdir alias");
    fs::write(real.join("SKILL.md"), SKILL_MD).expect("write real SKILL.md");
    fs::write(real.join(format!("references{MAIN_SEPARATOR}a.md")), "a").expect("write reference");
    symlink(
        format!("..{MAIN_SEPARATOR}..{MAIN_SEPARATOR}..{MAIN_SEPARATOR}plugins{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"),
        alias.join("SKILL.md"),
    )
    .expect("symlink SKILL.md");
    symlink(
        format!("..{MAIN_SEPARATOR}..{MAIN_SEPARATOR}..{MAIN_SEPARATOR}plugins{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}references"),
        alias.join("references"),
    )
    .expect("symlink references");
    (real, alias)
}

#[cfg(unix)]
fn skill(path: &Path) -> Skill {
    Skill {
        name: "alpha".into(),
        description: "test".into(),
        path: path.to_string_lossy().into_owned(),
        ..Skill::default()
    }
}

#[cfg(unix)]
fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
    let root = tempfile::tempdir().expect("temp root");
    let (real, alias) = make_fixture(&root.path().join("repo"));
    let project = root.path().join("project");
    fs::create_dir_all(&project).expect("mkdir project");
    (root, project, real, alias)
}

#[cfg(unix)]
#[test]
fn skill_md_symlink_outside_is_refused_in_copy_mode_keeping_the_files_already_installed() {
    let (_root, project, _real, alias) = fixture();
    let installed = project.join(format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    ));
    fs::create_dir_all(&installed).expect("mkdir installed");
    fs::write(installed.join("SKILL.md"), "previous install").expect("write previous SKILL.md");

    let err = install_skill_for_agent(
        &skill(&alias),
        AgentType::Codex,
        &InstallOptions {
            global: false,
            cwd: Some(project.clone()),
            mode: Some(InstallMode::Copy),
            ..InstallOptions::default()
        },
    )
    .expect_err("install must be refused");

    assert!(err.message.contains("SKILL.md is a symlink to "), "{err:?}");
    assert!(
        err.message.contains(" outside the skill directory"),
        "{err:?}"
    );
    assert_eq!(
        fs::read_to_string(installed.join("SKILL.md")).expect("read SKILL.md"),
        "previous install"
    );
}

#[cfg(unix)]
#[test]
fn skill_md_symlink_outside_is_refused_in_symlink_mode_keeping_the_canonical_copy() {
    let (_root, project, _real, alias) = fixture();
    let canonical = project.join(format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    ));
    fs::create_dir_all(&canonical).expect("mkdir canonical");
    fs::write(canonical.join("SKILL.md"), "previous install").expect("write previous SKILL.md");

    let err = install_skill_for_agent(
        &skill(&alias),
        AgentType::ClaudeCode,
        &InstallOptions {
            global: false,
            cwd: Some(project.clone()),
            mode: Some(InstallMode::Symlink),
            create_missing_agent_root: true,
            ..InstallOptions::default()
        },
    )
    .expect_err("install must be refused");

    assert!(err.message.contains("SKILL.md is a symlink to "), "{err:?}");
    assert!(
        err.message.contains(" outside the skill directory"),
        "{err:?}"
    );
    assert_eq!(
        fs::read_to_string(canonical.join("SKILL.md")).expect("read SKILL.md"),
        "previous install"
    );
    assert!(fs::symlink_metadata(project.join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    )))
    .is_err());
}

#[cfg(unix)]
#[test]
fn still_installs_when_only_a_supporting_entry_links_outside() {
    let (root, project, real, _alias) = fixture();
    let mixed = root.path().join(format!("repo{MAIN_SEPARATOR}mixed"));
    fs::create_dir_all(&mixed).expect("mkdir mixed");
    fs::write(mixed.join("SKILL.md"), SKILL_MD).expect("write mixed SKILL.md");
    symlink(real.join("references"), mixed.join("references")).expect("symlink references");

    let result = install_skill_for_agent(
        &skill(&mixed),
        AgentType::Codex,
        &InstallOptions {
            global: false,
            cwd: Some(project.clone()),
            mode: Some(InstallMode::Copy),
            ..InstallOptions::default()
        },
    )
    .expect("install succeeds");

    let installed = project.join(format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    ));
    assert_eq!(result, installed);
    assert_eq!(
        fs::read_to_string(installed.join("SKILL.md")).expect("read SKILL.md"),
        SKILL_MD
    );
    assert!(fs::symlink_metadata(installed.join("references")).is_err());
}
