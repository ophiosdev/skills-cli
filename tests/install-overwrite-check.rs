mod common;
use common::*;
use std::path::{Path, PathBuf, MAIN_SEPARATOR};

fn assert_overwrites(stdout: &str, agent_display: &str) {
    let idx = stdout
        .find("overwrites:")
        .unwrap_or_else(|| panic!("stdout={stdout}"));
    let rest = stdout[idx + "overwrites:".len()..].trim_start();
    assert!(
        rest.starts_with(agent_display),
        "rest={rest:?} stdout={stdout}"
    );
}

fn setup(root: &Path) -> (PathBuf, PathBuf, PathBuf) {
    let home = root.join("home");
    let project = root.join("project");
    let source = root.join("source");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&project).unwrap();
    write_file(
        &source.join(format!("demo{MAIN_SEPARATOR}SKILL.md")),
        "---\nname: demo\ndescription: Demo skill\n---\n\n# Demo\n",
    );
    (home, project, source)
}

fn add(source: &Path, project: &Path, home: &Path, extra: &[&str]) -> CliResult {
    let mut args: Vec<&str> = vec!["add", source.to_str().unwrap(), "-y"];
    args.extend_from_slice(extra);
    run_cli(
        &args,
        Some(project),
        Some(&env_of(&[("HOME", home.to_str().unwrap())])),
        None,
        None,
    )
}

#[test]
fn warns_before_global_reinstall_for_universal_agent() {
    let root = tempfile::tempdir().unwrap();
    let (home, project, source) = setup(root.path());

    let first = add(&source, &project, &home, &["-g", "--agent", "cursor"]);
    assert_eq!(
        first.exit_code, 0,
        "stdout={} stderr={}",
        first.stdout, first.stderr
    );
    assert!(home
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}demo{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
    assert!(
        !first.stdout.contains("overwrites:"),
        "stdout={}",
        first.stdout
    );

    let second = add(&source, &project, &home, &["-g", "--agent", "cursor"]);
    assert_eq!(
        second.exit_code, 0,
        "stdout={} stderr={}",
        second.stdout, second.stderr
    );
    assert_overwrites(&second.stdout, "Cursor");
}

#[test]
fn warns_for_agent_with_own_global_skills_dir() {
    let root = tempfile::tempdir().unwrap();
    let (home, project, source) = setup(root.path());

    let first = add(&source, &project, &home, &["-g", "--agent", "claude-code"]);
    assert_eq!(
        first.exit_code, 0,
        "stdout={} stderr={}",
        first.stdout, first.stderr
    );

    let second = add(&source, &project, &home, &["-g", "--agent", "claude-code"]);
    assert_eq!(
        second.exit_code, 0,
        "stdout={} stderr={}",
        second.stdout, second.stderr
    );
    assert_overwrites(&second.stdout, "Claude Code");
}

#[test]
fn warns_for_project_reinstall() {
    let root = tempfile::tempdir().unwrap();
    let (home, project, source) = setup(root.path());

    let first = add(&source, &project, &home, &["--agent", "cursor"]);
    assert_eq!(
        first.exit_code, 0,
        "stdout={} stderr={}",
        first.stdout, first.stderr
    );

    let second = add(&source, &project, &home, &["--agent", "cursor"]);
    assert_eq!(
        second.exit_code, 0,
        "stdout={} stderr={}",
        second.stdout, second.stderr
    );
    assert_overwrites(&second.stdout, "Cursor");
}
