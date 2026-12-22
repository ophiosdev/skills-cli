mod common;
use common::*;
use std::fs;
use std::path::{Path, MAIN_SEPARATOR};
use std::process::Command;

fn git(repo: &Path, args: &[&str]) {
    assert!(Command::new("git")
        .args(["-c", "user.email=a@b.c", "-c", "user.name=t"])
        .args(args)
        .current_dir(repo)
        .status()
        .unwrap()
        .success());
}

fn root_skill(dir: &Path, script: &str) {
    write_file(
        &dir.join("SKILL.md"),
        "---\nname: myrootskill\ndescription: root level skill\n---\n",
    );
    write_file(
        &dir.join(format!("scripts{MAIN_SEPARATOR}check-deps.mjs")),
        script,
    );
    write_file(
        &dir.join(format!("references{MAIN_SEPARATOR}guide.md")),
        "# guide\n",
    );
    git(dir, &["init", "-q"]);
    git(dir, &["add", "."]);
    git(dir, &["commit", "-q", "-m", "v1"]);
}

#[test]
fn supporting_file_change_changes_computed_lock_hash() {
    let dir = tempfile::tempdir().unwrap();
    let first_repo = dir.path().join("fa");
    let second_repo = dir.path().join("fb");
    root_skill(&first_repo, "console.log(\"v1\")\n");
    root_skill(&second_repo, "console.log(\"v2\")\n");
    let first_project = dir.path().join("pa");
    let second_project = dir.path().join("pb");
    fs::create_dir_all(&first_project).unwrap();
    fs::create_dir_all(&second_project).unwrap();
    // upstream mocks cloneRepo per install; the CLI equivalent clones each local
    // git repo through its file:// URL.
    for (repo, project) in [
        (&first_repo, &first_project),
        (&second_repo, &second_project),
    ] {
        let source = format!("file://{}", repo.display());
        let result = run_cli(
            &["add", &source, "-y", "--agent", "codex", "--copy"],
            Some(project),
            None,
            None,
            None,
        );
        assert_eq!(result.exit_code, 0, "{}{}", result.stdout, result.stderr);
    }
    let first: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(first_project.join("skills-lock.json")).unwrap())
            .unwrap();
    let second: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(second_project.join("skills-lock.json")).unwrap())
            .unwrap();
    assert_ne!(
        first["skills"]["myrootskill"]["computedHash"],
        second["skills"]["myrootskill"]["computedHash"]
    );
}
