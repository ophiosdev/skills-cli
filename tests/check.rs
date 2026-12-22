mod common;
use common::*;
use std::fs;
use std::path::{Path, MAIN_SEPARATOR};
use std::process::Command;

const SKILL_MD: &str = "---\nname: alpha\ndescription: alpha\n---\nv1\n";

fn commit(repo: &Path, message: &str) {
    for args in [vec!["add", "."], vec!["commit", "-q", "-m", message]] {
        assert!(Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .current_dir(repo)
            .status()
            .unwrap()
            .success());
    }
}

fn fixture() -> (
    tempfile::TempDir,
    std::path::PathBuf,
    std::path::PathBuf,
    String,
) {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    let repo = root.path().join("repo");
    fs::create_dir_all(repo.join(format!("skills{MAIN_SEPARATOR}alpha"))).unwrap();
    // Make the initial checkout LF even when Git defaults to CRLF.
    write_file(&repo.join(".gitattributes"), "*.md text eol=lf\n");
    assert!(Command::new("git")
        .args(["init", "-q"])
        .current_dir(&repo)
        .status()
        .unwrap()
        .success());
    write_file(
        &repo.join(format!(
            "skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
        )),
        SKILL_MD,
    );
    commit(&repo, "v1");
    fs::create_dir_all(project.join(".claude")).unwrap();
    let source = format!("file://{}", repo.display());
    assert_eq!(
        run_cli(
            &[
                "add",
                &source,
                "--skill",
                "alpha",
                "-a",
                "claude-code",
                "-y"
            ],
            Some(&project),
            None,
            None,
            None
        )
        .exit_code,
        0
    );
    (root, project, repo, source)
}

#[test]
fn reports_update_without_installing_it() {
    let (_root, project, repo, _) = fixture();
    write_file(
        &repo.join(format!(
            "skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
        )),
        "---\nname: alpha\ndescription: alpha\n---\nv2\n",
    );
    commit(&repo, "v2");
    let result = run_cli(&["check"], Some(&project), None, None, None);
    assert!(fs::read_to_string(project.join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
    )))
    .unwrap()
    .contains("v1"));
    assert!(result.stdout.contains("alpha has an update"));
    assert_eq!(result.exit_code, 1);
}

#[test]
fn exits_zero_when_all_skills_are_current() {
    let (_root, project, _, _) = fixture();
    assert_eq!(
        run_cli(&["check"], Some(&project), None, None, None).exit_code,
        0
    );
}

#[test]
fn reports_installed_files_that_differ_from_lock() {
    let (_root, project, _, _) = fixture();
    let path = project.join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
    ));
    let original = fs::read_to_string(&path).unwrap();
    write_file(&path, &(original + "edited\n"));
    let result = run_cli(&["check"], Some(&project), None, None, None);
    assert!(result.stdout.contains("alpha has local changes"));
    assert!(!result.stdout.contains("alpha has an update"));
    assert!(fs::read_to_string(path).unwrap().contains("edited"));
    assert_eq!(result.exit_code, 1);
}

#[test]
fn ignores_line_ending_changes() {
    let (_root, project, _, _) = fixture();
    let path = project.join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
    ));
    assert_eq!(fs::read_to_string(&path).unwrap(), SKILL_MD);
    for content in [
        "---\r\nname: alpha\r\ndescription: alpha\r\n---\r\nv1\r\n",
        SKILL_MD,
    ] {
        write_file(&path, content);
        assert_eq!(
            run_cli(&["check"], Some(&project), None, None, None).exit_code,
            0
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), content);
    }
}
