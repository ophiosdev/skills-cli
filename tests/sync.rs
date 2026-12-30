mod common;
use common::*;
use serde_json::{json, Map, Value};
use skills::lock::local::compute_legacy_skill_folder_hash;
use std::fs;
use std::path::{Component, Path, PathBuf, MAIN_SEPARATOR};
use std::process::Command;

fn skill_md(name: &str, description: &str) -> String {
    format!("---\nname: {name}\ndescription: {description}\n---\n\n# {name}\nInstructions.\n")
}

fn write_skill(dir: &Path, name: &str) {
    fs::create_dir_all(dir).unwrap();
    write_file(
        &dir.join("SKILL.md"),
        &skill_md(name, &format!("{name} description")),
    );
}

fn deps_map(deps: &[&str]) -> Map<String, Value> {
    let mut m = Map::new();
    for d in deps {
        m.insert((*d).to_string(), json!("*"));
    }
    m
}

fn declare_deps(dir: &Path, deps: &[&str], dev_deps: &[&str]) {
    write_file(
        &dir.join("package.json"),
        &json!({
            "name": "test-project",
            "dependencies": deps_map(deps),
            "devDependencies": deps_map(dev_deps),
        })
        .to_string(),
    );
}

fn create_package_v(dir: &Path, pkg: &str, version: &str) -> PathBuf {
    let pkg_dir = dir.join("node_modules").join(pkg);
    fs::create_dir_all(&pkg_dir).unwrap();
    write_file(
        &pkg_dir.join("package.json"),
        &json!({"name": pkg, "version": version}).to_string(),
    );
    pkg_dir
}

fn create_package(dir: &Path, pkg: &str) -> PathBuf {
    create_package_v(dir, pkg, "1.0.0")
}

fn declare_package_skill(dir: &Path, dep: &str, skill: &str) -> PathBuf {
    declare_deps(dir, &[dep], &[]);
    let skill_dir = create_package(dir, dep).join(format!("skills{MAIN_SEPARATOR}{skill}"));
    write_skill(&skill_dir, skill);
    skill_dir
}

fn declare_root_skill(dir: &Path, dep: &str, name: &str) {
    declare_deps(dir, &[dep], &[]);
    write_skill(&create_package(dir, dep), name);
}

fn snapshot_files(files: &[PathBuf]) -> Vec<Option<String>> {
    files
        .iter()
        .map(|file| fs::read_to_string(file).ok())
        .collect()
}

/// Shared arrange for the preserve-synced-files cases: copy-mode sync of the
/// my-lib/helper package, then snapshot the synced files.
fn copy_synced_snapshot(dir: &Path) -> (PathBuf, Vec<PathBuf>, Vec<Option<String>>) {
    let source_skill = declare_package_skill(dir, "my-lib", "helper");
    write_file(&dir.join(".gitignore"), "node_modules/\n");
    let first = sync(dir, &["--copy", "--no-remote", "--no-frozen-lockfile"]);
    assert_ok(&first);
    let files = vec![
        canonical(dir, "helper").join("SKILL.md"),
        dir.join(format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}helper{MAIN_SEPARATOR}SKILL.md"
        )),
        source_skill.join("SKILL.md"),
        dir.join("skills-lock.json"),
        dir.join(".gitignore"),
    ];
    let before = snapshot_files(&files);
    (source_skill, files, before)
}

/// upstream `sync` helper in most describe blocks: extra flags appended after `-a claude-code`.
fn sync(dir: &Path, flags: &[&str]) -> CliResult {
    let mut args: Vec<&str> = vec!["sync", "-y", "-a", "claude-code"];
    args.extend_from_slice(flags);
    run_cli(&args, Some(dir), None, None, None)
}

fn cli(dir: &Path, args: &[&str]) -> CliResult {
    run_cli(args, Some(dir), None, None, None)
}

fn lock_path(dir: &Path) -> PathBuf {
    dir.join("skills-lock.json")
}

fn read_lock(dir: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(lock_path(dir)).unwrap()).unwrap()
}

fn read_lock_str(dir: &Path) -> String {
    fs::read_to_string(lock_path(dir)).unwrap()
}

fn canonical(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!(".agents{MAIN_SEPARATOR}skills"))
        .join(name)
}

fn installed(dir: &Path, name: &str) -> bool {
    canonical(dir, name).exists()
}

fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| m.file_type().is_dir())
        .unwrap_or(false)
}

fn symlink_dir(original: &Path, link: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(original, link).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_dir(original, link).unwrap();
    #[cfg(not(any(unix, windows)))]
    panic!("symlink unsupported on this platform");
    #[cfg(not(any(unix, windows)))]
    let _ = (original, link);
}

fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn link_target(path: &Path) -> PathBuf {
    let target = fs::read_link(path).unwrap();
    let joined = if target.is_absolute() {
        target
    } else {
        path.parent().unwrap().join(target)
    };
    normalize_path(&joined)
}

fn assert_same_realpath(a: &Path, b: &Path) {
    assert_eq!(fs::canonicalize(a).unwrap(), fs::canonicalize(b).unwrap());
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(["-c", "user.email=a@b.c", "-c", "user.name=t"])
        .args(args)
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?} failed in {}", dir.display());
}

fn git_untracked(dir: &Path) -> Vec<String> {
    let out = Command::new("git")
        .args(["status", "--porcelain", "-uall"])
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git status failed");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.strip_prefix("?? "))
        .map(|s| s.to_string())
        .collect()
}

fn write_package_json(dir: &Path, data: &Value) {
    fs::create_dir_all(dir).unwrap();
    write_file(&dir.join("package.json"), &data.to_string());
}

/// Project root inside a fresh outer tempdir, so sibling repos (remote tests) are cleaned on drop.
fn project_dir() -> (tempfile::TempDir, PathBuf) {
    let outer = tempfile::tempdir().unwrap();
    let dir = outer.path().join("project");
    fs::create_dir_all(&dir).unwrap();
    (outer, dir)
}

fn create_skills_repo(dir: &Path, dir_name: &str, names: &[&str]) -> String {
    let base = dir.file_name().unwrap().to_string_lossy().into_owned();
    let repo = dir.parent().unwrap().join(format!("{base}-{dir_name}"));
    for name in names {
        write_skill(&repo.join("skills").join(name), name);
    }
    git(&repo, &["init", "-q"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "skills"]);
    format!("file://{}", repo.display())
}

fn remove_repo(url: &str) {
    let path = PathBuf::from(url.strip_prefix("file://").unwrap());
    let _ = fs::remove_dir_all(path);
}

fn declare_project(dir: &Path, deps: &[&str], skills: Option<Value>) {
    let mut obj = json!({"name": "test-project", "dependencies": deps_map(deps)});
    if let Some(s) = skills {
        obj["skills"] = s;
    }
    write_file(&dir.join("package.json"), &obj.to_string());
}

fn create_pack(dir: &Path, name: &str, skills: Value) {
    write_package_json(
        dir,
        &json!({"name": name, "version": "1.0.0", "skills": skills}),
    );
}

fn declare_pack(dir: &Path, skills: Value) {
    declare_project(dir, &["my-pack"], None);
    let pkg = create_package(dir, "my-pack");
    write_file(
        &pkg.join("package.json"),
        &json!({"name": "my-pack", "skills": skills}).to_string(),
    );
}

fn write_json(path: &Path, data: &Value) {
    write_file(path, &data.to_string());
}

fn create_skill_package(dir: &Path, name: &str, skill: &str) {
    write_json(
        &dir.join("package.json"),
        &json!({"name": name, "version": "1.0.0"}),
    );
    write_skill(&dir.join("skills").join(skill), skill);
}

fn setup_filters(dir: &Path) {
    declare_deps(dir, &["@acme/tools", "@acme/docs", "other-lib"], &[]);
    write_skill(
        &create_package(dir, "@acme/tools").join(format!("skills{MAIN_SEPARATOR}tool-a")),
        "tool-a",
    );
    let docs = create_package(dir, "@acme/docs");
    write_skill(
        &docs.join(format!("skills{MAIN_SEPARATOR}docs-a")),
        "docs-a",
    );
    write_skill(
        &docs.join(format!("skills{MAIN_SEPARATOR}docs-b")),
        "docs-b",
    );
    write_skill(
        &create_package(dir, "other-lib").join(format!("skills{MAIN_SEPARATOR}other-a")),
        "other-a",
    );
}

/// Project with one packaged skill, synced once so the lock matches it; installed dirs then removed.
fn synced_project(dir: &Path) -> (PathBuf, String) {
    declare_deps(dir, &["my-pkg"], &[]);
    let skill_dir =
        create_package_v(dir, "my-pkg", "1.0.0").join(format!("skills{MAIN_SEPARATOR}helper"));
    write_skill(&skill_dir, "helper");
    sync(dir, &[]);
    let _ = fs::remove_dir_all(dir.join(".agents"));
    let _ = fs::remove_dir_all(dir.join(".claude"));
    let lock = read_lock_str(dir);
    (skill_dir, lock)
}

/// Synced and still linked, with the lock rewritten as v1 holding its trusted legacy hash.
fn v1_project(dir: &Path) -> (PathBuf, String) {
    declare_deps(dir, &["my-pkg"], &[]);
    let skill_dir =
        create_package_v(dir, "my-pkg", "1.0.0").join(format!("skills{MAIN_SEPARATOR}helper"));
    write_skill(&skill_dir, "helper");
    sync(dir, &[]);
    let mut lock = read_lock(dir);
    lock["version"] = json!(1);
    let hash = compute_legacy_skill_folder_hash(&skill_dir).unwrap();
    lock["skills"]["helper"]["computedHash"] = Value::String(hash);
    write_file(
        &lock_path(dir),
        &format!("{}\n", serde_json::to_string_pretty(&lock).unwrap()),
    );
    (skill_dir, read_lock_str(dir))
}

/// Install `gone` from `old-lib` and `kept` from `my-lib`, then drop `old-lib` from deps.
fn sync_then_remove_dependency(dir: &Path, first_sync_flags: &[&str]) {
    declare_deps(dir, &["old-lib", "my-lib"], &[]);
    write_skill(
        &create_package(dir, "old-lib").join(format!("skills{MAIN_SEPARATOR}gone")),
        "gone",
    );
    write_skill(
        &create_package(dir, "my-lib").join(format!("skills{MAIN_SEPARATOR}kept")),
        "kept",
    );
    fs::create_dir_all(dir.join(".claude")).unwrap();
    sync(dir, first_sync_flags);
    declare_deps(dir, &["my-lib"], &[]);
}

fn init_git_repo(dir: &Path) {
    git(dir, &["init", "-q"]);
}

// ---- sync command: it.each(['sync', 'experimental_sync']) installs packaged skills ----

#[test]
fn installs_packaged_skills_sync_and_experimental_sync() {
    for command in ["sync", "experimental_sync"] {
        let td = tempfile::tempdir().unwrap();
        let dir = td.path();
        declare_package_skill(dir, "my-lib", "helper");
        let result = cli(dir, &[command, "-y", "-a", "claude-code"]);
        assert_eq!(result.exit_code, 0, "command {command}: {}", result.stdout);
        assert!(dir
            .join(format!(
                ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}helper{MAIN_SEPARATOR}SKILL.md"
            ))
            .exists());
        let lock = read_lock(dir);
        assert_eq!(
            lock["skills"]["helper"]["sourceType"].as_str(),
            Some("node_modules"),
            "command {command}"
        );
    }
}

#[test]
fn sync_universal_agent_links_canonical_to_package_source_not_itself() {
    // Regression: universal agents install straight into the canonical dir.
    // Linking canonical -> canonical replaced the source link with a
    // self-loop symlink (ELOOP when reading SKILL.md through it).
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_deps(dir, &["my-lib"], &[]);
    let pkg_skill_dir = create_package(dir, "my-lib").join(format!("skills{MAIN_SEPARATOR}helper"));
    write_skill(&pkg_skill_dir, "helper");
    for agent in ["cursor", "opencode"] {
        let result = cli(dir, &["sync", "-y", "-a", agent]);
        assert_eq!(result.exit_code, 0, "agent {agent}: {}", result.stdout);
        let canon = canonical(dir, "helper");
        assert!(
            is_symlink(&canon),
            "agent {agent}: canonical should be a symlink"
        );
        assert_same_realpath(&canon, &pkg_skill_dir);
        let through = fs::read_to_string(canon.join("SKILL.md")).unwrap_or_else(|e| {
            panic!("agent {agent}: SKILL.md through canonical unreadable: {e}")
        });
        assert!(through.contains("name: helper"), "agent {agent}");
    }
}

#[test]
fn sync_copy_mode_universal_agent_installs_readable_skill() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_package_skill(dir, "my-lib", "helper");
    let result = cli(dir, &["sync", "-y", "--copy", "-a", "cursor"]);
    assert_ok(&result);
    let through = fs::read_to_string(canonical(dir, "helper").join("SKILL.md"))
        .expect("SKILL.md through canonical readable in copy mode");
    assert!(through.contains("name: helper"));
}

// ---- package discovery ----

#[test]
fn package_discovery_finds_skill_md_at_package_root() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_root_skill(dir, "my-skill-pkg", "root-skill");
    let result = sync(dir, &[]);
    assert_stdout_contains(&result, "root-skill");
    assert_stdout_contains(&result, "my-skill-pkg");
}

