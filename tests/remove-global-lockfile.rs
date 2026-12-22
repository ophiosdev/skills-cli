mod common;
use common::*;
use std::path::{Path, PathBuf, MAIN_SEPARATOR};

fn create_skill(global_skills_dir: &Path, name: &str) -> PathBuf {
    let skill_dir = global_skills_dir.join(name);
    std::fs::create_dir_all(&skill_dir).unwrap();
    write_file(
        &skill_dir.join("SKILL.md"),
        &format!("---\nname: {name}\ndescription: {name} skill\n---\n\n# {name}\n"),
    );
    skill_dir
}

fn write_lock(lock_path: &Path, skills: &[&str]) {
    std::fs::create_dir_all(lock_path.parent().unwrap()).unwrap();
    let entries: Vec<String> = skills
        .iter()
        .map(|name| {
            format!(
                "{name:?}:{{\"source\":\"example/{name}\",\"sourceType\":\"github\",\"sourceUrl\":\"https://github.com/example/{name}\",\"skillFolderHash\":\"somehash\",\"installedAt\":\"2026-01-01T00:00:00.000Z\",\"updatedAt\":\"2026-01-01T00:00:00.000Z\"}}"
            )
        })
        .collect();
    write_file(
        lock_path,
        &format!(
            "{{\n  \"version\": 3,\n  \"skills\": {{{}}}\n}}",
            entries.join(",")
        ),
    );
}

fn read_lock_skills(lock_path: &Path) -> serde_json::Value {
    let v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(lock_path).unwrap()).unwrap();
    v["skills"].clone()
}

struct Fixture {
    _root: tempfile::TempDir,
    project: PathBuf,
    home: PathBuf,
    global_skills_dir: PathBuf,
    lock_path: PathBuf,
}

fn setup() -> Fixture {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path().to_path_buf();
    let home = test_dir.join("home");
    let project = test_dir.join("project");
    std::fs::create_dir_all(&project).unwrap();
    Fixture {
        global_skills_dir: home.join(format!(".agents{MAIN_SEPARATOR}skills")),
        lock_path: home.join(format!(
            ".local{MAIN_SEPARATOR}state{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}.skill-lock.json"
        )),
        project,
        home,
        _root: root,
    }
}

fn remove_all_global(f: &Fixture) -> CliResult {
    run_cli(
        &["remove", "--all", "--global", "-y"],
        Some(&f.project),
        Some(&env_of(&[("HOME", f.home.to_str().unwrap())])),
        None,
        None,
    )
}

#[test]
fn removes_only_lockfile_tracked_skills() {
    let f = setup();
    let managed_dir = create_skill(&f.global_skills_dir, "managed-skill");
    let manual_dir = create_skill(&f.global_skills_dir, "manual-skill");
    write_lock(&f.lock_path, &["managed-skill"]);

    let result = remove_all_global(&f);

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(
        format!("{}{}", result.stdout, result.stderr)
            .contains("Skipped 1 untracked skill(s) not recorded in the lock file: manual-skill"),
        "stdout={} stderr={}",
        result.stdout,
        result.stderr
    );
    assert!(!managed_dir.exists());
    assert!(manual_dir.exists());
    assert!(read_lock_skills(&f.lock_path)
        .get("managed-skill")
        .is_none());
}

#[test]
fn still_consults_lockfile_when_global_directories_are_empty() {
    let f = setup();
    write_lock(&f.lock_path, &["managed-skill"]);

    let result = remove_all_global(&f);

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(
        !result.stdout.contains("No skills found to remove"),
        "stdout={}",
        result.stdout
    );
    assert!(read_lock_skills(&f.lock_path)
        .get("managed-skill")
        .is_none());
}

#[test]
fn removes_nothing_when_no_global_skills_are_tracked() {
    let f = setup();
    let manual_dir = create_skill(&f.global_skills_dir, "manual-skill");

    let result = remove_all_global(&f);

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(
        result
            .stdout
            .contains("No globally managed skills found to remove"),
        "stdout={}",
        result.stdout
    );
    assert!(
        format!("{}{}", result.stdout, result.stderr).contains("Skipped 1 untracked skill(s)"),
        "stdout={} stderr={}",
        result.stdout,
        result.stderr
    );
    assert!(manual_dir.exists());
}
