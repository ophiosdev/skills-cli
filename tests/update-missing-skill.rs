mod common;
use common::*;
use std::fs;
use std::path::{Path, MAIN_SEPARATOR};
use std::process::Command;

fn fixture() -> (tempfile::TempDir, std::path::PathBuf, String) {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    let repo = root.path().join("repo");
    write_file(
        &repo.join(format!(
            "skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
        )),
        "---\nname: alpha\ndescription: alpha\n---\n# alpha\n",
    );
    assert!(Command::new("git")
        .args(["init", "-q"])
        .current_dir(&repo)
        .status()
        .unwrap()
        .success());
    for args in [vec!["add", "."], vec!["commit", "-q", "-m", "skills"]] {
        assert!(Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .current_dir(&repo)
            .status()
            .unwrap()
            .success());
    }
    fs::create_dir_all(project.join(".claude")).unwrap();
    (root, project, format!("file://{}", repo.display()))
}

fn add(project: &Path, source: &str) -> CliResult {
    run_cli(
        &["add", source, "--skill", "alpha", "-a", "claude-code", "-y"],
        Some(project),
        None,
        None,
        None,
    )
}

#[test]
fn reinstalls_project_skill_whose_folder_was_deleted() {
    let (_root, project, source) = fixture();
    assert_eq!(add(&project, &source).exit_code, 0);
    fs::remove_dir_all(project.join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    )))
    .unwrap();
    let result = run_cli(&["update", "-y"], Some(&project), None, None, None);
    assert_eq!(result.exit_code, 0);
    assert!(result.stdout.contains("Updated alpha"));
    assert!(project
        .join(format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
}

#[test]
fn leaves_unchanged_skill_alone() {
    let (_root, project, source) = fixture();
    assert_eq!(add(&project, &source).exit_code, 0);
    let result = run_cli(&["update", "-y"], Some(&project), None, None, None);
    assert_eq!(result.exit_code, 0);
    assert!(result.stdout.contains("All project skills are up to date"));
}
