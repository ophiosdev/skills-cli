mod common;
use common::*;
use std::fs;
use std::path::MAIN_SEPARATOR;
use std::process::Command;

fn commit(repo: &std::path::Path, message: &str) {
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
        "---\nname: alpha\ndescription: alpha\n---\nv1\n",
    );
    commit(&repo, "v1");
    fs::create_dir_all(project.join(".claude")).unwrap();
    let source = format!("file://{}", repo.display());
    (root, project, repo, source)
}

#[test]
fn keeps_copied_skill_a_copy_after_update_reinstall() {
    let (_root, project, repo, source) = fixture();
    assert_eq!(
        run_cli(
            &[
                "add",
                &source,
                "--skill",
                "alpha",
                "-a",
                "claude-code",
                "universal",
                "-y",
                "--copy"
            ],
            Some(&project),
            None,
            None,
            None
        )
        .exit_code,
        0
    );
    let lock: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(project.join("skills-lock.json")).unwrap())
            .unwrap();
    assert_eq!(lock["skills"]["alpha"]["installMode"], "copy");
    write_file(
        &repo.join(format!(
            "skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
        )),
        "---\nname: alpha\ndescription: alpha\n---\nv2\n",
    );
    commit(&repo, "v2");
    assert_eq!(
        run_cli(&["update", "-y"], Some(&project), None, None, None).exit_code,
        0
    );
    let skill_dir = project.join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    ));
    assert!(!fs::symlink_metadata(&skill_dir)
        .unwrap()
        .file_type()
        .is_symlink());
    assert!(fs::read_to_string(skill_dir.join("SKILL.md"))
        .unwrap()
        .contains("v2"));
}

#[test]
fn records_copied_global_install_in_global_lock() {
    let (_root, project, repo, _) = fixture();
    let home = project.parent().unwrap().join("home");
    let env = env_of(&[("HOME", home.to_str().unwrap())]);
    let skill = repo.join(format!("skills{MAIN_SEPARATOR}alpha"));
    let result = run_cli(
        &[
            "add",
            skill.to_str().unwrap(),
            "-g",
            "-a",
            "claude-code",
            "universal",
            "--copy",
            "-y",
        ],
        Some(&project),
        Some(&env),
        None,
        None,
    );
    assert_eq!(result.exit_code, 0);
    let lock: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(home.join(format!(
            ".local{MAIN_SEPARATOR}state{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}.skill-lock.json"
        )))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(lock["skills"]["alpha"]["installMode"], "copy");
}

#[test]
fn omits_install_mode_for_default_mode() {
    let (_root, project, _, source) = fixture();
    assert_eq!(
        run_cli(
            &[
                "add",
                &source,
                "--skill",
                "alpha",
                "-a",
                "claude-code",
                "universal",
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
    let lock: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(project.join("skills-lock.json")).unwrap())
            .unwrap();
    assert!(lock["skills"]["alpha"].get("installMode").is_none());
}