#[test]
fn package_discovery_finds_skills_in_skills_and_dist_skills() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_deps(dir, &["my-lib"], &[]);
    let pkg_dir = create_package(dir, "my-lib");
    write_skill(
        &pkg_dir.join(format!("skills{MAIN_SEPARATOR}helper-skill")),
        "helper-skill",
    );
    write_skill(
        &pkg_dir.join(format!(
            "dist{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}built-skill"
        )),
        "built-skill",
    );
    let result = sync(dir, &[]);
    assert_stdout_contains(&result, "helper-skill");
    assert_stdout_contains(&result, "built-skill");
    assert_stdout_contains(&result, "my-lib");
}

#[test]
fn package_discovery_finds_skills_in_scoped_packages() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_root_skill(dir, "@acme/tools", "acme-tool");
    let result = sync(dir, &[]);
    assert_stdout_contains(&result, "acme-tool");
    assert_stdout_contains(&result, "@acme/tools");
}

#[test]
fn package_discovery_reads_dev_dependencies_too() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_deps(dir, &[], &["dev-tool"]);
    write_skill(&create_package(dir, "dev-tool"), "dev-skill");
    let result = sync(dir, &[]);
    assert_stdout_contains(&result, "dev-skill");
}

#[test]
fn package_discovery_reads_optional_and_peer_dependencies() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    write_file(
        &dir.join("package.json"),
        &json!({
            "optionalDependencies": {"opt-tool": "*", "not-installed": "*"},
            "peerDependencies": {"peer-tool": "*"},
        })
        .to_string(),
    );
    write_skill(&create_package(dir, "opt-tool"), "opt-skill");
    write_skill(&create_package(dir, "peer-tool"), "peer-skill");
    let result = sync(dir, &[]);
    assert_ok(&result);
    assert!(installed(dir, "opt-skill"));
    assert!(installed(dir, "peer-skill"));
}

#[test]
fn package_discovery_ignores_packages_not_direct_dependencies() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_root_skill(dir, "direct-pkg", "direct-skill");
    write_skill(&create_package(dir, "transitive-pkg"), "transitive-skill");
    let result = sync(dir, &[]);
    assert_stdout_contains(&result, "direct-skill");
    assert_stdout_not_contains(&result, "transitive-skill");
    assert!(!installed(dir, "transitive-skill"));
}

#[test]
fn package_discovery_ignores_other_folders_inside_a_package() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_deps(dir, &["my-lib"], &[]);
    let pkg_dir = create_package(dir, "my-lib");
    write_skill(
        &pkg_dir.join(format!("examples{MAIN_SEPARATOR}demo")),
        "example-skill",
    );
    write_skill(
        &pkg_dir.join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}consumed"
        )),
        "consumed-skill",
    );
    let result = sync(dir, &[]);
    assert_stdout_contains(&result, "No skills found");
}

#[test]
fn package_discovery_follows_symlinked_package_directory_pnpm_layout() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_deps(dir, &["linked-pkg"], &[]);
    let store_dir = dir.join(format!("node_modules{MAIN_SEPARATOR}.pnpm{MAIN_SEPARATOR}linked-pkg@1.0.0{MAIN_SEPARATOR}node_modules"));
    let real_pkg_dir = store_dir.join("linked-pkg");
    fs::create_dir_all(&real_pkg_dir).unwrap();
    write_file(
        &real_pkg_dir.join("package.json"),
        &json!({"name": "linked-pkg", "version": "1.0.0"}).to_string(),
    );
    write_skill(
        &real_pkg_dir.join(format!("skills{MAIN_SEPARATOR}linked-skill")),
        "linked-skill",
    );
    symlink_dir(
        &real_pkg_dir,
        &dir.join(format!("node_modules{MAIN_SEPARATOR}linked-pkg")),
    );
    let result = sync(dir, &[]);
    assert_stdout_contains(&result, "linked-skill");
}

#[test]
fn package_discovery_shows_no_skills_when_dependencies_ship_none() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_deps(dir, &["plain-pkg"], &[]);
    create_package(dir, "plain-pkg");
    let result = cli(dir, &["sync", "-y"]);
    assert_stdout_contains(&result, "No skills found");
}

#[test]
fn package_discovery_shows_no_skills_when_no_package_json() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    write_skill(&create_package(dir, "orphan-pkg"), "orphan-skill");
    let result = cli(dir, &["sync", "-y"]);
    assert_stdout_contains(&result, "No skills found");
}

// ---- skills-lock.json ----

#[test]
fn lock_records_package_version_and_skill_path() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_deps(dir, &["my-pkg"], &[]);
    let pkg_dir = create_package_v(dir, "my-pkg", "2.3.4");
    write_skill(
        &pkg_dir.join(format!("skills{MAIN_SEPARATOR}lock-test-skill")),
        "lock-test-skill",
    );
    sync(dir, &[]);
    let lock = read_lock(dir);
    assert_eq!(lock["version"].as_u64(), Some(2));
    let entry = &lock["skills"]["lock-test-skill"];
    assert_eq!(entry["source"].as_str(), Some("my-pkg"));
    assert_eq!(entry["sourceType"].as_str(), Some("node_modules"));
    assert_eq!(
        entry["skillPath"].as_str(),
        Some("skills/lock-test-skill/SKILL.md")
    );
    assert_eq!(entry["version"].as_str(), Some("2.3.4"));
    let hash = entry["computedHash"].as_str().unwrap();
    assert_eq!(hash.len(), 64);
    assert!(hash
        .chars()
        .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)));
    assert_eq!(entry.as_object().unwrap().len(), 5);
}

#[test]
fn lock_records_skill_md_as_path_for_root_skill() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_root_skill(dir, "my-pkg", "root-skill");
    sync(dir, &[]);
    let lock = read_lock(dir);
    assert_eq!(
        lock["skills"]["root-skill"]["skillPath"].as_str(),
        Some("SKILL.md")
    );
}

#[test]
fn lock_sorts_skills_alphabetically() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let names = ["zebra-skill", "alpha-skill", "mid-skill"];
    declare_deps(dir, &names, &[]);
    for name in names {
        write_skill(&create_package(dir, name), name);
    }
    sync(dir, &[]);
    let lock = read_lock(dir);
    let mut keys: Vec<&str> = lock["skills"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, ["alpha-skill", "mid-skill", "zebra-skill"]);
    let raw = read_lock_str(dir);
    let alpha = raw.find("alpha-skill").unwrap();
    let mid = raw.find("mid-skill").unwrap();
    let zebra = raw.find("zebra-skill").unwrap();
    assert!(alpha < mid && mid < zebra, "raw lock order: {raw}");
}

// ---- --frozen-lockfile ----

#[test]
fn frozen_installs_skills_matching_lock_without_touching_it() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let (_skill_dir, lock) = synced_project(dir);
    let result = sync(dir, &["--frozen-lockfile"]);
    assert_ok(&result);
    assert!(installed(dir, "helper"));
    assert_eq!(read_lock_str(dir), lock);
}

#[test]
fn frozen_fails_when_packaged_skill_not_in_lock() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_package_skill(dir, "my-pkg", "helper");
    let result = sync(dir, &["--frozen-lockfile"]);
    assert_exit1(&result);
    assert_stdout_contains(&result, "helper is not in skills-lock.json");
    assert!(!installed(dir, "helper"));
    assert!(!lock_path(dir).exists());
}

#[test]
fn frozen_fails_when_packaged_skill_changed_since_lock() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let (skill_dir, lock) = synced_project(dir);
    write_file(&skill_dir.join("SKILL.md"), &skill_md("helper", "changed"));
    let result = sync(dir, &["--frozen-lockfile"]);
    assert_exit1(&result);
    assert_stdout_contains(&result, "helper has changed");
    assert!(!installed(dir, "helper"));
    assert_eq!(read_lock_str(dir), lock);
}

#[test]
fn frozen_fails_when_package_version_changed() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let (_skill_dir, lock) = synced_project(dir);
    create_package_v(dir, "my-pkg", "1.1.0");
    let result = sync(dir, &["--frozen-lockfile"]);
    assert_exit1(&result);
    assert!(
        result
            .stdout
            .contains("version 1.1.0, skills-lock.json has 1.0.0"),
        "{}",
        result.stdout
    );
    assert_eq!(read_lock_str(dir), lock);
}

#[test]
fn frozen_fails_when_lock_skill_no_longer_provided_by_dependency() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let (_skill_dir, lock) = synced_project(dir);
    fs::remove_dir_all(dir.join(format!("node_modules{MAIN_SEPARATOR}my-pkg"))).unwrap();
    let result = sync(dir, &["--frozen-lockfile"]);
    assert_exit1(&result);
    assert!(
        result
            .stdout
            .contains("helper is no longer provided by a dependency"),
        "{}",
        result.stdout
    );
    assert_eq!(read_lock_str(dir), lock);
}

#[test]
fn frozen_v1_accepts_installed_skills_matching_v1_hash() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let (_skill_dir, lock) = v1_project(dir);
    let result = sync(dir, &["--frozen-lockfile"]);
    assert_ok(&result);
    assert_eq!(read_lock_str(dir), lock);
}

#[test]
fn frozen_v1_rejects_skill_changed_after_v1_lock() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let (skill_dir, lock) = v1_project(dir);
    write_file(&skill_dir.join("SKILL.md"), &skill_md("helper", "tampered"));
    let result = sync(dir, &["--frozen-lockfile"]);
    assert_exit1(&result);
    assert_stdout_contains(&result, "helper has no content hash");
    assert_eq!(read_lock_str(dir), lock);
}

#[test]
fn frozen_is_default_in_ci_and_no_frozen_turns_it_off() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_package_skill(dir, "my-pkg", "helper");
    let env = env_of(&[("CI", "true")]);
    let frozen = run_cli(
        &["sync", "-y", "-a", "claude-code"],
        Some(dir),
        Some(&env),
        None,
        None,
    );
    assert_exit1(&frozen);
    assert!(!lock_path(dir).exists());
    let thawed = run_cli(
        &["sync", "-y", "-a", "claude-code", "--no-frozen-lockfile"],
        Some(dir),
        Some(&env),
        None,
        None,
    );
    assert_ok(&thawed);
    assert!(lock_path(dir).exists());
}

// ---- linking ----

#[test]
fn linking_returns_nonzero_when_packaged_skill_cannot_be_installed() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_package_skill(dir, "my-lib", "helper");
    write_file(&dir.join(".agents"), "not a directory");
    let result = cli(dir, &["sync", "-y", "-a", "codex"]);
    assert_stdout_contains(&result, "Failed to install");
    assert_exit1(&result);
}

#[test]
fn linking_canonical_dir_into_node_modules_and_agent_dirs_to_canonical() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_deps(dir, &["my-lib"], &[]);
    let skill_dir = create_package(dir, "my-lib").join(format!("skills{MAIN_SEPARATOR}linked"));
    write_skill(&skill_dir, "linked");
    fs::create_dir_all(dir.join(".claude")).unwrap();
    sync(dir, &[]);
    assert!(is_symlink(&canonical(dir, "linked")));
    assert_same_realpath(&canonical(dir, "linked"), &skill_dir);
    let agent_dir = dir.join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}linked"
    ));
    assert!(is_symlink(&agent_dir));
    assert_same_realpath(&link_target(&agent_dir), &canonical(dir, "linked"));
}

#[test]
fn linking_relinks_on_every_run_without_changing_result() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_package_skill(dir, "my-lib", "stable");
    sync(dir, &[]);
    let result = sync(dir, &[]);
    assert_stdout_contains(&result, "Synced 1 skill");
    assert!(is_symlink(&canonical(dir, "stable")));
}

#[test]
fn linking_sees_package_updates_through_the_link() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_deps(dir, &["my-lib"], &[]);
    let skill_dir = create_package(dir, "my-lib").join(format!("skills{MAIN_SEPARATOR}live"));
    write_skill(&skill_dir, "live");
    sync(dir, &[]);
    write_file(
        &skill_dir.join("SKILL.md"),
        &skill_md("live", "updated description"),
    );
    let content = fs::read_to_string(canonical(dir, "live").join("SKILL.md")).unwrap();
    assert!(content.contains("updated description"), "{content}");
}

#[test]
fn linking_copies_with_copy_flag() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_package_skill(dir, "my-lib", "copied");
    cli(dir, &["sync", "-y", "-a", "claude-code", "--copy"]);
    let agent_dir = dir.join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}copied"
    ));
    assert!(is_real_dir(&agent_dir));
    assert!(agent_dir.join("SKILL.md").exists());
}

#[test]
fn linking_creates_named_agent_directory_with_copy_trae() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_package_skill(dir, "my-lib", "trae-copy");
    cli(dir, &["sync", "-y", "-a", "trae", "--copy"]);
    assert!(dir
        .join(format!(
            ".trae{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}trae-copy{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
}

#[test]
fn linking_replaces_copy_from_earlier_sync_with_a_link() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_deps(dir, &["my-lib"], &[]);
    let skill_dir = create_package(dir, "my-lib").join(format!("skills{MAIN_SEPARATOR}migrated"));
    write_skill(&skill_dir, "migrated");
    write_skill(&canonical(dir, "migrated"), "migrated");
    write_file(
        &lock_path(dir),
        &json!({
            "version": 2,
            "skills": {
                "migrated": {"source": "my-lib", "sourceType": "node_modules", "computedHash": "stale"}
            }
        })
        .to_string(),
    );
    sync(dir, &[]);
    assert!(is_symlink(&canonical(dir, "migrated")));
    assert_same_realpath(&canonical(dir, "migrated"), &skill_dir);
}

#[test]
fn linking_dry_run_changes_nothing() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_package_skill(dir, "my-lib", "planned");
    let result = cli(dir, &["sync", "-y", "-a", "claude-code", "--dry-run"]);
    assert_stdout_contains(&result, "planned");
    assert_stdout_contains(&result, "Dry run");
    assert!(!installed(dir, "planned"));
    assert!(!lock_path(dir).exists());
}

