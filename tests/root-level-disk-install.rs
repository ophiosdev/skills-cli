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

#[test]
fn installs_full_root_skill_directory_with_supporting_files() {
    let dir = tempfile::tempdir().unwrap();
    let fixture = dir.path().join("fixture-repo");
    let project = dir.path().join("project");
    write_file(
        &fixture.join("SKILL.md"),
        "---\nname: myrootskill\ndescription: root level skill\n---\n",
    );
    write_file(
        &fixture.join(format!("scripts{MAIN_SEPARATOR}check-deps.mjs")),
        "console.log(\"x\")\n",
    );
    write_file(
        &fixture.join(format!("references{MAIN_SEPARATOR}guide.md")),
        "# guide\n",
    );
    git(&fixture, &["init", "-q"]);
    git(&fixture, &["add", "."]);
    git(&fixture, &["commit", "-q", "-m", "v1"]);
    fs::create_dir_all(&project).unwrap();
    // upstream mocks cloneRepo to return the fixture; the CLI equivalent clones the
    // local git repo through a file:// URL (tempDir === skill.path path).
    let source = format!("file://{}", fixture.display());
    let result = run_cli(
        &["add", &source, "-y", "--agent", "codex", "--copy"],
        Some(&project),
        None,
        None,
        None,
    );
    assert_eq!(result.exit_code, 0, "{}{}", result.stdout, result.stderr);
    let installed = project.join(format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}myrootskill"
    ));
    assert!(fs::read_to_string(installed.join("SKILL.md"))
        .unwrap()
        .contains("myrootskill"));
    assert_eq!(
        fs::read_to_string(installed.join(format!("scripts{MAIN_SEPARATOR}check-deps.mjs")))
            .unwrap(),
        "console.log(\"x\")\n"
    );
    assert_eq!(
        fs::read_to_string(installed.join(format!("references{MAIN_SEPARATOR}guide.md"))).unwrap(),
        "# guide\n"
    );
}
