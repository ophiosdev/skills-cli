mod common;
use common::*;
use std::fs;
use std::path::MAIN_SEPARATOR;

const CONFLICTED_LOCK: &str = "<<<<<<< HEAD\n{ \"version\": 2, \"skills\": {} }\n=======\n{ \"version\": 2, \"skills\": {} }\n>>>>>>> feature-branch\n";

fn setup() -> (
    tempfile::TempDir,
    std::path::PathBuf,
    std::path::PathBuf,
    std::path::PathBuf,
) {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    let project = root.path().join("project");
    let lock = project.join("skills-lock.json");
    for name in ["alpha", "beta"] {
        make_skill(
            &source.join("skills").join(name),
            name,
            &format!("{name} description"),
        );
    }
    make_skill(
        &project.join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
        )),
        "alpha",
        "alpha description",
    );
    write_file(&lock, CONFLICTED_LOCK);
    // Unix cwd resolves temporary-directory symlinks before reporting lock paths.
    #[cfg(unix)]
    let lock = fs::canonicalize(lock).unwrap();
    (root, source, project, lock)
}

#[test]
fn add_refuses_project_install_and_installs_nothing() {
    let (_root, source, project, lock) = setup();
    let result = run_cli(
        &["add", source.to_str().unwrap(), "--skill", "beta", "-y"],
        Some(&project),
        None,
        None,
        None,
    );
    assert_eq!(result.exit_code, 1);
    assert!(result
        .stdout
        .contains(&format!("Invalid {}", lock.display())));
    assert!(!project
        .join(format!(".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}beta"))
        .exists());
    assert_eq!(fs::read_to_string(lock).unwrap(), CONFLICTED_LOCK);
}

#[test]
fn global_add_ignores_project_lock() {
    let (root, source, project, _) = setup();
    let home = root.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let env = env_of(&[
        ("HOME", home.to_str().unwrap()),
        ("USERPROFILE", home.to_str().unwrap()),
    ]);
    let result = run_cli(
        &[
            "add",
            source.to_str().unwrap(),
            "--skill",
            "beta",
            "-y",
            "-g",
            "--agent",
            "claude-code",
        ],
        Some(&project),
        Some(&env),
        None,
        None,
    );
    assert_eq!(result.exit_code, 0);
    assert!(home
        .join(format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}beta{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
}

#[test]
fn remove_refuses_and_keeps_skill_on_disk() {
    let (_root, _, project, lock) = setup();
    let result = run_cli(&["remove", "alpha", "-y"], Some(&project), None, None, None);
    assert_eq!(result.exit_code, 1);
    assert!(result
        .stderr
        .contains(&format!("Invalid {}", lock.display())));
    assert!(project
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
    assert_eq!(fs::read_to_string(lock).unwrap(), CONFLICTED_LOCK);
}

fn assert_command_refuses(args: &[&str]) {
    let (_root, _, project, lock) = setup();
    let result = run_cli(args, Some(&project), None, None, None);
    assert_eq!(result.exit_code, 1);
    assert!(result
        .stderr
        .contains(&format!("Invalid {}", lock.display())));
    assert_eq!(fs::read_to_string(lock).unwrap(), CONFLICTED_LOCK);
}

#[test]
fn update_refuses_invalid_local_lock() {
    assert_command_refuses(&["update", "--project", "-y"]);
}

#[test]
fn install_refuses_invalid_local_lock() {
    assert_command_refuses(&["install"]);
}

#[test]
fn sync_refuses_invalid_local_lock() {
    assert_command_refuses(&["sync", "-y"]);
}

#[test]
fn list_warns_and_still_lists_installed_skills() {
    let (_root, _, project, lock) = setup();
    let result = run_cli(&["list"], Some(&project), None, None, None);
    assert_eq!(result.exit_code, 0);
    assert!(result.stderr.contains(&format!(
        "Warning: [SKILLS_INVALID_LOCAL_LOCK] Invalid {}",
        lock.display()
    )));
    assert!(result.stdout.contains("alpha"));
    assert_eq!(fs::read_to_string(lock).unwrap(), CONFLICTED_LOCK);
}

#[test]
fn add_treats_invalid_source_repo_lock_as_empty() {
    let (_root, source, project, lock) = setup();
    write_file(&source.join("skills-lock.json"), CONFLICTED_LOCK);
    fs::remove_file(lock).unwrap();
    let result = run_cli(
        &["add", source.to_str().unwrap(), "--skill", "beta", "-y"],
        Some(&project),
        None,
        None,
        None,
    );
    assert_eq!(result.exit_code, 0);
    assert!(project
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}beta{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
}