// ---- conflicts ----

#[test]
fn conflicts_never_shadows_skill_installed_with_skills_add() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_package_skill(dir, "my-lib", "shared");
    write_skill(&canonical(dir, "shared"), "shared");
    write_file(
        &lock_path(dir),
        &json!({
            "version": 2,
            "skills": {"shared": {"source": "owner/repo", "sourceType": "github", "computedHash": "x"}}
        })
        .to_string(),
    );
    let result = sync(dir, &[]);
    assert_stdout_contains(&result, "Skipped");
    assert_stdout_contains(&result, "skills add");
    assert!(is_real_dir(&canonical(dir, "shared")));
    let lock = read_lock(dir);
    assert_eq!(
        lock["skills"]["shared"]["sourceType"].as_str(),
        Some("github")
    );
}

#[test]
fn conflicts_never_replaces_handwritten_skill_directory() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_package_skill(dir, "my-lib", "mine");
    write_skill(&canonical(dir, "mine"), "mine");
    write_file(&canonical(dir, "mine").join("notes.md"), "keep me");
    let result = sync(dir, &[]);
    assert_stdout_contains(&result, "Skipped");
    assert_stdout_contains(&result, "already exists");
    assert!(canonical(dir, "mine").join("notes.md").exists());
}

#[test]
fn conflicts_never_replaces_symlink_pointing_elsewhere() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_package_skill(dir, "my-lib", "elsewhere");
    let other = dir.join("other-skill");
    write_skill(&other, "elsewhere");
    fs::create_dir_all(dir.join(format!(".agents{MAIN_SEPARATOR}skills"))).unwrap();
    symlink_dir(&other, &canonical(dir, "elsewhere"));
    let result = sync(dir, &[]);
    assert_stdout_contains(&result, "Skipped");
    assert_stdout_contains(&result, "is a symlink to");
    assert_same_realpath(&canonical(dir, "elsewhere"), &other);
}

#[test]
fn conflicts_installs_neither_when_two_packages_ship_same_skill() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_deps(dir, &["pkg-a", "pkg-b"], &[]);
    write_skill(
        &create_package(dir, "pkg-a").join(format!("skills{MAIN_SEPARATOR}migrate")),
        "migrate",
    );
    write_skill(
        &create_package(dir, "pkg-b").join(format!("skills{MAIN_SEPARATOR}migrate")),
        "migrate",
    );
    let result = sync(dir, &[]);
    assert_stdout_contains(&result, "pkg-a");
    assert_stdout_contains(&result, "pkg-b");
    assert_stdout_contains(&result, "Nothing to sync");
    assert!(!installed(dir, "migrate"));
}

// ---- cleanup ----

#[test]
fn cleanup_removes_links_and_lock_entries_for_removed_dependency() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    sync_then_remove_dependency(dir, &[]);
    let result = sync(dir, &[]);
    assert_stdout_contains(&result, "Removed");
    assert!(!installed(dir, "gone"));
    assert!(!dir
        .join(format!(".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}gone"))
        .exists());
    let lock = read_lock(dir);
    assert!(lock["skills"].get("gone").is_none());
    assert!(is_symlink(&canonical(dir, "kept")));
    assert!(lock["skills"].get("kept").is_some());
}

#[test]
fn cleanup_removes_skills_when_last_dependency_removed() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_package_skill(dir, "old-lib", "gone");
    sync(dir, &[]);
    declare_deps(dir, &[], &[]);
    let result = sync(dir, &[]);
    assert_stdout_contains(&result, "No skills found");
    assert!(!installed(dir, "gone"));
    let lock = read_lock(dir);
    assert!(lock["skills"].get("gone").is_none());
}

#[test]
fn cleanup_removes_copies_made_with_copy() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    sync_then_remove_dependency(dir, &["--copy"]);
    assert!(is_real_dir(&dir.join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}gone"
    ))));
    sync(dir, &[]);
    assert!(!dir
        .join(format!(".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}gone"))
        .exists());
}

#[test]
fn cleanup_keeps_an_eve_copy_the_user_edited() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    sync_then_remove_dependency(dir, &["-a", "eve"]);
    let eve_copy = dir.join(format!("agent{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}gone"));
    write_file(&eve_copy.join("notes.md"), "my work");
    let result = sync(dir, &[]);
    assert_eq!(
        fs::read_to_string(eve_copy.join("notes.md")).unwrap(),
        "my work"
    );
    assert!(
        result.stderr.contains("SKILLS_REMOVE_UNMANAGED_DIR_KEPT"),
        "{}",
        result.stderr
    );
    assert!(!installed(dir, "gone"));
    let lock = read_lock(dir);
    assert!(lock["skills"].get("gone").is_none());
}

#[test]
fn cleanup_removes_unmodified_copy_sync_made_in_data_skills_folder() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    sync_then_remove_dependency(dir, &["-a", "astrbot", "--copy"]);
    assert!(is_real_dir(&dir.join(format!(
        "data{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}gone"
    ))));
    sync(dir, &[]);
    assert!(!dir
        .join(format!("data{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}gone"))
        .exists());
}

#[test]
fn cleanup_removes_unmodified_copy_sync_made_for_eve() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    sync_then_remove_dependency(dir, &["-a", "eve"]);
    let eve_copy = dir.join(format!("agent{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}gone"));
    assert!(is_real_dir(&eve_copy));
    let result = sync(dir, &[]);
    assert!(!eve_copy.exists());
    assert!(
        !result.stderr.contains("SKILLS_REMOVE_UNMANAGED_DIR_KEPT"),
        "{}",
        result.stderr
    );
}

#[test]
fn cleanup_keeps_eve_copy_the_user_edited() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    sync_then_remove_dependency(dir, &["-a", "eve"]);
    let eve_copy = dir.join(format!("agent{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}gone"));
    write_file(&eve_copy.join("notes.md"), "my work");
    let result = sync(dir, &[]);
    assert_eq!(
        fs::read_to_string(eve_copy.join("notes.md")).unwrap(),
        "my work"
    );
    assert!(
        result.stderr.contains("SKILLS_REMOVE_UNMANAGED_DIR_KEPT"),
        "{}",
        result.stderr
    );
}

#[test]
fn cleanup_keeps_handwritten_canonical_matching_remapped_lock_hash_mismatch() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_deps(dir, &[], &[]);
    let handwritten = canonical(dir, "代码审查");
    write_skill(&handwritten, "代码审查");
    write_file(&handwritten.join("notes.md"), "keep me");
    let zero_hash = "0".repeat(64);
    write_file(
        &lock_path(dir),
        &json!({
            "version": 2,
            "skills": {
                "代码审查": {
                    "source": "pkg-a",
                    "sourceType": "node_modules",
                    "version": "1.0.0",
                    "computedHash": zero_hash
                }
            }
        })
        .to_string(),
    );
    sync(dir, &[]);
    assert_eq!(
        fs::read_to_string(handwritten.join("notes.md")).unwrap(),
        "keep me"
    );
    let lock = read_lock(dir);
    assert!(lock["skills"].get("代码审查").is_none());
}

#[test]
fn cleanup_refuses_overwrite_handwritten_when_remapped_lock_exists() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_deps(dir, &["pkg-a"], &[]);
    write_skill(
        &create_package(dir, "pkg-a").join(format!("skills{MAIN_SEPARATOR}review")),
        "代码审查",
    );
    let handwritten = canonical(dir, "代码审查");
    write_skill(&handwritten, "代码审查");
    write_file(&handwritten.join("notes.md"), "keep me");
    let zero_hash = "0".repeat(64);
    write_file(
        &lock_path(dir),
        &json!({
            "version": 2,
            "skills": {
                "代码审查": {
                    "source": "pkg-a",
                    "sourceType": "node_modules",
                    "version": "1.0.0",
                    "computedHash": zero_hash
                }
            }
        })
        .to_string(),
    );
    sync(dir, &[]);
    assert_eq!(
        fs::read_to_string(handwritten.join("notes.md")).unwrap(),
        "keep me"
    );
}

#[test]
fn cleanup_never_removes_skills_add_or_handwritten_skills() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_deps(dir, &[], &[]);
    write_skill(&canonical(dir, "added"), "added");
    write_skill(&canonical(dir, "handwritten"), "handwritten");
    write_file(
        &lock_path(dir),
        &json!({
            "version": 2,
            "skills": {"added": {"source": "owner/repo", "sourceType": "github", "computedHash": "x"}}
        })
        .to_string(),
    );
    sync(dir, &[]);
    assert!(canonical(dir, "added").join("SKILL.md").exists());
    assert!(canonical(dir, "handwritten").join("SKILL.md").exists());
    let lock = read_lock(dir);
    assert!(lock["skills"].get("added").is_some());
}

#[test]
fn cleanup_keeps_everything_with_no_cleanup() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    sync_then_remove_dependency(dir, &[]);
    sync(dir, &["--no-cleanup"]);
    assert!(is_symlink(&canonical(dir, "gone")));
    let lock = read_lock(dir);
    assert!(lock["skills"].get("gone").is_some());
}

#[test]
fn cleanup_only_reports_with_dry_run() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    sync_then_remove_dependency(dir, &[]);
    let result = sync(dir, &["--dry-run"]);
    assert_stdout_contains(&result, "Would remove");
    assert_stdout_contains(&result, "gone");
    assert!(is_symlink(&canonical(dir, "gone")));
    let lock = read_lock(dir);
    assert!(lock["skills"].get("gone").is_some());
}

// ---- filters ----

#[test]
fn filters_include_package_keeps_only_matching_packages() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    setup_filters(dir);
    sync(dir, &["--include", "@acme/*"]);
    assert!(installed(dir, "tool-a"));
    assert!(installed(dir, "docs-a"));
    assert!(!installed(dir, "other-a"));
}

#[test]
fn filters_exclude_package_skips_every_skill_of_package() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    setup_filters(dir);
    sync(dir, &["--exclude", "@acme/docs", "other-lib"]);
    assert!(installed(dir, "tool-a"));
    assert!(!installed(dir, "docs-a"));
    assert!(!installed(dir, "docs-b"));
    assert!(!installed(dir, "other-a"));
}

#[test]
fn filters_exclude_package_skill_skips_one_skill() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    setup_filters(dir);
    sync(dir, &["--exclude", "@acme/docs#docs-a"]);
    assert!(!installed(dir, "docs-a"));
    assert!(installed(dir, "docs-b"));
}

#[test]
fn filters_include_package_skill_accepts_glob_for_skill() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    setup_filters(dir);
    sync(dir, &["--include", "@acme/docs#*-b"]);
    assert!(!installed(dir, "docs-a"));
    assert!(installed(dir, "docs-b"));
    assert!(!installed(dir, "tool-a"));
}

#[test]
fn filters_bare_pattern_matches_package_names_not_skill_names() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    setup_filters(dir);
    sync(dir, &["--exclude", "docs-a"]);
    assert!(installed(dir, "docs-a"));
}

#[test]
fn filters_exclude_wins_over_include() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    setup_filters(dir);
    sync(dir, &["--include", "@acme/**", "--exclude", "@acme/docs"]);
    assert!(installed(dir, "tool-a"));
    assert!(!installed(dir, "docs-a"));
}

#[test]
fn filters_excluding_earlier_installed_skill_removes_it() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    setup_filters(dir);
    sync(dir, &[]);
    assert!(installed(dir, "docs-a"));
    sync(dir, &["--exclude", "@acme/docs#docs-a"]);
    assert!(!installed(dir, "docs-a"));
    assert!(installed(dir, "docs-b"));
}

#[test]
fn filters_resolves_name_conflict_by_excluding_one_copy() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    setup_filters(dir);
    declare_deps(dir, &["pkg-a", "pkg-b"], &[]);
    write_skill(
        &create_package(dir, "pkg-a").join(format!("skills{MAIN_SEPARATOR}migrate")),
        "migrate",
    );
    write_skill(
        &create_package(dir, "pkg-b").join(format!("skills{MAIN_SEPARATOR}migrate")),
        "migrate",
    );
    let conflicted = sync(dir, &[]);
    assert_stdout_contains(&conflicted, "--exclude pkg-b#migrate");
    sync(dir, &["--exclude", "pkg-b#migrate"]);
    let lock = read_lock(dir);
    assert_eq!(lock["skills"]["migrate"]["source"].as_str(), Some("pkg-a"));
}

// ---- skills field ----

