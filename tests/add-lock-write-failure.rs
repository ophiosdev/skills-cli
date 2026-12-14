//! Ported from referenences/vendor/skills/tests/add-lock-write-failure.test.ts
mod common;
use common::*;
use std::path::{Path, PathBuf};

#[cfg(unix)]
fn chmod(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}
#[cfg(not(unix))]
fn chmod(_path: &Path, _mode: u32) {}

fn write_read_only_lock(path: &Path, version: u64) {
    write_file(path, &format!(r#"{{"version":{version},"skills":{{}}}}"#));
    chmod(path, 0o444);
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
            chmod(path, 0o644);
        }
    }
}

fn setup() -> Fixture {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    let home = root.path().join("home");
    write_file(
        &project.join("src/alpha/SKILL.md"),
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
fn reports_a_project_lock_it_could_not_update_and_exits_1() {
    let mut f = setup();
    let lock_path = f.project.join("skills-lock.json");
    write_read_only_lock(&lock_path, 1);
    f.read_only_locks.push(lock_path.clone());

    let result = run_cli(
        &["add", "./src", "-a", "universal", "-y"],
        Some(&f.project),
        None,
        None,
        None,
    );

    assert!(f.project.join(".agents/skills/alpha/SKILL.md").exists());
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
}

#[test]
fn reports_a_global_lock_it_could_not_update_and_exits_1() {
    let mut f = setup();
    let lock_dir = f.home.join(".local/state/skills");
    std::fs::create_dir_all(&lock_dir).unwrap();
    let lock_path = lock_dir.join(".skill-lock.json");
    write_read_only_lock(&lock_path, 3);
    f.read_only_locks.push(lock_path.clone());

    let result = run_cli(
        &["add", "./src", "-g", "-a", "universal", "-y"],
        Some(&f.project),
        Some(&env_of(&[("HOME", f.home.to_str().unwrap())])),
        None,
        None,
    );

    assert!(f.home.join(".agents/skills/alpha/SKILL.md").exists());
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
}
