mod common;
use common::*;
use std::path::{Path, PathBuf, MAIN_SEPARATOR};

fn write_read_only_lock(path: &Path, version: u64) {
    write_file(path, &format!(r#"{{"version":{version},"skills":{{}}}}"#));
    set_file_readonly(path, true);
}

struct Fixture {
    _root: tempfile::TempDir,
    project: PathBuf,
    home: PathBuf,
    read_only_locks: Vec<PathBuf>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        for path in &self.read_only_locks {
            set_file_readonly(path, false);
        }
    }
}

fn setup() -> Fixture {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    let home = root.path().join("home");
    write_file(
        &project.join(format!("src{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md")),
        "---\nname: alpha\ndescription: alpha\n---\n",
    );
    Fixture {
        _root: root,
        project,
        home,
        read_only_locks: Vec::new(),
    }
}

#[test]
fn installs_from_a_relative_local_source() {
    let f = setup();
    let result = run_cli(
        &[
            "add",
            &format!(".{MAIN_SEPARATOR}src"),
            "-a",
            "universal",
            "-y",
            "--copy",
        ],
        Some(&f.project),
        None,
        None,
        None,
    );
    assert_eq!(result.exit_code, 0, "{result:?}");
    assert!(f
        .project
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
}

#[test]
fn reports_a_project_lock_it_could_not_update_and_exits_1() {
    let mut f = setup();
    let lock_path = f.project.join("skills-lock.json");
    write_read_only_lock(&lock_path, 1);
    let original_lock = std::fs::read_to_string(&lock_path).unwrap();
    f.read_only_locks.push(lock_path.clone());

    let result = run_cli(
        &[
            "add",
            &format!(".{MAIN_SEPARATOR}src"),
            "-a",
            "universal",
            "-y",
        ],
        Some(&f.project),
        None,
        None,
        None,
    );

    assert!(
        f.project
            .join(format!(
                ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
            ))
            .exists(),
        "{result:?}"
    );
    assert!(
        result.stdout.contains("could not record it in"),
        "stdout={}",
        result.stdout
    );
    assert_eq!(
        result.exit_code, 1,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert_eq!(std::fs::read_to_string(&lock_path).unwrap(), original_lock);
}

#[test]
fn reports_a_global_lock_it_could_not_update_and_exits_1() {
    let mut f = setup();
    let lock_dir = f
        .home
        .join(format!(".local{MAIN_SEPARATOR}state{MAIN_SEPARATOR}skills"));
    std::fs::create_dir_all(&lock_dir).unwrap();
    let lock_path = lock_dir.join(".skill-lock.json");
    write_read_only_lock(&lock_path, 3);
    let original_lock = std::fs::read_to_string(&lock_path).unwrap();
    f.read_only_locks.push(lock_path.clone());

    let result = run_cli(
        &[
            "add",
            &format!(".{MAIN_SEPARATOR}src"),
            "-g",
            "-a",
            "universal",
            "-y",
        ],
        Some(&f.project),
        Some(&env_of(&[("HOME", f.home.to_str().unwrap())])),
        None,
        None,
    );

    assert!(
        f.home
            .join(format!(
                ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
            ))
            .exists(),
        "{result:?}"
    );
    assert!(
        result.stdout.contains("could not record it in"),
        "stdout={}",
        result.stdout
    );
    assert_eq!(
        result.exit_code, 1,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert_eq!(std::fs::read_to_string(&lock_path).unwrap(), original_lock);
}