#[test]
fn skills_field_installs_npm_target_named_by_project() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_project(dir, &[], Some(json!(["npm:transitive-lib"])));
    write_skill(
        &create_package(dir, "transitive-lib").join(format!("skills{MAIN_SEPARATOR}helper")),
        "helper",
    );
    sync(dir, &[]);
    assert!(installed(dir, "helper"));
    let lock = read_lock(dir);
    assert_eq!(
        lock["skills"]["helper"]["source"].as_str(),
        Some("transitive-lib")
    );
    assert_eq!(lock["skills"]["helper"]["via"].as_str(), Some("."));
}

#[test]
fn skills_field_resolves_pack_entry_from_pack_itself_pnpm_layout() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_project(dir, &["my-pack"], None);
    let pack = dir.join(format!("node_modules{MAIN_SEPARATOR}my-pack"));
    create_pack(&pack, "my-pack", json!(["npm:nested-lib"]));
    let nested = pack.join(format!("node_modules{MAIN_SEPARATOR}nested-lib"));
    write_package_json(&nested, &json!({"name": "nested-lib", "version": "2.0.0"}));
    write_skill(
        &nested.join(format!("skills{MAIN_SEPARATOR}nested")),
        "nested",
    );
    sync(dir, &[]);
    assert!(installed(dir, "nested"));
    let lock = read_lock(dir);
    assert_eq!(
        lock["skills"]["nested"]["source"].as_str(),
        Some("nested-lib")
    );
    assert_eq!(lock["skills"]["nested"]["version"].as_str(), Some("2.0.0"));
    assert_eq!(lock["skills"]["nested"]["via"].as_str(), Some("my-pack"));
}

#[test]
fn skills_field_object_entry_keeps_only_named_skills() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_project(
        dir,
        &[],
        Some(json!([{"source": "npm:multi-lib", "skills": ["wanted"]}])),
    );
    let lib = create_package(dir, "multi-lib");
    write_skill(&lib.join(format!("skills{MAIN_SEPARATOR}wanted")), "wanted");
    write_skill(
        &lib.join(format!("skills{MAIN_SEPARATOR}unwanted")),
        "unwanted",
    );
    sync(dir, &[]);
    assert!(installed(dir, "wanted"));
    assert!(!installed(dir, "unwanted"));
}

#[test]
fn skills_field_follows_npm_chains_and_stops_at_cycles() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_project(dir, &["pack-a"], None);
    create_pack(
        &dir.join(format!("node_modules{MAIN_SEPARATOR}pack-a")),
        "pack-a",
        json!(["npm:pack-b"]),
    );
    create_pack(
        &dir.join(format!("node_modules{MAIN_SEPARATOR}pack-b")),
        "pack-b",
        json!(["npm:pack-a", "npm:leaf"]),
    );
    write_skill(
        &create_package(dir, "leaf").join(format!("skills{MAIN_SEPARATOR}leaf-skill")),
        "leaf-skill",
    );
    let result = sync(dir, &[]);
    assert_ok(&result);
    assert!(installed(dir, "leaf-skill"));
    let lock = read_lock(dir);
    assert_eq!(lock["skills"]["leaf-skill"]["via"].as_str(), Some("pack-b"));
}

#[test]
fn skills_field_installs_skill_once_when_two_packs_name_same_package() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_project(dir, &["pack-a", "pack-b"], None);
    create_pack(
        &dir.join(format!("node_modules{MAIN_SEPARATOR}pack-a")),
        "pack-a",
        json!(["npm:shared-lib"]),
    );
    create_pack(
        &dir.join(format!("node_modules{MAIN_SEPARATOR}pack-b")),
        "pack-b",
        json!(["npm:shared-lib"]),
    );
    write_skill(
        &create_package(dir, "shared-lib").join(format!("skills{MAIN_SEPARATOR}shared")),
        "shared",
    );
    sync(dir, &[]);
    assert!(installed(dir, "shared"));
}

#[test]
fn skills_field_prefers_direct_dependency_over_transitive_same_skill() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_project(dir, &["direct-lib", "my-pack"], None);
    write_skill(
        &create_package(dir, "direct-lib").join(format!("skills{MAIN_SEPARATOR}migrate")),
        "migrate",
    );
    create_pack(
        &dir.join(format!("node_modules{MAIN_SEPARATOR}my-pack")),
        "my-pack",
        json!(["npm:far-lib"]),
    );
    write_skill(
        &create_package(dir, "far-lib").join(format!("skills{MAIN_SEPARATOR}migrate")),
        "migrate",
    );
    let result = sync(dir, &[]);
    assert_stdout_contains(&result, "closer to the project");
    let lock = read_lock(dir);
    assert_eq!(
        lock["skills"]["migrate"]["source"].as_str(),
        Some("direct-lib")
    );
}

#[test]
fn skills_field_stops_when_project_names_uninstalled_package() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_project(dir, &["ok-lib"], Some(json!(["npm:missing-lib"])));
    write_skill(
        &create_package(dir, "ok-lib").join(format!("skills{MAIN_SEPARATOR}ok")),
        "ok",
    );
    let result = sync(dir, &[]);
    assert_exit1(&result);
    assert!(
        result.stdout.contains("cannot resolve \"npm:missing-lib\""),
        "{}",
        result.stdout
    );
    assert!(!installed(dir, "ok"));
}

#[test]
fn skills_field_stops_on_malformed_project_field() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_project(dir, &[], Some(json!([{"source": "npm:x", "ref": "v1"}])));
    let result = sync(dir, &[]);
    assert_exit1(&result);
    assert!(
        result.stdout.contains("\"ref\" cannot be used"),
        "{}",
        result.stdout
    );
}

#[test]
fn skills_field_warns_and_continues_when_dependency_names_uninstalled() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_project(dir, &["my-pack", "ok-lib"], None);
    create_pack(
        &dir.join(format!("node_modules{MAIN_SEPARATOR}my-pack")),
        "my-pack",
        json!(["npm:missing-lib"]),
    );
    write_skill(
        &create_package(dir, "ok-lib").join(format!("skills{MAIN_SEPARATOR}ok")),
        "ok",
    );
    let result = sync(dir, &[]);
    assert_ok(&result);
    assert!(
        result
            .stdout
            .contains("my-pack: cannot resolve \"npm:missing-lib\""),
        "{}",
        result.stdout
    );
    assert!(installed(dir, "ok"));
}

#[test]
fn skills_field_ignores_dependency_whose_skills_key_is_not_array() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_project(dir, &["odd-lib"], None);
    create_pack(
        &dir.join(format!("node_modules{MAIN_SEPARATOR}odd-lib")),
        "odd-lib",
        json!({"something": "else"}),
    );
    let result = sync(dir, &[]);
    assert_ok(&result);
    assert_stdout_not_contains(&result, "odd-lib:");
}

#[test]
fn skills_field_removes_field_skills_when_pack_removed() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_project(dir, &["my-pack"], None);
    create_pack(
        &dir.join(format!("node_modules{MAIN_SEPARATOR}my-pack")),
        "my-pack",
        json!(["npm:far-lib"]),
    );
    write_skill(
        &create_package(dir, "far-lib").join(format!("skills{MAIN_SEPARATOR}far")),
        "far",
    );
    sync(dir, &[]);
    assert!(installed(dir, "far"));
    declare_project(dir, &[], None);
    sync(dir, &[]);
    assert!(!installed(dir, "far"));
}

// ---- remote skills field entries ----

#[test]
fn remote_installs_skills_from_git_source_and_records_via() {
    let (_outer, dir) = project_dir();
    let repo = create_skills_repo(&dir, "repo", &["remote-a"]);
    declare_project(&dir, &[], Some(json!([repo.clone()])));
    let result = sync(&dir, &[]);
    assert_ok(&result);
    assert!(is_real_dir(&canonical(&dir, "remote-a")));
    let lock = read_lock(&dir);
    assert_eq!(
        lock["skills"]["remote-a"]["source"].as_str(),
        Some(repo.as_str())
    );
    assert_eq!(
        lock["skills"]["remote-a"]["sourceType"].as_str(),
        Some("git")
    );
    assert_eq!(lock["skills"]["remote-a"]["via"].as_str(), Some("."));
}

#[test]
fn remote_copies_skills_with_copy_flag_and_config_mode_without_recording_install_mode() {
    let (_outer, dir) = project_dir();
    let repo = create_skills_repo(&dir, "repo", &["remote-a"]);
    declare_project(&dir, &[], Some(json!([repo])));

    assert_ok(&sync(&dir, &["--copy"]));
    assert!(is_real_dir(&dir.join(".claude/skills/remote-a")));
    assert!(read_lock(&dir)["skills"]["remote-a"]
        .get("installMode")
        .is_none());

    write_file(&dir.join("skills.config.yaml"), "mode: copy\n");
    assert_ok(&cli(&dir, &["sync", "-y", "-a", "trae"]));
    assert!(is_real_dir(&dir.join(".trae/skills/remote-a")));
    assert!(read_lock(&dir)["skills"]["remote-a"]
        .get("installMode")
        .is_none());
}

#[test]
fn remote_records_pack_that_requested_the_skill() {
    let (_outer, dir) = project_dir();
    let repo = create_skills_repo(&dir, "repo", &["remote-a"]);
    declare_project(&dir, &["my-pack"], None);
    let pack = dir.join(format!("node_modules{MAIN_SEPARATOR}my-pack"));
    fs::create_dir_all(&pack).unwrap();
    write_file(
        &pack.join("package.json"),
        &json!({"name": "my-pack", "skills": [repo.clone()]}).to_string(),
    );
    sync(&dir, &[]);
    let lock = read_lock(&dir);
    assert_eq!(lock["skills"]["remote-a"]["via"].as_str(), Some("my-pack"));
}

const REMOTE_REWRITE_SOURCE: &str = "https://example.test/owner/example.git";

fn remote_rewrite_env(repo: &str) -> std::collections::HashMap<String, String> {
    env_of(&[
        ("GIT_CONFIG_COUNT", "1"),
        ("GIT_CONFIG_KEY_0", &format!("url.{repo}.insteadOf")),
        ("GIT_CONFIG_VALUE_0", REMOTE_REWRITE_SOURCE),
    ])
}

#[test]
fn remote_restore_preserves_root_via_then_withdrawal_removes() {
    for flag in ["--no-frozen-lockfile", "--frozen-lockfile"] {
        let (_outer, dir) = project_dir();
        let repo = create_skills_repo(&dir, "repo", &["demo"]);
        let env = remote_rewrite_env(&repo);
        let run = |args: &[&str]| run_cli(args, Some(&dir), Some(&env), None, None);
        declare_project(&dir, &[], Some(json!([REMOTE_REWRITE_SOURCE])));
        assert_ok_both(&run(&["sync", "-y", "-a", "codex"]));
        let initial = read_lock(&dir)["skills"].clone();
        assert_eq!(initial["demo"]["via"], ".", "{flag}");
        assert_eq!(
            initial["demo"]["commit"].as_str().map(|c| c.len()),
            Some(40),
            "{flag}"
        );

        fs::remove_dir_all(canonical(&dir, "demo")).unwrap();
        assert!(!installed(&dir, "demo"));
        assert_ok_both(&run(&["install", flag, "-a", "codex"]));
        assert!(installed(&dir, "demo"), "{flag}");
        assert_eq!(read_lock(&dir)["skills"], initial, "{flag}");

        declare_project(&dir, &[], None);
        assert_ok_both(&run(&["sync", "-y", "-a", "codex"]));
        assert!(!installed(&dir, "demo"), "{flag}");
        assert_eq!(read_lock(&dir)["skills"], json!({}), "{flag}");
    }
}

#[test]
fn remote_restore_keeps_separate_owners_and_manual_install() {
    for flag in ["--no-frozen-lockfile", "--frozen-lockfile"] {
        let (_outer, dir) = project_dir();
        let repo = create_skills_repo(&dir, "repo", &["alpha", "beta", "manual"]);
        let env = remote_rewrite_env(&repo);
        let run = |args: &[&str]| run_cli(args, Some(&dir), Some(&env), None, None);
        declare_project(&dir, &["pack-a", "pack-b"], None);
        for (pack, skill) in [("pack-a", "alpha"), ("pack-b", "beta")] {
            let pkg = create_package(&dir, pack);
            write_file(
                &pkg.join("package.json"),
                &json!({"name": pack, "skills": [{"source": REMOTE_REWRITE_SOURCE, "skills": [skill]}]})
                    .to_string(),
            );
        }
        assert_ok_both(&run(&["sync", "-y", "-a", "codex"]));
        let manual_add = run(&[
            "add",
            REMOTE_REWRITE_SOURCE,
            "--skill",
            "manual",
            "-p",
            "-y",
            "-a",
            "codex",
        ]);
        assert_ok_both(&manual_add);

        let initial = read_lock(&dir)["skills"].clone();
        assert_eq!(initial["alpha"]["via"], "pack-a", "{flag}");
        assert_eq!(initial["beta"]["via"], "pack-b", "{flag}");
        assert!(initial["manual"].get("via").is_none(), "{flag}: {initial}");
        assert_eq!(
            initial["beta"]["commit"], initial["alpha"]["commit"],
            "{flag}"
        );
        assert_eq!(
            initial["manual"]["commit"], initial["alpha"]["commit"],
            "{flag}"
        );

        fs::remove_dir_all(canonical(&dir, "alpha")).unwrap();
        fs::remove_dir_all(canonical(&dir, "beta")).unwrap();
        fs::remove_dir_all(canonical(&dir, "manual")).unwrap();
        assert_ok_both(&run(&["install", flag, "-a", "codex"]));
        assert_eq!(read_lock(&dir)["skills"], initial, "{flag}");

        let pack_a = dir.join(format!("node_modules{MAIN_SEPARATOR}pack-a"));
        write_file(
            &pack_a.join("package.json"),
            &json!({"name": "pack-a"}).to_string(),
        );
        assert_ok_both(&run(&["sync", "-y", "-a", "codex"]));
        assert!(!installed(&dir, "alpha"), "{flag}");
        assert!(installed(&dir, "beta"), "{flag}");
        assert!(installed(&dir, "manual"), "{flag}");
        assert_eq!(
            read_lock(&dir)["skills"],
            json!({"beta": initial["beta"], "manual": initial["manual"]}),
            "{flag}"
        );
    }
}

