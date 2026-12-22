mod common;
use common::*;
use std::path::{Path, MAIN_SEPARATOR};

// upstream mocks `detectInstalledAgents`. The CLI equivalent creates the agent
// directories on disk (claude-code / continue detection markers), so the
// detected set is exactly the directories set up per test.

fn symlink(target: &Path, link: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_dir(target, link).unwrap();
}

fn setup_canonical(
    project: &Path,
    skill: &str,
    with_continue: bool,
) -> (
    std::path::PathBuf,
    std::path::PathBuf,
    Option<std::path::PathBuf>,
) {
    let canonical = project
        .join(format!(".agents{MAIN_SEPARATOR}skills"))
        .join(skill);
    let claude = project
        .join(format!(".claude{MAIN_SEPARATOR}skills"))
        .join(skill);
    std::fs::create_dir_all(&canonical).unwrap();
    std::fs::create_dir_all(project.join(format!(".claude{MAIN_SEPARATOR}skills"))).unwrap();
    write_file(&canonical.join("SKILL.md"), "# Test");
    symlink(&canonical, &claude);
    let continue_path = if with_continue {
        let p = project
            .join(format!(".continue{MAIN_SEPARATOR}skills"))
            .join(skill);
        std::fs::create_dir_all(project.join(format!(".continue{MAIN_SEPARATOR}skills"))).unwrap();
        symlink(&canonical, &p);
        Some(p)
    } else {
        None
    };
    (canonical, claude, continue_path)
}

fn gone(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_err()
}

fn present_link_or_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink() || m.is_dir())
        .unwrap_or(false)
}

#[test]
fn should_not_remove_canonical_storage_if_other_agents_still_have_the_skill_installed() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path();
    let (canonical, claude, continue_path) = setup_canonical(project, "test-skill", true);
    let continue_path = continue_path.unwrap();

    assert!(present_link_or_dir(&claude));
    assert!(present_link_or_dir(&continue_path));

    let result = run_cli(
        &["remove", "test-skill", "--agent", "claude-code", "-y"],
        Some(project),
        None,
        None,
        None,
    );

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(gone(&claude), "claude link should be gone");
    let meta = std::fs::symlink_metadata(&canonical).expect("canonical should still exist");
    assert!(meta.is_dir() && !meta.file_type().is_symlink());
    assert!(present_link_or_dir(&continue_path));
}

#[test]
fn should_remove_from_every_agent_when_agent_wildcard_is_passed() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path();
    let (canonical, claude, continue_path) = setup_canonical(project, "test-skill-wildcard", true);
    let continue_path = continue_path.unwrap();

    let result = run_cli(
        &["remove", "test-skill-wildcard", "--agent", "*", "-y"],
        Some(project),
        None,
        None,
        None,
    );

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(gone(&claude));
    assert!(gone(&continue_path));
    assert!(gone(&canonical));
}

#[test]
fn should_remove_canonical_storage_if_no_other_agents_are_using_it() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path();
    // Only claude-code is set up, mirroring upstream mock `['claude-code']` (no
    // `.continue` detection marker in this test).
    let (canonical, claude, _) = setup_canonical(project, "test-skill-2", false);

    let result = run_cli(
        &["remove", "test-skill-2", "--agent", "claude-code", "-y"],
        Some(project),
        None,
        None,
        None,
    );

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(gone(&claude));
    assert!(gone(&canonical));
}