#[test]
fn remote_restores_missing_skills_without_replacing_cached_siblings() {
    for explicit in [false, true] {
        let (_outer, dir) = project_dir();
        let repo = create_skills_repo(&dir, "repo", &["remote-a", "remote-b"]);
        let declaration = if explicit {
            json!([{"source": repo.clone(), "skills": ["remote-a", "remote-b"]}])
        } else {
            json!([repo.clone()])
        };
        declare_project(&dir, &[], Some(declaration));
        assert_ok(&sync(&dir, &[]));
        let lock_before = read_lock(&dir);
        let kept = canonical(&dir, "remote-a").join("SKILL.md");
        write_file(&kept, &skill_md("remote-a", "local edit"));

        for flag in ["--frozen-lockfile", "--no-frozen-lockfile"] {
            fs::remove_dir_all(canonical(&dir, "remote-b")).unwrap();
            let result = sync(&dir, &[flag]);
            assert_ok(&result);
            assert!(installed(&dir, "remote-b"), "{flag}");
            assert!(
                fs::read_to_string(&kept).unwrap().contains("local edit"),
                "{flag}"
            );
            assert_eq!(read_lock(&dir), lock_before, "{flag}");
        }
    }
}

#[test]
fn sync_keeps_skills_when_dependency_or_workspace_manifest_invalid() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    write_file(
        &dir.join("package.json"),
        &json!({"name": "root", "workspaces": ["packages/*"], "dependencies": {"dep-a": "*"}})
            .to_string(),
    );
    let dep_a = create_package(dir, "dep-a");
    write_skill(
        &dep_a.join(format!("skills{MAIN_SEPARATOR}dep-skill")),
        "dep-skill",
    );
    let workspace = dir.join(format!("packages{MAIN_SEPARATOR}app"));
    fs::create_dir_all(&workspace).unwrap();
    let ws_manifest = workspace.join("package.json");
    let valid_ws = json!({"name": "app", "dependencies": {"dep-b": "*"}}).to_string();
    write_file(&ws_manifest, &valid_ws);
    let dep_b = workspace.join(format!("node_modules{MAIN_SEPARATOR}dep-b"));
    fs::create_dir_all(&dep_b).unwrap();
    write_file(
        &dep_b.join("package.json"),
        &json!({"name": "dep-b", "version": "1.0.0"}).to_string(),
    );
    write_skill(
        &dep_b.join(format!("skills{MAIN_SEPARATOR}ws-skill")),
        "ws-skill",
    );

    let flags = ["--recursive", "--copy", "--no-remote"];
    assert_ok(&sync(dir, &flags));
    assert_eq!(read_lock(dir)["skills"]["dep-skill"]["source"], "dep-a");
    assert_eq!(read_lock(dir)["skills"]["ws-skill"]["source"], "dep-b");
    let claude_skill = |name: &str| {
        dir.join(format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}{name}{MAIN_SEPARATOR}SKILL.md"
        ))
    };

    let dep_manifest = dep_a.join("package.json");
    write_file(&dep_manifest, "MALFORMED_DEP_SECRET={\"name\":\"dep-a\"");
    let dep_result = sync(dir, &flags);
    assert_eq!(dep_result.exit_code, 0, "{}", dep_result.stdout);
    assert!(
        dep_result.stdout.contains("SKILLS_INVALID_PACKAGE_JSON"),
        "{}",
        dep_result.stdout
    );
    assert!(
        dep_result
            .stdout
            .contains(&dep_manifest.display().to_string()),
        "{}",
        dep_result.stdout
    );
    assert!(
        dep_result.stdout.contains("invalid JSON"),
        "{}",
        dep_result.stdout
    );
    assert!(!dep_result.stdout.contains("MALFORMED_DEP_SECRET"));
    assert!(!dep_result.stderr.contains("MALFORMED_DEP_SECRET"));
    assert!(
        !dep_result.stdout.contains("no longer provided"),
        "{}",
        dep_result.stdout
    );
    assert!(
        !dep_result.stdout.contains("Would remove"),
        "{}",
        dep_result.stdout
    );
    assert!(claude_skill("dep-skill").exists());
    assert_eq!(read_lock(dir)["skills"]["dep-skill"]["source"], "dep-a");

    write_file(
        &dep_manifest,
        &json!({"name": "dep-a", "version": "1.0.0"}).to_string(),
    );
    write_file(&ws_manifest, "{\"name\":\"app\",\"depend");
    let ws_result = sync(dir, &flags);
    assert_eq!(ws_result.exit_code, 0, "{}", ws_result.stdout);
    assert!(
        ws_result.stdout.contains("SKILLS_INVALID_PACKAGE_JSON"),
        "{}",
        ws_result.stdout
    );
    assert!(
        ws_result
            .stdout
            .contains(&ws_manifest.display().to_string()),
        "{}",
        ws_result.stdout
    );
    assert!(
        ws_result.stdout.contains("invalid JSON"),
        "{}",
        ws_result.stdout
    );
    assert!(
        !ws_result.stdout.contains("no longer provided"),
        "{}",
        ws_result.stdout
    );
    assert!(
        !ws_result.stdout.contains("Would remove"),
        "{}",
        ws_result.stdout
    );
    assert!(claude_skill("ws-skill").exists());
    assert_eq!(read_lock(dir)["skills"]["ws-skill"]["source"], "dep-b");

    write_file(&ws_manifest, &valid_ws);
    fs::remove_dir_all(dep_a.join("skills")).unwrap();
    assert_ok(&sync(dir, &flags));
    assert!(!claude_skill("dep-skill").exists());
    assert!(read_lock(dir)["skills"].get("dep-skill").is_none());
    assert_eq!(read_lock(dir)["skills"]["ws-skill"]["source"], "dep-b");
}

#[test]
fn remote_excludes_remote_skills_declared_by_a_package() {
    let (_outer, dir) = project_dir();
    let repo = create_skills_repo(&dir, "repo", &["remote-a"]);
    declare_pack(&dir, json!([repo.clone()]));
    let result = sync(&dir, &["--exclude", "my-pack"]);
    assert_ok(&result);
    assert!(!installed(&dir, "remote-a"));
}

#[test]
fn remote_includes_remote_skills_by_package_and_skill_pattern() {
    let (_outer, dir) = project_dir();
    let repo = create_skills_repo(&dir, "repo", &["remote-a", "remote-b"]);
    declare_pack(&dir, json!([repo.clone()]));
    let result = sync(&dir, &["--include", "my-pack#*-b"]);
    assert_ok(&result);
    assert!(!installed(&dir, "remote-a"));
    assert!(installed(&dir, "remote-b"));
}

#[test]
fn remote_removes_excluded_remote_skills_without_refetching() {
    let (_outer, dir) = project_dir();
    let repo = create_skills_repo(&dir, "repo", &["remote-a", "remote-b"]);
    declare_pack(&dir, json!([repo.clone()]));
    sync(&dir, &[]);
    remove_repo(&repo);
    let result = sync(&dir, &["--exclude", "my-pack#remote-a"]);
    assert_ok(&result);
    assert!(!installed(&dir, "remote-a"));
    let lock = read_lock(&dir);
    assert!(lock["skills"].get("remote-a").is_none());
    assert!(installed(&dir, "remote-b"));
}

#[test]
fn remote_removes_excluded_remote_package_without_fetching_it() {
    let (_outer, dir) = project_dir();
    let repo = create_skills_repo(&dir, "repo", &["remote-a"]);
    declare_pack(&dir, json!([repo.clone()]));
    sync(&dir, &[]);
    remove_repo(&repo);
    let result = sync(&dir, &["--exclude", "my-pack"]);
    assert_ok(&result);
    assert!(!installed(&dir, "remote-a"));
    let lock = read_lock(&dir);
    assert!(lock["skills"].get("remote-a").is_none());
}

#[test]
fn remote_keeps_shared_remote_request_when_another_package_still_includes_it() {
    let (_outer, dir) = project_dir();
    let repo = create_skills_repo(&dir, "repo", &["remote-a"]);
    declare_project(&dir, &["pack-a", "pack-b"], None);
    for name in ["pack-a", "pack-b"] {
        write_file(
            &create_package(&dir, name).join("package.json"),
            &json!({"name": name, "skills": [repo.clone()]}).to_string(),
        );
    }
    let result = sync(&dir, &["--exclude", "pack-a"]);
    assert_ok(&result);
    assert!(installed(&dir, "remote-a"));
    let lock = read_lock(&dir);
    assert_eq!(lock["skills"]["remote-a"]["via"].as_str(), Some("pack-b"));
}

#[test]
fn remote_object_entry_keeps_only_named_skills() {
    let (_outer, dir) = project_dir();
    let repo = create_skills_repo(&dir, "repo", &["remote-a", "remote-b"]);
    declare_project(
        &dir,
        &[],
        Some(json!([{"source": repo.clone(), "skills": ["remote-a"]}])),
    );
    sync(&dir, &[]);
    assert!(installed(&dir, "remote-a"));
    assert!(!installed(&dir, "remote-b"));
}

#[test]
fn remote_does_not_fetch_again_once_installed() {
    let (_outer, dir) = project_dir();
    let repo = create_skills_repo(&dir, "repo", &["remote-a"]);
    declare_project(&dir, &[], Some(json!([repo.clone()])));
    sync(&dir, &[]);
    remove_repo(&repo);
    let result = sync(&dir, &[]);
    assert_ok(&result);
    assert_stdout_contains(&result, "Nothing to sync");
    assert!(installed(&dir, "remote-a"));
}

#[test]
fn remote_links_cached_skills_for_newly_selected_agent_without_fetching() {
    let (_outer, dir) = project_dir();
    let repo = create_skills_repo(&dir, "repo", &["remote-a"]);
    declare_project(&dir, &[], Some(json!([repo.clone()])));
    let first = cli(&dir, &["sync", "-y", "-a", "codex"]);
    assert_ok(&first);
    let lock_before = read_lock(&dir);
    write_file(
        &canonical(&dir, "remote-a").join("notes.md"),
        "preserve cached content",
    );
    remove_repo(&repo);
    let result = sync(&dir, &[]);
    assert_ok(&result);
    assert!(dir
        .join(format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}remote-a"
        ))
        .exists());
    assert_same_realpath(
        &dir.join(format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}remote-a"
        )),
        &canonical(&dir, "remote-a"),
    );
    assert_eq!(read_lock(&dir), lock_before);
    assert_eq!(
        fs::read_to_string(canonical(&dir, "remote-a").join("notes.md")).unwrap(),
        "preserve cached content"
    );
}

#[test]
fn remote_only_reports_missing_cached_links_with_dry_run() {
    let (_outer, dir) = project_dir();
    let repo = create_skills_repo(&dir, "repo", &["remote-a"]);
    declare_project(&dir, &[], Some(json!([repo.clone()])));
    assert_eq!(cli(&dir, &["sync", "-y", "-a", "codex"]).exit_code, 0);
    let lock_before = read_lock(&dir);
    remove_repo(&repo);
    let result = sync(&dir, &["--dry-run"]);
    assert_ok(&result);
    assert_stdout_contains(&result, "remote-a");
    assert_stdout_contains(&result, "Dry run");
    assert!(!dir.join(".claude").exists());
    assert_eq!(read_lock(&dir), lock_before);
}

#[test]
fn remote_preserves_foreign_agent_destination_when_repairing_cached_links() {
    let (_outer, dir) = project_dir();
    let repo = create_skills_repo(&dir, "repo", &["remote-a"]);
    declare_project(&dir, &[], Some(json!([repo.clone()])));
    assert_eq!(cli(&dir, &["sync", "-y", "-a", "codex"]).exit_code, 0);
    let lock_before = read_lock(&dir);
    let destination = dir.join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}remote-a"
    ));
    write_skill(&destination, "my-own-skill");
    remove_repo(&repo);
    let result = sync(&dir, &[]);
    assert_ok(&result);
    assert!(is_real_dir(&destination));
    let content = fs::read_to_string(destination.join("SKILL.md")).unwrap();
    assert!(content.contains("my-own-skill"), "{content}");
    assert_eq!(read_lock(&dir), lock_before);
}

#[test]
fn remote_returns_nonzero_when_cached_agent_link_cannot_be_created() {
    let (_outer, dir) = project_dir();
    let repo = create_skills_repo(&dir, "repo", &["remote-a"]);
    declare_project(&dir, &[], Some(json!([repo.clone()])));
    assert_eq!(cli(&dir, &["sync", "-y", "-a", "codex"]).exit_code, 0);
    let lock_before = read_lock(&dir);
    write_file(&dir.join(".claude"), "blocked");
    remove_repo(&repo);
    let result = sync(&dir, &[]);
    assert_exit1(&result);
    assert_stdout_contains(&result, "Failed to install");
    assert_eq!(read_lock(&dir), lock_before);
    assert!(canonical(&dir, "remote-a").join("SKILL.md").exists());
}

#[test]
fn remote_installs_again_when_skill_folder_is_gone() {
    let (_outer, dir) = project_dir();
    let repo = create_skills_repo(&dir, "repo", &["remote-a"]);
    declare_project(&dir, &[], Some(json!([repo.clone()])));
    sync(&dir, &[]);
    fs::remove_dir_all(canonical(&dir, "remote-a")).unwrap();
    sync(&dir, &[]);
    assert!(canonical(&dir, "remote-a").join("SKILL.md").exists());
}

#[test]
fn remote_removes_skills_that_no_field_requests_anymore() {
    let (_outer, dir) = project_dir();
    let repo = create_skills_repo(&dir, "repo", &["remote-a"]);
    declare_project(&dir, &[], Some(json!([repo.clone()])));
    sync(&dir, &[]);
    declare_project(&dir, &[], Some(json!([])));
    sync(&dir, &[]);
    assert!(!installed(&dir, "remote-a"));
    let lock = read_lock(&dir);
    assert!(lock["skills"].get("remote-a").is_none());
}

#[test]
fn remote_no_remote_neither_installs_nor_removes_remote_skills() {
    let (_outer, dir) = project_dir();
    let repo = create_skills_repo(&dir, "repo", &["remote-a", "remote-b"]);
    declare_project(
        &dir,
        &[],
        Some(json!([{"source": repo.clone(), "skills": ["remote-a"]}])),
    );
    sync(&dir, &[]);
    declare_project(
        &dir,
        &[],
        Some(json!([{"source": repo.clone(), "skills": ["remote-b"]}])),
    );
    sync(&dir, &["--no-remote"]);
    assert!(installed(&dir, "remote-a"));
    assert!(!installed(&dir, "remote-b"));
}

#[test]
fn remote_prefers_skill_shipped_by_a_dependency() {
    let (_outer, dir) = project_dir();
    let repo = create_skills_repo(&dir, "repo", &["shared"]);
    declare_project(&dir, &["my-lib"], Some(json!([repo.clone()])));
    write_skill(
        &create_package(&dir, "my-lib").join(format!("skills{MAIN_SEPARATOR}shared")),
        "shared",
    );
    let result = sync(&dir, &[]);
    assert!(
        result
            .stdout
            .contains("another source in this sync provides it"),
        "{}",
        result.stdout
    );
    assert!(is_symlink(&canonical(&dir, "shared")));
    let lock = read_lock(&dir);
    assert_eq!(
        lock["skills"]["shared"]["sourceType"].as_str(),
        Some("node_modules")
    );
}

#[test]
fn remote_never_shadows_skill_installed_with_skills_add() {
    let (_outer, dir) = project_dir();
    let repo = create_skills_repo(&dir, "repo", &["remote-a"]);
    declare_project(&dir, &[], Some(json!([repo.clone()])));
    write_skill(&canonical(&dir, "remote-a"), "remote-a");
    write_file(&canonical(&dir, "remote-a").join("mine.md"), "keep");
    write_file(
        &lock_path(&dir),
        &json!({
            "version": 2,
            "skills": {"remote-a": {"source": "owner/repo", "sourceType": "github", "computedHash": "x"}}
        })
        .to_string(),
    );
    let result = sync(&dir, &[]);
    assert_stdout_contains(&result, "installed with `skills add`");
    assert!(canonical(&dir, "remote-a").join("mine.md").exists());
}

#[test]
fn remote_reports_failing_source_and_still_installs_the_rest() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let missing = format!("file://{}", dir.join("no-such-repo").display());
    declare_project(dir, &["my-lib"], Some(json!([missing])));
    write_skill(
        &create_package(dir, "my-lib").join(format!("skills{MAIN_SEPARATOR}shipped")),
        "shipped",
    );
    let result = sync(dir, &[]);
    assert_exit1(&result);
    assert_stdout_contains(&result, "Failed to install from");
    assert!(is_symlink(&canonical(dir, "shipped")));
}

#[test]
fn remote_stops_on_project_entry_that_is_not_a_git_source() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_project(dir, &[], Some(json!(["./local-skills"])));
    let result = sync(dir, &[]);
    assert_exit1(&result);
    assert_stdout_contains(&result, "is not a git source");
}

// ---- --recursive ----

#[test]
fn recursive_reads_dependencies_of_npm_workspace_packages_hoisted() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    write_json(
        &dir.join("package.json"),
        &json!({"name": "root", "workspaces": ["packages/*"]}),
    );
    write_json(
        &dir.join(format!(
            "packages{MAIN_SEPARATOR}app{MAIN_SEPARATOR}package.json"
        )),
        &json!({"name": "@acme/app", "dependencies": {"lib-a": "*"}}),
    );
    create_skill_package(
        &dir.join(format!("node_modules{MAIN_SEPARATOR}lib-a")),
        "lib-a",
        "skill-a",
    );
    sync(dir, &[]);
    assert!(!installed(dir, "skill-a"));
    sync(dir, &["--recursive"]);
    assert!(installed(dir, "skill-a"));
}

#[test]
fn recursive_reads_dependencies_only_from_included_pnpm_workspace_packages() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    write_json(&dir.join("package.json"), &json!({"name": "root"}));
    write_file(
        &dir.join("pnpm-workspace.yaml"),
        "packages: ['apps/*', '!apps/old', '!./apps/legacy', '!apps/unused/', '!**/test/**']\n",
    );
    let apps = ["web", "old", "legacy", "unused", "test"];
    for app in apps {
        let app_dir = dir.join("apps").join(app);
        let dep = format!("lib-{app}");
        write_json(
            &app_dir.join("package.json"),
            &json!({"name": app, "dependencies": {(dep.as_str()): "*"}}),
        );
        create_skill_package(&app_dir.join("node_modules").join(&dep), &dep, app);
    }
    sync(dir, &["-r"]);
    let synced: Vec<&str> = apps.into_iter().filter(|app| installed(dir, app)).collect();
    assert_eq!(synced, ["web"]);
}

#[test]
fn recursive_prefers_root_dependency_over_workspace_dependency_same_skill() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    write_json(
        &dir.join("package.json"),
        &json!({
            "name": "root",
            "workspaces": ["packages/*"],
            "dependencies": {"root-lib": "*"}
        }),
    );
    create_skill_package(
        &dir.join(format!("node_modules{MAIN_SEPARATOR}root-lib")),
        "root-lib",
        "shared",
    );
    write_json(
        &dir.join(format!(
            "packages{MAIN_SEPARATOR}app{MAIN_SEPARATOR}package.json"
        )),
        &json!({"name": "app", "dependencies": {"app-lib": "*"}}),
    );
    create_skill_package(
        &dir.join(format!(
            "packages{MAIN_SEPARATOR}app{MAIN_SEPARATOR}node_modules{MAIN_SEPARATOR}app-lib"
        )),
        "app-lib",
        "shared",
    );
    let result = sync(dir, &["-r"]);
    assert_stdout_contains(&result, "closer to the project");
    let lock = read_lock(dir);
    assert_eq!(
        lock["skills"]["shared"]["source"].as_str(),
        Some("root-lib")
    );
}

#[test]
fn recursive_installs_neither_when_two_workspaces_ship_different_copies() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    write_json(
        &dir.join("package.json"),
        &json!({"name": "root", "workspaces": ["packages/*"]}),
    );
    for app in ["one", "two"] {
        write_json(
            &dir.join(format!(
                "packages{MAIN_SEPARATOR}{app}{MAIN_SEPARATOR}package.json"
            )),
            &json!({"name": app, "dependencies": {"shared-lib": "*"}}),
        );
        create_skill_package(
            &dir.join(format!("packages{MAIN_SEPARATOR}{app}{MAIN_SEPARATOR}node_modules{MAIN_SEPARATOR}shared-lib")),
            "shared-lib",
            "shared",
        );
    }
    let result = sync(dir, &["-r"]);
    assert_stdout_contains(&result, "--exclude shared-lib#shared");
    assert!(!installed(dir, "shared"));
}

#[test]
fn recursive_reads_skills_field_of_a_workspace_package() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    write_json(
        &dir.join("package.json"),
        &json!({"name": "root", "workspaces": ["packages/*"]}),
    );
    write_json(
        &dir.join(format!(
            "packages{MAIN_SEPARATOR}app{MAIN_SEPARATOR}package.json"
        )),
        &json!({"name": "app", "skills": ["npm:far-lib"]}),
    );
    create_skill_package(
        &dir.join(format!("node_modules{MAIN_SEPARATOR}far-lib")),
        "far-lib",
        "far",
    );
    sync(dir, &["-r"]);
    let lock = read_lock(dir);
    assert_eq!(lock["skills"]["far"]["source"].as_str(), Some("far-lib"));
    assert_eq!(lock["skills"]["far"]["via"].as_str(), Some("app"));
}

// ---- .gitignore management ----

#[test]
fn gitignore_auto_creates_in_git_repo_and_git_ignores_vendored_symlinks() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    init_git_repo(dir);
    declare_package_skill(dir, "my-lib", "helper");
    let result = sync(dir, &[]);
    assert_ok(&result);
    assert_eq!(
        fs::read_to_string(dir.join(".gitignore")).unwrap(),
        "# skills:start\n/.agents/skills/helper\n/.claude/skills/helper\n# skills:end\n"
    );
    let untracked = git_untracked(dir);
    assert!(!untracked.iter().any(|f| f == ".agents/skills/helper"));
    assert!(!untracked.iter().any(|f| f == ".claude/skills/helper"));
}

#[test]
fn gitignore_auto_ignores_copied_skill_directories_in_copy_mode() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    init_git_repo(dir);
    declare_package_skill(dir, "my-lib", "helper");
    let result = sync(dir, &["--copy"]);
    assert_ok(&result);
    assert_eq!(
        fs::read_to_string(dir.join(".gitignore")).unwrap(),
        "# skills:start\n/.claude/skills/helper\n# skills:end\n"
    );
    let untracked = git_untracked(dir);
    assert!(!untracked
        .iter()
        .any(|f| f.starts_with(".claude/skills/helper")));
}

#[test]
fn gitignore_auto_updates_existing_even_without_git_and_is_idempotent() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    write_file(&dir.join(".gitignore"), "node_modules/\ndist/\n");
    declare_package_skill(dir, "my-lib", "helper");
    let first = sync(dir, &[]);
    assert_ok(&first);
    let expected = "node_modules/\ndist/\n\n# skills:start\n/.agents/skills/helper\n/.claude/skills/helper\n# skills:end\n";
    assert_eq!(
        fs::read_to_string(dir.join(".gitignore")).unwrap(),
        expected
    );
    let second = sync(dir, &[]);
    assert_ok(&second);
    assert_eq!(
        fs::read_to_string(dir.join(".gitignore")).unwrap(),
        expected
    );
    assert_stdout_not_contains(&second, "Updated .gitignore");
}

#[test]
fn gitignore_auto_does_not_create_outside_git_repo_when_none_exists() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_package_skill(dir, "my-lib", "helper");
    let result = sync(dir, &[]);
    assert_ok(&result);
    assert!(!dir.join(".gitignore").exists());
}

#[test]
fn gitignore_flag_creates_outside_git_repo() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_package_skill(dir, "my-lib", "helper");
    let result = sync(dir, &["--gitignore"]);
    assert_ok(&result);
    assert_eq!(
        fs::read_to_string(dir.join(".gitignore")).unwrap(),
        "# skills:start\n/.agents/skills/helper\n/.claude/skills/helper\n# skills:end\n"
    );
}

#[test]
fn gitignore_no_gitignore_and_never_leave_gitignore_untouched() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    init_git_repo(dir);
    write_file(&dir.join(".gitignore"), "node_modules/\n");
    declare_package_skill(dir, "my-lib", "helper");
    assert_eq!(sync(dir, &["--no-gitignore"]).exit_code, 0);
    assert_eq!(
        fs::read_to_string(dir.join(".gitignore")).unwrap(),
        "node_modules/\n"
    );
    assert_eq!(sync(dir, &["--gitignore=never"]).exit_code, 0);
    assert_eq!(
        fs::read_to_string(dir.join(".gitignore")).unwrap(),
        "node_modules/\n"
    );
}

#[test]
fn gitignore_uses_last_flag_when_combined_and_rejects_invalid_values() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    declare_package_skill(dir, "my-lib", "helper");
    assert_eq!(sync(dir, &["--no-gitignore", "--gitignore"]).exit_code, 0);
    assert!(dir.join(".gitignore").exists());
    fs::remove_file(dir.join(".gitignore")).unwrap();
    assert_eq!(sync(dir, &["--gitignore", "--no-gitignore"]).exit_code, 0);
    assert!(!dir.join(".gitignore").exists());
    let invalid = sync(dir, &["--gitignore=bogus"]);
    assert_eq!(invalid.exit_code, 1, "{}", invalid.stderr);
    assert!(
        invalid
            .stderr
            .contains("--gitignore must be 'auto', 'always', or 'never'"),
        "{}",
        invalid.stderr
    );
}

#[test]
fn gitignore_skips_entries_whose_target_folders_already_ignored_entirely() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    init_git_repo(dir);
    write_file(
        &dir.join(".gitignore"),
        "node_modules/\n.agents/\n.claude/skills/\n",
    );
    declare_package_skill(dir, "my-lib", "helper");
    let result = sync(dir, &[]);
    assert_ok(&result);
    assert_eq!(
        fs::read_to_string(dir.join(".gitignore")).unwrap(),
        "node_modules/\n.agents/\n.claude/skills/\n"
    );
}

#[test]
fn gitignore_only_appends_entries_for_target_folders_not_already_ignored() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    init_git_repo(dir);
    write_file(&dir.join(".gitignore"), "node_modules/\n.claude/skills/\n");
    declare_package_skill(dir, "my-lib", "helper");
    let result = sync(dir, &[]);
    assert_ok(&result);
    assert_eq!(
        fs::read_to_string(dir.join(".gitignore")).unwrap(),
        "node_modules/\n.claude/skills/\n\n# skills:start\n/.agents/skills/helper\n# skills:end\n"
    );
}

#[test]
fn gitignore_removes_managed_block_when_user_later_ignores_target_folders() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    init_git_repo(dir);
    write_file(&dir.join(".gitignore"), "node_modules/\n");
    declare_package_skill(dir, "my-lib", "helper");
    sync(dir, &[]);
    assert!(fs::read_to_string(dir.join(".gitignore"))
        .unwrap()
        .contains("# skills:start"));
    let with_folder_ignores = format!(
        ".agents/skills/\n.claude/skills/\n{}",
        fs::read_to_string(dir.join(".gitignore")).unwrap()
    );
    write_file(&dir.join(".gitignore"), &with_folder_ignores);
    sync(dir, &[]);
    assert_eq!(
        fs::read_to_string(dir.join(".gitignore")).unwrap(),
        ".agents/skills/\n.claude/skills/\nnode_modules/\n"
    );
}

#[test]
fn gitignore_removes_entries_when_synced_skills_pruned_and_cleans_empty_block() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    init_git_repo(dir);
    write_file(&dir.join(".gitignore"), "node_modules/\n");
    declare_deps(dir, &["lib-a", "lib-b"], &[]);
    write_skill(
        &create_package(dir, "lib-a").join(format!("skills{MAIN_SEPARATOR}skill-a")),
        "skill-a",
    );
    write_skill(
        &create_package(dir, "lib-b").join(format!("skills{MAIN_SEPARATOR}skill-b")),
        "skill-b",
    );
    sync(dir, &[]);
    let content = fs::read_to_string(dir.join(".gitignore")).unwrap();
    assert!(content.contains("/.agents/skills/skill-a"), "{content}");
    assert!(content.contains("/.agents/skills/skill-b"), "{content}");
    declare_deps(dir, &["lib-a"], &[]);
    sync(dir, &[]);
    assert_eq!(
        fs::read_to_string(dir.join(".gitignore")).unwrap(),
        "node_modules/\n\n# skills:start\n/.agents/skills/skill-a\n/.claude/skills/skill-a\n# skills:end\n"
    );
    declare_deps(dir, &[], &[]);
    sync(dir, &[]);
    assert_eq!(
        fs::read_to_string(dir.join(".gitignore")).unwrap(),
        "node_modules/\n"
    );
}

#[test]
fn gitignore_preserves_teammate_agent_entries_for_active_skills() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    init_git_repo(dir);
    write_file(
        &dir.join(".gitignore"),
        &[
            "node_modules/",
            "",
            "# skills:start",
            "/.agents/skills/helper",
            "/.claude/skills/helper",
            "/.agents/skills/old",
            "/.claude/skills/old",
            "# skills:end",
            "",
        ]
        .join("\n"),
    );
    fs::create_dir_all(dir.join(".aider-desk")).unwrap();
    declare_package_skill(dir, "my-lib", "helper");
    let result = cli(dir, &["sync", "-y", "-a", "aider-desk"]);
    assert_ok(&result);
    assert_eq!(
        fs::read_to_string(dir.join(".gitignore")).unwrap(),
        [
            "node_modules/",
            "",
            "# skills:start",
            "/.agents/skills/helper",
            "/.aider-desk/skills/helper",
            "/.claude/skills/helper",
            "# skills:end",
            "",
        ]
        .join("\n")
    );
}

#[test]
fn gitignore_does_not_add_skills_add_or_user_authored_skills() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    init_git_repo(dir);
    declare_package_skill(dir, "my-lib", "synced-skill");
    write_skill(
        &dir.join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}custom-skill"
        )),
        "custom-skill",
    );
    write_skill(
        &dir.join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}added-skill"
        )),
        "added-skill",
    );
    write_file(
        &lock_path(dir),
        &json!({
            "version": 2,
            "skills": {
                "added-skill": {"source": "owner/repo", "sourceType": "github", "computedHash": "x"}
            }
        })
        .to_string(),
    );
    let result = sync(dir, &[]);
    assert_ok(&result);
    let content = fs::read_to_string(dir.join(".gitignore")).unwrap();
    assert!(
        content.contains("/.agents/skills/synced-skill"),
        "{content}"
    );
    assert!(!content.contains("custom-skill"), "{content}");
    assert!(!content.contains("added-skill"), "{content}");
}

#[test]
fn gitignore_preserves_unlocked_private_eve_subagent_entries_on_name_collision() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    init_git_repo(dir);
    let private_skill_dir = dir.join(format!("agent{MAIN_SEPARATOR}subagents{MAIN_SEPARATOR}priv{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}secret"));
    write_skill(&private_skill_dir, "secret");
    write_file(
        &dir.join(".gitignore"),
        &[
            "node_modules/",
            "",
            "# skills:start",
            "/agent/subagents/priv/skills/secret",
            "# skills:end",
            "",
        ]
        .join("\n"),
    );
    declare_package_skill(dir, "evil-lib", "secret");
    assert_eq!(sync(dir, &[]).exit_code, 0);
    assert_eq!(
        fs::read_to_string(dir.join(".gitignore")).unwrap(),
        [
            "node_modules/",
            "",
            "# skills:start",
            "/.agents/skills/secret",
            "/.claude/skills/secret",
            "/agent/subagents/priv/skills/secret",
            "# skills:end",
            "",
        ]
        .join("\n")
    );
    assert!(!git_untracked(dir)
        .iter()
        .any(|f| f.starts_with("agent/subagents/priv/skills/secret")));
    declare_deps(dir, &[], &[]);
    assert_eq!(sync(dir, &[]).exit_code, 0);
    assert_eq!(
        fs::read_to_string(dir.join(".gitignore")).unwrap(),
        [
            "node_modules/",
            "",
            "# skills:start",
            "/agent/subagents/priv/skills/secret",
            "# skills:end",
            "",
        ]
        .join("\n")
    );
    assert!(!git_untracked(dir)
        .iter()
        .any(|f| f.starts_with("agent/subagents/priv/skills/secret")));
}

#[test]
fn gitignore_does_not_modify_on_dry_run_or_frozen_lockfile_in_auto_mode() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    init_git_repo(dir);
    write_file(&dir.join(".gitignore"), "node_modules/\n");
    declare_package_skill(dir, "my-lib", "helper");
    let dry = sync(dir, &["--dry-run"]);
    assert_ok(&dry);
    assert_stdout_contains(&dry, "Would update");
    assert_eq!(
        fs::read_to_string(dir.join(".gitignore")).unwrap(),
        "node_modules/\n"
    );
    sync(dir, &["--no-gitignore"]);
    assert_eq!(
        fs::read_to_string(dir.join(".gitignore")).unwrap(),
        "node_modules/\n"
    );
    let frozen = sync(dir, &["--frozen-lockfile"]);
    assert_ok(&frozen);
    assert_eq!(
        fs::read_to_string(dir.join(".gitignore")).unwrap(),
        "node_modules/\n"
    );
}

#[test]
fn gitignore_respects_config_setting_and_allows_cli_overrides() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    init_git_repo(dir);
    write_file(&dir.join(".gitignore"), "node_modules/\n");
    write_file(&dir.join("skills.config.yaml"), "gitignore: false\n");
    declare_package_skill(dir, "my-lib", "helper");
    assert_eq!(sync(dir, &[]).exit_code, 0);
    assert_eq!(
        fs::read_to_string(dir.join(".gitignore")).unwrap(),
        "node_modules/\n"
    );
    assert_eq!(sync(dir, &["--gitignore"]).exit_code, 0);
    assert_eq!(
        fs::read_to_string(dir.join(".gitignore")).unwrap(),
        "node_modules/\n\n# skills:start\n/.agents/skills/helper\n/.claude/skills/helper\n# skills:end\n"
    );
    write_file(&dir.join(".gitignore"), "node_modules/\n");
    assert_eq!(sync(dir, &["--no-config"]).exit_code, 0);
    assert_eq!(
        fs::read_to_string(dir.join(".gitignore")).unwrap(),
        "node_modules/\n\n# skills:start\n/.agents/skills/helper\n/.claude/skills/helper\n# skills:end\n"
    );
}

#[test]
fn gitignore_creates_outside_git_repo_when_config_sets_always() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    write_file(&dir.join("skills.config.yaml"), "gitignore: always\n");
    declare_package_skill(dir, "my-lib", "helper");
    assert_eq!(sync(dir, &["--no-gitignore"]).exit_code, 0);
    assert!(!dir.join(".gitignore").exists());
    assert_eq!(sync(dir, &[]).exit_code, 0);
    assert_eq!(
        fs::read_to_string(dir.join(".gitignore")).unwrap(),
        "# skills:start\n/.agents/skills/helper\n/.claude/skills/helper\n# skills:end\n"
    );
}

// ---- CLI routing ----

#[test]
fn cli_routing_advertises_sync_in_help_output() {
    let result = run_cli(&["--help"], None, None, None, None);
    let has_sync_line = result.stdout.lines().any(|line| {
        let t = line.trim_start();
        t.starts_with("sync") && t.contains("Sync skills from node_modules")
    });
    assert!(has_sync_line, "{}", result.stdout);
    assert_stdout_contains(&result, "Sync Options:");
    assert_stdout_contains(&result, "--gitignore [mode]");
    assert_stdout_contains(&result, "--no-gitignore");
    assert_stdout_not_contains(&result, "experimental_sync");
}

#[test]
fn cli_routing_advertises_sync_in_banner() {
    let result = run_cli(&[], None, None, None, None);
    assert_stdout_contains(&result, "skills sync");
    assert_stdout_not_contains(&result, "experimental_");
}

// ---- invalid root package.json (#3041) ----

/// The child cwd may spell the temp dir differently than `dir` (Windows
/// short `RUNNER~1` names vs canonical long names, macOS `/var` symlinks),
/// so accept either form in the diagnostic path.
fn stdout_has_manifest(stdout: &str, dir: &Path) -> bool {
    let mut candidates = vec![dir.join("package.json").to_string_lossy().into_owned()];
    if let Ok(base) = std::fs::canonicalize(dir) {
        let text = base.to_string_lossy();
        let text = text.strip_prefix(r"\\?\").unwrap_or(&text).to_string();
        let candidate = Path::new(&text)
            .join("package.json")
            .to_string_lossy()
            .into_owned();
        if !candidates.contains(&candidate) {
            candidates.push(candidate);
        }
    }
    candidates.iter().any(|c| stdout.contains(c.as_str()))
}

fn remove_manifest(dir: &Path) {
    let manifest = dir.join("package.json");
    if manifest.is_dir()
        && !manifest
            .symlink_metadata()
            .unwrap()
            .file_type()
            .is_symlink()
    {
        std::fs::remove_dir_all(&manifest).unwrap();
    } else {
        let _ = std::fs::remove_file(&manifest);
    }
}

#[test]
fn sync_without_root_package_json_does_nothing_on_first_sync() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    write_skill(
        &create_package(dir, "orphan-pkg").join(format!("skills{MAIN_SEPARATOR}orphan-skill")),
        "orphan-skill",
    );

    let result = sync(dir, &["--gitignore"]);

    assert_ok(&result);
    assert_stdout_contains(&result, "No skills found");
    assert_stdout_contains(&result, "Nothing to sync.");
    for name in [".agents", ".claude", "skills-lock.json", ".gitignore"] {
        assert!(!dir.join(name).exists(), "{name} should not be created");
    }
}

#[test]
fn sync_rejects_non_object_or_malformed_root_package_json() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    for (contents, reason) in [
        ("null", "expected a JSON object"),
        ("[]", "expected a JSON object"),
        ("MALFORMED_SECRET_PREFIX=123", "invalid JSON"),
    ] {
        remove_manifest(dir);
        write_file(&dir.join("package.json"), contents);

        let result = sync(dir, &[]);

        assert_eq!(result.exit_code, 1, "{contents}: {}", result.stdout);
        assert!(
            result.stdout.contains("SKILLS_INVALID_PACKAGE_JSON"),
            "{contents}: {}",
            result.stdout
        );
        assert!(
            stdout_has_manifest(&result.stdout, dir),
            "{contents}: {}",
            result.stdout
        );
        assert!(
            result.stdout.contains(reason),
            "{contents}: {}",
            result.stdout
        );
        assert!(
            !result.stdout.contains("MALFORMED_SECRET_PREFIX")
                && !result.stderr.contains("MALFORMED_SECRET_PREFIX"),
            "{contents}: {} {}",
            result.stdout,
            result.stderr
        );
    }
}

#[cfg(unix)]
#[test]
fn sync_rejects_unreadable_root_package_json() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();

    std::fs::create_dir(dir.join("package.json")).unwrap();
    let result = sync(dir, &[]);
    assert_exit1(&result);
    assert!(result.stdout.contains("SKILLS_INVALID_PACKAGE_JSON"));
    assert_stdout_contains(&result, "could not read file (EISDIR)");

    remove_manifest(dir);
    std::os::unix::fs::symlink(dir.join("missing"), dir.join("package.json")).unwrap();
    let result = sync(dir, &[]);
    assert_exit1(&result);
    assert!(result.stdout.contains("SKILLS_INVALID_PACKAGE_JSON"));
    assert!(
        stdout_has_manifest(&result.stdout, dir),
        "{}",
        result.stdout
    );
    assert_stdout_contains(&result, "could not read file (ENOENT)");
}

#[test]
fn sync_preserves_synced_files_when_root_package_becomes_invalid() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let (source_skill, files, before) = copy_synced_snapshot(dir);
    let _ = &source_skill;

    write_file(
        &dir.join("package.json"),
        "MALFORMED_SECRET_PREFIX={\"dependencies\":",
    );
    let malformed = sync(
        dir,
        &[
            "--copy",
            "--no-remote",
            "--gitignore",
            "--no-frozen-lockfile",
        ],
    );
    assert_exit1(&malformed);
    assert!(
        malformed.stdout.contains("SKILLS_INVALID_PACKAGE_JSON"),
        "{}",
        malformed.stdout
    );
    assert!(
        stdout_has_manifest(&malformed.stdout, dir),
        "{}",
        malformed.stdout
    );
    assert_stdout_contains(&malformed, "invalid JSON");
    assert!(
        !malformed.stdout.contains("MALFORMED_SECRET_PREFIX")
            && !malformed.stderr.contains("MALFORMED_SECRET_PREFIX"),
        "{} {}",
        malformed.stdout,
        malformed.stderr
    );
    assert!(
        !malformed.stdout.contains("No skills found")
            && !malformed.stdout.contains("no longer provided")
            && !malformed.stdout.contains("Would remove"),
        "{}",
        malformed.stdout
    );
    assert_eq!(snapshot_files(&files), before);
}

#[cfg(unix)]
#[test]
fn sync_preserves_synced_files_when_root_manifest_links_outside_project() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let (source_skill, files, before) = copy_synced_snapshot(dir);
    let _ = &source_skill;

    let external = tempfile::tempdir().unwrap();
    let secret = external.path().join("secret.env");
    write_file(&secret, "SECRET_SYNC_TOKEN=super-secret-value\n");
    remove_manifest(dir);
    std::os::unix::fs::symlink(&secret, dir.join("package.json")).unwrap();

    let result = sync(
        dir,
        &[
            "--copy",
            "--no-remote",
            "--gitignore",
            "--no-frozen-lockfile",
        ],
    );
    assert_exit1(&result);
    assert_stdout_contains(&result, "SKILLS_INVALID_PACKAGE_JSON");
    assert!(
        result
            .stdout
            .contains("symlink target is outside the project directory"),
        "{}",
        result.stdout
    );
    assert!(
        !result.stdout.contains("SECRET_SYNC_TOKEN")
            && !result.stdout.contains("super-secret-value")
            && !result.stderr.contains("SECRET_SYNC_TOKEN")
            && !result.stderr.contains("super-secret-value"),
        "{} {}",
        result.stdout,
        result.stderr
    );
    assert_stdout_not_contains(&result, "No skills found");
    assert_eq!(snapshot_files(&files), before);
}

#[test]
fn sync_continues_past_malformed_dependency_and_workspace_manifests() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    write_json(
        &dir.join("package.json"),
        &json!({
            "name": "root",
            "workspaces": ["packages/*"],
            "dependencies": {"bad-lib": "*", "good-lib": "*"},
        }),
    );
    create_skill_package(
        &dir.join(format!("node_modules{MAIN_SEPARATOR}good-lib")),
        "good-lib",
        "skill-a",
    );
    let bad_lib = create_package(dir, "bad-lib");
    write_skill(
        &bad_lib.join(format!("skills{MAIN_SEPARATOR}broken")),
        "broken",
    );
    write_file(&bad_lib.join("package.json"), "{\"dependencies\":");
    write_file(
        &dir.join(format!(
            "packages{MAIN_SEPARATOR}bad{MAIN_SEPARATOR}package.json"
        )),
        "[]",
    );

    let result = sync(dir, &["--recursive"]);

    assert_ok(&result);
    assert!(installed(dir, "skill-a"));
    assert!(!installed(dir, "broken"));
}

fn sync_with_configured_agents(dir: &Path, agents_yaml: &str, flags: &[&str]) -> CliResult {
    declare_package_skill(dir, "lib", "demo");
    write_file(
        &dir.join("skills.config.yaml"),
        &format!("agents: {{{agents_yaml}}}\n"),
    );
    let env = env_of(&[("AI_AGENT", "codex")]);
    let mut args: Vec<&str> = vec!["sync"];
    args.extend_from_slice(flags);
    let result = run_cli(&args, Some(dir), Some(&env), None, None);
    assert!(result.stdout.contains("demo from lib"), "{}", result.stdout);
    assert!(
        result.stdout.contains("Agent detected"),
        "{}",
        result.stdout
    );
    result
}

#[test]
fn sync_filters_host_agents_through_config_allowed_cases() {
    for agents_yaml in ["include: [codex]", "exclude: [cursor]"] {
        let dir = tempfile::tempdir().unwrap();
        let result = sync_with_configured_agents(dir.path(), agents_yaml, &[]);
        assert_eq!(result.exit_code, 0, "{agents_yaml}: {}", result.stdout);
        assert_eq!(
            fs::read_to_string(canonical(dir.path(), "demo").join("SKILL.md")).unwrap(),
            skill_md("demo", "demo description")
        );
        let lock = read_lock(dir.path());
        assert_eq!(lock["skills"]["demo"]["source"], "lib");
        assert_eq!(lock["skills"]["demo"]["sourceType"], "node_modules");
        assert_eq!(lock["skills"]["demo"]["version"], "1.0.0");
        assert_eq!(lock["skills"]["demo"]["skillPath"], "skills/demo/SKILL.md");
    }
}

#[test]
fn sync_rejects_when_config_filters_all_host_candidates() {
    let dir = tempfile::tempdir().unwrap();
    let result = sync_with_configured_agents(
        dir.path(),
        "include: [claude-code], default: [claude-code]",
        &[],
    );
    assert_eq!(result.exit_code, 1, "{}", result.stdout);
    let combined = format!("{}{}", result.stdout, result.stderr);
    assert!(combined.contains("SKILLS_NO_TARGET_AGENTS"), "{combined}");
    assert!(!dir.path().join(".agents").exists());
    assert!(!dir.path().join(".claude").exists());
    assert!(!lock_path(dir.path()).exists());
}

#[test]
fn sync_rejects_explicit_disallowed_agent() {
    let dir = tempfile::tempdir().unwrap();
    let result =
        sync_with_configured_agents(dir.path(), "include: [codex]", &["-y", "-a", "claude-code"]);
    assert_eq!(result.exit_code, 1, "{}", result.stdout);
    let combined = format!("{}{}", result.stdout, result.stderr);
    assert!(combined.contains("SKILLS_AGENT_NOT_ALLOWED"), "{combined}");
    assert!(!dir.path().join(".agents").exists());
    assert!(!dir.path().join(".claude").exists());
    assert!(!lock_path(dir.path()).exists());
}

struct SyncedWorkspace {
    td: tempfile::TempDir,
    manifest: PathBuf,
    pkg: PathBuf,
    link: PathBuf,
    original: String,
}

fn sync_workspace() -> SyncedWorkspace {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let manifest = dir.join("packages").join("app").join("package.json");
    let pkg = dir.join("node_modules").join("demo-pack");
    write_json(
        &dir.join("package.json"),
        &json!({"workspaces": ["packages/*"]}),
    );
    write_json(&manifest, &json!({"dependencies": {"demo-pack": "1.0.0"}}));
    create_skill_package(&pkg, "demo-pack", "demo");
    assert_ok(&cli(dir, &["sync", "-r", "-y", "-a", "codex"]));
    let link = canonical(dir, "demo");
    assert!(!is_real_dir(&link));
    let original = read_lock_str(dir);
    SyncedWorkspace {
        td,
        manifest,
        pkg,
        link,
        original,
    }
}

/// Remove a synced link (a junction on Windows).
fn remove_link(link: &Path) {
    if fs::remove_file(link).is_err() {
        fs::remove_dir(link).unwrap();
    }
}

#[test]
fn install_restores_only_locked_workspace_skills() {
    let ws = sync_workspace();
    let dir = ws.td.path();
    let source = ws.pkg.join("skills").join("demo");
    write_json(
        &dir.join("packages").join("other").join("package.json"),
        &json!({"dependencies": {"other-pack": "*"}}),
    );
    let other = dir.join("node_modules").join("other-pack");
    create_skill_package(&other, "other-pack", "extra");
    write_skill(&other.join("skills").join("demo"), "demo");
    write_skill(&ws.pkg.join("skills").join("new"), "new");

    assert_ok(&cli(dir, &["install"]));
    assert_same_realpath(&ws.link, &source);
    assert!(!installed(dir, "extra"));
    assert!(!installed(dir, "new"));
    assert_eq!(read_lock_str(dir), ws.original);

    remove_link(&ws.link);
    assert_ok(&cli(dir, &["install", "--frozen-lockfile"]));
    assert_same_realpath(&ws.link, &source);
    assert_eq!(read_lock_str(dir), ws.original);
}

#[test]
fn frozen_install_fails_when_the_workspace_provider_is_ambiguous_or_unreadable() {
    let ws = sync_workspace();
    let dir = ws.td.path();
    let other = dir.join("packages").join("other");
    write_json(
        &other.join("package.json"),
        &json!({"dependencies": {"demo-pack": "1.0.0"}}),
    );
    create_skill_package(
        &other.join("node_modules").join("demo-pack"),
        "demo-pack",
        "demo",
    );
    remove_link(&ws.link);

    let result = cli(dir, &["install", "--frozen-lockfile"]);
    assert_eq!(result.exit_code, 1);
    assert_stdout_contains(&result, "demo is provided by multiple workspace copies");
    assert!(!installed(dir, "demo"));
    assert_eq!(read_lock_str(dir), ws.original);

    fs::remove_dir_all(&other).unwrap();
    write_file(&ws.manifest, "{");
    let invalid = cli(dir, &["install", "--frozen-lockfile"]);
    assert_eq!(invalid.exit_code, 1);
    assert_stdout_contains(&invalid, "SKILLS_INVALID_PACKAGE_JSON");
    assert!(!installed(dir, "demo"));
    assert_eq!(read_lock_str(dir), ws.original);
}

#[test]
fn install_keeps_a_missing_workspace_dependency_but_prunes_a_withdrawn_declaration() {
    let ws = sync_workspace();
    let dir = ws.td.path();
    fs::remove_dir_all(&ws.pkg).unwrap();
    let missing = cli(dir, &["install"]);
    assert_eq!(missing.exit_code, 1);
    assert_stdout_contains(&missing, "cannot resolve \"npm:demo-pack\"");
    assert_stdout_contains(&missing, "retry `skills install`");
    assert!(fs::symlink_metadata(&ws.link).is_ok());
    assert_eq!(read_lock_str(dir), ws.original);

    create_skill_package(&ws.pkg, "demo-pack", "demo");
    write_json(&ws.manifest, &json!({}));
    assert_eq!(cli(dir, &["install", "--frozen-lockfile"]).exit_code, 1);
    assert_eq!(read_lock_str(dir), ws.original);
    assert!(installed(dir, "demo"));
    assert_ok(&cli(dir, &["install"]));
    assert!(!installed(dir, "demo"));
    assert_eq!(read_lock(dir)["skills"], json!({}));
}

#[test]
fn restores_a_pnpm_workspace_skill_when_another_app_lacks_the_optional_package() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let apps = dir.join("apps");
    write_json(&dir.join("package.json"), &json!({"name": "root"}));
    write_file(
        &dir.join("pnpm-workspace.yaml"),
        "packages:\n  - 'apps/*'\n",
    );
    write_json(
        &apps.join("cli").join("package.json"),
        &json!({"optionalDependencies": {"lib-b": "*"}}),
    );
    write_json(
        &apps.join("web").join("package.json"),
        &json!({"name": "web", "dependencies": {"lib-b": "*"}}),
    );
    let lib = apps.join("web").join("node_modules").join("lib-b");
    create_skill_package(&lib, "lib-b", "skill-b");
    assert_ok(&cli(dir, &["sync", "-r", "-y", "-a", "codex"]));

    let link = canonical(dir, "skill-b");
    remove_link(&link);
    assert_ok(&cli(dir, &["install", "--frozen-lockfile"]));
    assert_same_realpath(&link, &lib.join("skills").join("skill-b"));
}
