//!
//! Faithful CLI port: one test per upstream `it(...)` (59 cases), asserting the
//! same stdout/stderr substrings, exact exit codes, on-disk and symlink
//! state, and lock-file contents the upstream cases assert (strengthened with
//! exact success phrases / lock keys where the upstream impl makes them
//! deterministic).
//! Deviations from upstream mechanics (not outcomes):
//! - upstream `createSymlink` uses relative targets; here absolute targets are
//!   used. No assertion inspects the link target text.
//! - `symlinkSync(..., 'junction')` type is a Windows no-op hint; on Unix
//!   it is a plain symlink. Symlink-dependent cases are `#[cfg(unix)]`.

mod common;
use common::*;
use serde_json::Value;
use std::path::{Path, PathBuf, MAIN_SEPARATOR};

/// upstream `createTestSkill(name, description, targetSkillsDir)`: creates
/// `<targetSkillsDir>/<name>/SKILL.md`, returns the skill dir.
fn create_skill(skills_dir: &Path, name: &str, description: &str) -> PathBuf {
    let dir = skills_dir.join(name);
    make_skill(&dir, name, description);
    dir
}

fn skills_dir(project: &Path) -> PathBuf {
    project.join(format!(".agents{MAIN_SEPARATOR}skills"))
}

fn create_agent_skills_dir(project: &Path, agent: &str) -> PathBuf {
    let dir = project.join(agent).join("skills");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(unix)]
fn symlink(target: &Path, link: &Path) {
    if let Some(parent) = link.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::os::unix::fs::symlink(target, link).unwrap();
}

fn gone(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_err()
}

#[cfg(unix)]
fn is_symlink(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

/// Path as the CLI child prints it: its cwd is the physical path, so on
/// macOS tempdir strings gain the `/private` prefix (`/var` symlink).
fn kept_path(path: &Path) -> String {
    let mut shown = path.to_path_buf();
    if cfg!(target_os = "macos") {
        if let Ok(real) = std::fs::canonicalize(path) {
            shown = real;
        }
    }
    shown.display().to_string()
}

/// upstream `writeProjectLock(names)`: example/<name> github entries, hash somehash.
fn write_project_lock(project: &Path, names: &[&str]) {
    let mut skills = serde_json::Map::new();
    for name in names {
        skills.insert(
            (*name).to_string(),
            serde_json::json!({
                "source": format!("example/{name}"),
                "sourceType": "github",
                "computedHash": "somehash",
            }),
        );
    }
    write_file(
        &project.join("skills-lock.json"),
        &serde_json::json!({ "version": 2, "skills": skills }).to_string(),
    );
}

fn lock_skills(lock_path: &Path) -> Value {
    let v: Value = serde_json::from_str(&read(lock_path)).unwrap();
    v["skills"].clone()
}

fn lock_keys(lock_path: &Path) -> Vec<String> {
    lock_skills(lock_path)
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect()
}

fn lock_has(lock_path: &Path, key: &str) -> bool {
    lock_skills(lock_path).get(key).is_some()
}

fn home_env(home: &Path) -> std::collections::HashMap<String, String> {
    env_of(&[
        ("HOME", home.to_str().unwrap()),
        ("USERPROFILE", home.to_str().unwrap()),
    ])
}

/// Global (v3) lock entry as written by the upstream global-scope cases.
fn write_global_lock(home: &Path, skills: Value) -> PathBuf {
    let lock_path = home.join(format!(
        ".local{MAIN_SEPARATOR}state{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}.skill-lock.json"
    ));
    write_file(
        &lock_path,
        &serde_json::json!({ "version": 3, "skills": skills }).to_string(),
    );
    lock_path
}

fn write_global_lock_one(home: &Path, key: &str, entry: Value) -> PathBuf {
    let mut skills = serde_json::Map::new();
    skills.insert(key.to_string(), entry);
    write_global_lock(home, Value::Object(skills))
}

fn global_lock_entry(source: &str, source_url: &str, installed_at: &str) -> Value {
    serde_json::json!({
        "source": source,
        "sourceType": "github",
        "sourceUrl": source_url,
        "skillFolderHash": "somehash",
        "installedAt": installed_at,
        "updatedAt": installed_at,
    })
}

fn project() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

/// upstream `beforeEach` of `describe('with skills installed')`.
#[cfg(unix)]
fn with_installed_skills() -> tempfile::TempDir {
    let d = project();
    let p = d.path();
    create_skill(&skills_dir(p), "skill-one", "First test skill");
    create_skill(&skills_dir(p), "skill-two", "Second test skill");
    create_skill(&skills_dir(p), "skill-three", "Third test skill");

    let claude_dir = create_agent_skills_dir(p, ".claude");
    symlink(
        &skills_dir(p).join("skill-one"),
        &claude_dir.join("skill-one"),
    );
    symlink(
        &skills_dir(p).join("skill-two"),
        &claude_dir.join("skill-two"),
    );

    let cline_dir = create_agent_skills_dir(p, ".cline");
    symlink(
        &skills_dir(p).join("skill-one"),
        &cline_dir.join("skill-one"),
    );
    symlink(
        &skills_dir(p).join("skill-three"),
        &cline_dir.join("skill-three"),
    );
    d
}

/// upstream `beforeEach` of `describe('agent filtering')`.
fn with_agent_filtering_fixture() -> tempfile::TempDir {
    let d = project();
    create_skill(
        &skills_dir(d.path()),
        "test-skill",
        "A test skill called test-skill",
    );
    create_agent_skills_dir(d.path(), ".claude");
    create_agent_skills_dir(d.path(), ".cline");
    d
}

// ---------------------------------------------------------------------------
// with no skills installed
// ---------------------------------------------------------------------------

#[test]
fn should_show_message_when_no_skills_found() {
    let d = project();
    let result = run_cli(&["remove", "-y"], Some(d.path()), None, None, None);
    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(
        result.stdout.contains("No skills found"),
        "stdout={}",
        result.stdout
    );
    assert!(
        result.stdout.contains("to remove"),
        "stdout={}",
        result.stdout
    );
}

#[test]
fn should_show_error_for_non_existent_skill_name_when_none_installed() {
    let d = project();
    let result = run_cli(
        &["remove", "non-existent-skill", "-y"],
        Some(d.path()),
        None,
        None,
        None,
    );
    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(
        result.stdout.contains("No skills found"),
        "stdout={}",
        result.stdout
    );
}

#[test]
fn should_clean_stale_lock_entry_even_when_no_skills_are_installed_on_disk() {
    let d = project();
    let lock_path = d.path().join("skills-lock.json");
    write_file(
        &lock_path,
        r#"{
  "version": 2,
  "skills": {
    "stale-skill": {
      "source": "some-source",
      "sourceType": "github",
      "computedHash": "somehash"
    }
  }
}"#,
    );

    let result = run_cli(
        &["remove", "stale-skill", "-y"],
        Some(d.path()),
        None,
        None,
        None,
    );

    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(
        result.stdout.contains("Successfully removed"),
        "stdout={}",
        result.stdout
    );
    assert!(!lock_has(&lock_path, "stale-skill"));
    assert_eq!(lock_keys(&lock_path), Vec::<String>::new());
}

#[test]
fn should_clean_all_stale_lock_entries_with_all() {
    let d = project();
    let lock_path = d.path().join("skills-lock.json");
    write_file(
        &lock_path,
        r#"{
  "version": 2,
  "skills": {
    "stale-skill": {
      "source": "some-source",
      "sourceType": "github",
      "computedHash": "somehash"
    }
  }
}"#,
    );

    let result = run_cli(&["remove", "--all", "-y"], Some(d.path()), None, None, None);

    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(
        result.stdout.contains("Successfully removed"),
        "stdout={}",
        result.stdout
    );
    assert!(!lock_has(&lock_path, "stale-skill"));
    assert_eq!(lock_keys(&lock_path), Vec::<String>::new());
}

// ---------------------------------------------------------------------------
// quiet output (top-level its)
// ---------------------------------------------------------------------------

#[test]
fn keeps_successful_removals_quiet_and_sends_warnings_and_errors_to_stderr() {
    let d = project();
    create_skill(
        &skills_dir(d.path()),
        "managed",
        "A test skill called managed",
    );
    create_skill(
        &skills_dir(d.path()),
        "personal",
        "A test skill called personal",
    );
    write_project_lock(d.path(), &["managed"]);

    let removed = run_cli(
        &["remove", "--all", "--quiet"],
        Some(d.path()),
        None,
        None,
        None,
    );
    assert_eq!(removed.exit_code, 0, "stderr={}", removed.stderr);
    assert_eq!(removed.stdout, "");
    assert!(
        removed.stderr.contains("SKILLS_REMOVE_UNTRACKED_SKIPPED"),
        "stderr={}",
        removed.stderr
    );
    assert!(
        removed
            .stderr
            .contains("Skipped 1 untracked skill(s) not recorded in the lock file: personal"),
        "stderr={}",
        removed.stderr
    );
    assert!(gone(&skills_dir(d.path()).join("managed")));
    assert!(skills_dir(d.path()).join("personal").exists());

    let failed = run_cli(
        &["remove", "personal", "--all", "-q"],
        Some(d.path()),
        None,
        None,
        None,
    );
    assert_eq!(failed.exit_code, 1);
    assert_eq!(failed.stdout, "");
    assert!(
        failed.stderr.contains("SKILLS_REMOVE_ALL_WITH_NAMES"),
        "stderr={}",
        failed.stderr
    );
    assert!(
        failed
            .stderr
            .contains("Cannot combine --all with specific skill names."),
        "stderr={}",
        failed.stderr
    );
    assert!(skills_dir(d.path()).join("personal").exists());
}

#[test]
fn reports_a_named_quiet_removal_from_an_empty_project_on_stderr() {
    let d = project();
    let result = run_cli(
        &["remove", "missing", "--quiet", "-y"],
        Some(d.path()),
        None,
        None,
        None,
    );

    assert_eq!(result.exit_code, 0);
    assert_eq!(result.stdout, "");
    assert!(
        result.stderr.contains("SKILLS_NO_MATCHING_SKILLS"),
        "stderr={}",
        result.stderr
    );
    assert!(
        result
            .stderr
            .contains("No matching skills found for: missing"),
        "stderr={}",
        result.stderr
    );
}

#[test]
fn keeps_the_selected_skill_visible_before_an_interactive_quiet_confirmation() {
    let d = project();
    create_skill(
        &skills_dir(d.path()),
        "managed",
        "A test skill called managed",
    );
    write_project_lock(d.path(), &["managed"]);

    let result = run_cli_with_input(&["remove", "managed", "--quiet"], "n", Some(d.path()), None);

    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(
        result.stdout.contains("Are you sure"),
        "stdout={}",
        result.stdout
    );
    assert!(
        result.stderr.contains("managed"),
        "stderr={}",
        result.stderr
    );
    assert!(
        result.stderr.contains("Skills to remove:"),
        "stderr={}",
        result.stderr
    );
    assert!(skills_dir(d.path())
        .join(format!("managed{MAIN_SEPARATOR}SKILL.md"))
        .exists());
}

// ---------------------------------------------------------------------------
// with skills installed
// ---------------------------------------------------------------------------

#[cfg(unix)]
#[test]
fn should_remove_specific_skill_by_name_with_y_flag() {
    let d = with_installed_skills();
    let result = run_cli(
        &["remove", "skill-one", "-y"],
        Some(d.path()),
        None,
        None,
        None,
    );

    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(
        result.stdout.contains("Successfully removed 1 skill(s)"),
        "stdout={}",
        result.stdout
    );

    assert!(gone(&skills_dir(d.path()).join("skill-one")));
    assert!(gone(&d.path().join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}skill-one"
    ))));
    assert!(gone(&d.path().join(format!(
        ".cline{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}skill-one"
    ))));
    assert!(skills_dir(d.path()).join("skill-two").exists());
    assert!(skills_dir(d.path()).join("skill-three").exists());
}

#[cfg(unix)]
#[test]
fn rejects_unknown_options_without_removing_anything() {
    let d = with_installed_skills();
    let result = run_cli(
        &["remove", "--dry-run", "skill-one", "-y"],
        Some(d.path()),
        None,
        None,
        None,
    );

    assert_eq!(result.exit_code, 1);
    assert!(
        result.stderr.contains("Unknown option: --dry-run"),
        "stderr={}",
        result.stderr
    );
    assert!(skills_dir(d.path()).join("skill-one").exists());
    assert!(skills_dir(d.path()).join("skill-two").exists());
    assert!(skills_dir(d.path()).join("skill-three").exists());
}

#[cfg(unix)]
#[test]
fn should_remove_multiple_skills_by_name() {
    let d = with_installed_skills();
    let result = run_cli(
        &["remove", "skill-one", "skill-two", "-y"],
        Some(d.path()),
        None,
        None,
        None,
    );

    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(
        result.stdout.contains("Successfully removed 2 skill(s)"),
        "stdout={}",
        result.stdout
    );

    assert!(gone(&skills_dir(d.path()).join("skill-one")));
    assert!(gone(&skills_dir(d.path()).join("skill-two")));
    assert!(skills_dir(d.path()).join("skill-three").exists());
}

#[cfg(unix)]
#[test]
fn should_remove_all_skills_with_all_flag() {
    let d = with_installed_skills();
    write_project_lock(d.path(), &["skill-one", "skill-two", "skill-three"]);
    let result = run_cli(&["remove", "--all", "-y"], Some(d.path()), None, None, None);

    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(
        result.stdout.contains("Successfully removed 3 skill(s)"),
        "stdout={}",
        result.stdout
    );

    assert!(gone(&skills_dir(d.path()).join("skill-one")));
    assert!(gone(&skills_dir(d.path()).join("skill-two")));
    assert!(gone(&skills_dir(d.path()).join("skill-three")));
    assert_eq!(
        lock_keys(&d.path().join("skills-lock.json")),
        Vec::<String>::new()
    );
}

#[cfg(unix)]
#[test]
fn should_refuse_all_combined_with_a_named_skill() {
    let d = with_installed_skills();
    let result = run_cli(
        &["remove", "--skill", "skill-one", "--all", "-y"],
        Some(d.path()),
        None,
        None,
        None,
    );

    assert_eq!(result.exit_code, 1);
    let combined = format!("{}{}", result.stdout, result.stderr);
    assert!(
        combined.contains("Cannot combine --all with specific skill names"),
        "stdout={} stderr={}",
        result.stdout,
        result.stderr
    );
    assert!(
        combined.contains("SKILLS_REMOVE_ALL_WITH_NAMES"),
        "combined={combined}"
    );

    assert!(skills_dir(d.path()).join("skill-one").exists());
    assert!(skills_dir(d.path()).join("skill-two").exists());
    assert!(skills_dir(d.path()).join("skill-three").exists());
}

#[cfg(unix)]
#[test]
fn should_remove_a_skill_specified_with_skill_flag() {
    let d = with_installed_skills();
    let result = run_cli(
        &["remove", "--skill", "skill-two", "-y"],
        Some(d.path()),
        None,
        None,
        None,
    );

    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(
        result.stdout.contains("Successfully removed"),
        "stdout={}",
        result.stdout
    );
    assert!(skills_dir(d.path()).join("skill-one").exists());
    assert!(gone(&skills_dir(d.path()).join("skill-two")));
    assert!(skills_dir(d.path()).join("skill-three").exists());
}

#[cfg(unix)]
#[test]
fn should_remove_a_skill_directory_that_is_a_symlinked_directory() {
    let d = with_installed_skills();
    let p = d.path();
    let source_dir = create_skill(
        &p.join("linked-source"),
        "linked-pet",
        "A test skill called linked-pet",
    );
    let skill_link = skills_dir(p).join("linked-pet");
    symlink(&source_dir, &skill_link);
    let claude_link = create_agent_skills_dir(p, ".claude").join("linked-pet");
    symlink(&skill_link, &claude_link);

    let listed = run_cli(&["list", "--json"], Some(p), None, None, None);
    assert!(
        listed.stdout.contains("linked-pet"),
        "stdout={}",
        listed.stdout
    );

    let result = run_cli(&["remove", "linked-pet", "-y"], Some(p), None, None, None);

    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(
        result.stdout.contains("Successfully removed 1 skill(s)"),
        "stdout={}",
        result.stdout
    );
    assert!(gone(&skill_link));
    assert!(gone(&claude_link));
    // Only the links go; the directory they pointed at is left untouched.
    assert!(read(&source_dir.join("SKILL.md")).contains("name: linked-pet"));

    let listed_after = run_cli(&["list", "--json"], Some(p), None, None, None);
    assert!(
        !listed_after.stdout.contains("linked-pet"),
        "stdout={}",
        listed_after.stdout
    );
}

#[cfg(unix)]
#[test]
fn should_unlink_not_delete_a_symlinked_skill_that_only_exists_in_an_agent_dir_on_all() {
    let d = with_installed_skills();
    let p = d.path();
    let source_dir = create_skill(
        &p.join("linked-source"),
        "agent-linked",
        "A test skill called agent-linked",
    );
    let claude_link = create_agent_skills_dir(p, ".claude").join("agent-linked");
    symlink(&source_dir, &claude_link);
    write_project_lock(
        p,
        &["skill-one", "skill-two", "skill-three", "agent-linked"],
    );

    let result = run_cli(&["remove", "--all", "-y"], Some(p), None, None, None);

    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    // skill-one..three from the fixture plus the linked one.
    assert!(
        result.stdout.contains("Successfully removed 4 skill(s)"),
        "stdout={}",
        result.stdout
    );
    assert!(gone(&claude_link));
    assert!(source_dir.join("SKILL.md").exists());
    assert_eq!(lock_keys(&p.join("skills-lock.json")), Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn should_ignore_a_symlink_to_a_directory_without_skill_md() {
    let d = with_installed_skills();
    let p = d.path();
    let target_dir = p.join("not-a-skill");
    std::fs::create_dir_all(&target_dir).unwrap();
    write_file(&target_dir.join("README.md"), "not a skill");
    let link = skills_dir(p).join("not-a-skill");
    symlink(&target_dir, &link);

    let result = run_cli(&["remove", "not-a-skill", "-y"], Some(p), None, None, None);

    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(
        result.stdout.contains("No matching skills"),
        "stdout={}",
        result.stdout
    );
    assert!(is_symlink(&link));
    assert!(target_dir.join("README.md").exists());
}

#[cfg(unix)]
#[test]
fn should_show_error_for_non_existent_skill_name_when_skills_exist() {
    let d = with_installed_skills();
    let result = run_cli(
        &["remove", "non-existent", "-y"],
        Some(d.path()),
        None,
        None,
        None,
    );

    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(
        result.stdout.contains("No matching skills"),
        "stdout={}",
        result.stdout
    );
    assert!(skills_dir(d.path()).join("skill-one").exists());
    assert!(skills_dir(d.path()).join("skill-two").exists());
    assert!(skills_dir(d.path()).join("skill-three").exists());
}

#[cfg(unix)]
#[test]
fn should_remove_skill_that_is_missing_from_disk_but_exists_in_local_lock_file() {
    let d = with_installed_skills();
    let lock_path = d.path().join("skills-lock.json");
    write_file(
        &lock_path,
        r#"{
  "version": 2,
  "skills": {
    "stale-skill": {
      "source": "some-source",
      "sourceType": "github",
      "computedHash": "somehash"
    }
  }
}"#,
    );

    let result = run_cli(
        &["remove", "stale-skill", "-y"],
        Some(d.path()),
        None,
        None,
        None,
    );

    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(
        result.stdout.contains("Successfully removed 1 skill(s)"),
        "stdout={}",
        result.stdout
    );
    assert!(!lock_has(&lock_path, "stale-skill"));
    assert_eq!(lock_keys(&lock_path), Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn should_remove_a_sanitized_folder_using_its_exact_local_lock_key() {
    let d = with_installed_skills();
    let p = d.path();
    create_skill(&skills_dir(p), "ce-review", "A test skill called ce-review");
    let lock_path = p.join("skills-lock.json");
    write_file(
        &lock_path,
        r#"{
  "version": 2,
  "skills": {
    "ce:review": {
      "source": "everyinc/compound-engineering-plugin",
      "sourceType": "github",
      "computedHash": "somehash"
    }
  }
}"#,
    );

    let result = run_cli(&["remove", "ce:review", "-y"], Some(p), None, None, None);

    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(
        result.stdout.contains("Successfully removed"),
        "stdout={}",
        result.stdout
    );
    assert!(gone(&skills_dir(p).join("ce-review")));
    assert!(!lock_has(&lock_path, "ce:review"));
    assert_eq!(lock_keys(&lock_path), Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn should_be_case_insensitive_when_matching_skill_names() {
    let d = with_installed_skills();
    let result = run_cli(
        &["remove", "SKILL-ONE", "-y"],
        Some(d.path()),
        None,
        None,
        None,
    );

    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(
        result.stdout.contains("Successfully removed"),
        "stdout={}",
        result.stdout
    );
    assert!(gone(&skills_dir(d.path()).join("skill-one")));
    assert!(skills_dir(d.path()).join("skill-two").exists());
}

#[cfg(unix)]
#[test]
fn should_remove_all_skills_from_an_exact_lock_source() {
    let d = with_installed_skills();
    let p = d.path();
    let lock_path = p.join("skills-lock.json");
    write_file(
        &lock_path,
        r#"{"version":2,"skills":{"skill-one":{"source":"mattpocock/skills","sourceType":"github","computedHash":"one"},"skill-two":{"source":"mattpocock/skills","ref":"dev","sourceType":"github","computedHash":"two"},"skill-three":{"source":"other/source","sourceType":"github","computedHash":"three"}}}"#,
    );

    let result = run_cli(
        &["remove", "mattpocock/skills", "-y"],
        Some(p),
        None,
        None,
        None,
    );

    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(
        result.stdout.contains("Successfully removed 2 skill(s)"),
        "stdout={}",
        result.stdout
    );
    assert!(gone(&skills_dir(p).join("skill-one")));
    assert!(gone(&skills_dir(p).join("skill-two")));
    assert!(skills_dir(p).join("skill-three").exists());
    assert_eq!(lock_keys(&lock_path), vec!["skill-three".to_string()]);
}

#[cfg(unix)]
#[test]
fn should_remove_only_the_specified_skill_and_leave_others() {
    let d = with_installed_skills();
    let result = run_cli(
        &["remove", "skill-two", "-y"],
        Some(d.path()),
        None,
        None,
        None,
    );

    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(gone(&skills_dir(d.path()).join("skill-two")));
    assert!(skills_dir(d.path()).join("skill-one").exists());
    assert!(skills_dir(d.path()).join("skill-three").exists());
}

#[cfg(unix)]
#[test]
fn should_list_skills_to_remove_before_confirmation() {
    let d = with_installed_skills();
    // Answer 'n' to cancel the confirmation prompt.
    let result = run_cli_with_input(
        &["remove", "skill-one", "skill-two"],
        "n",
        Some(d.path()),
        None,
    );

    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(
        result.stdout.contains("Skills to remove"),
        "stdout={}",
        result.stdout
    );
    assert!(
        result.stdout.contains("skill-one"),
        "stdout={}",
        result.stdout
    );
    assert!(
        result.stdout.contains("skill-two"),
        "stdout={}",
        result.stdout
    );
    assert!(
        result.stdout.contains("uninstall"),
        "stdout={}",
        result.stdout
    );

    // Skills should NOT be removed since we cancelled.
    assert!(skills_dir(d.path()).join("skill-one").exists());
    assert!(skills_dir(d.path()).join("skill-two").exists());
}

// ---------------------------------------------------------------------------
// agent filtering
// ---------------------------------------------------------------------------

#[test]
fn should_show_error_for_invalid_agent_name() {
    let d = with_agent_filtering_fixture();
    let result = run_cli(
        &["remove", "test-skill", "--agent", "invalid-agent", "-y"],
        Some(d.path()),
        None,
        None,
        None,
    );

    assert_eq!(result.exit_code, 1);
    assert!(
        result.stdout.contains("Invalid agents"),
        "stdout={}",
        result.stdout
    );
    assert!(
        result.stdout.contains("invalid-agent"),
        "stdout={}",
        result.stdout
    );
    assert!(
        result.stdout.contains("Valid agents"),
        "stdout={}",
        result.stdout
    );
    assert!(skills_dir(d.path()).join("test-skill").exists());
}

#[test]
fn should_accept_valid_agent_names() {
    let d = with_agent_filtering_fixture();
    let result = run_cli(
        &["remove", "test-skill", "--agent", "claude-code", "-y"],
        Some(d.path()),
        None,
        None,
        None,
    );

    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(
        !result.stdout.contains("Invalid agents"),
        "stdout={}",
        result.stdout
    );
    assert!(gone(&skills_dir(d.path()).join("test-skill")));
}

#[test]
fn should_accept_multiple_agent_names() {
    let d = with_agent_filtering_fixture();
    let result = run_cli(
        &[
            "remove",
            "test-skill",
            "--agent",
            "claude-code",
            "cursor",
            "-y",
        ],
        Some(d.path()),
        None,
        None,
        None,
    );

    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(
        !result.stdout.contains("Invalid agents"),
        "stdout={}",
        result.stdout
    );
    assert!(gone(&skills_dir(d.path()).join("test-skill")));
}

// ---------------------------------------------------------------------------
// global flag
// ---------------------------------------------------------------------------

#[test]
fn should_remove_a_skill_from_the_isolated_global_home() {
    let d = project();
    let home = d.path().join("home");
    let global_skill_dir = create_skill(
        &home.join(format!(".agents{MAIN_SEPARATOR}skills")),
        "global-skill",
        "A global skill",
    );

    let result = run_cli(
        &["remove", "global-skill", "--global", "-y"],
        Some(d.path()),
        Some(&home_env(&home)),
        None,
        None,
    );

    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(
        result.stdout.contains("Successfully removed"),
        "stdout={}",
        result.stdout
    );
    assert!(gone(&global_skill_dir));
    assert!(gone(&skills_dir(d.path()).join("global-skill")));
}

#[test]
fn should_remove_a_sanitized_folder_and_its_exact_global_lock_key() {
    let d = project();
    let p = d.path();
    let home = p.join("home");
    let global_skill_dir = create_skill(
        &home.join(format!(".agents{MAIN_SEPARATOR}skills")),
        "ce-review",
        "A plugin skill",
    );
    let lock_path = write_global_lock(
        &home,
        serde_json::json!({
            "ce:review": {
                "source": "everyinc/compound-engineering-plugin",
                "sourceType": "github",
                "sourceUrl": "https://github.com/everyinc/compound-engineering-plugin",
                "skillFolderHash": "somehash",
                "installedAt": "2026-07-01T00:00:00.000Z",
                "updatedAt": "2026-07-01T00:00:00.000Z",
            }
        }),
    );

    let result = run_cli(
        &["remove", "ce-review", "--global", "-y"],
        Some(p),
        Some(&home_env(&home)),
        None,
        None,
    );

    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(
        result.stdout.contains("Successfully removed"),
        "stdout={}",
        result.stdout
    );
    assert!(gone(&global_skill_dir));
    assert!(!lock_has(&lock_path, "ce:review"));
    assert_eq!(lock_keys(&lock_path), Vec::<String>::new());
}

// ---------------------------------------------------------------------------
// home directory without -g (#2469)
// ---------------------------------------------------------------------------

#[test]
fn refuses_to_remove_a_globally_tracked_skill_and_points_to_g() {
    let d = project();
    let home = d.path().join("home");
    let skill_dir = create_skill(
        &home.join(format!(".agents{MAIN_SEPARATOR}skills")),
        "grilling",
        "A skill",
    );
    let lock_path = home.join(format!(
        ".local{MAIN_SEPARATOR}state{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}.skill-lock.json"
    ));
    let lock = r#"{"version":3,"skills":{"grilling":{"source":"mattpocock/skills","sourceType":"github","sourceUrl":"https://github.com/mattpocock/skills","skillFolderHash":"somehash","installedAt":"2026-10-01T00:00:00.000Z","updatedAt":"2026-10-01T00:00:00.000Z"}}}"#;
    write_file(&lock_path, lock);

    let result = run_cli(
        &["remove", "grilling", "-y"],
        Some(&home),
        Some(&home_env(&home)),
        None,
        None,
    );

    assert_eq!(result.exit_code, 1);
    assert!(
        result.stdout.contains("skills remove grilling -g"),
        "stdout={}",
        result.stdout
    );
    assert!(
        result
            .stdout
            .contains("Tracked in the global lock: grilling"),
        "stdout={}",
        result.stdout
    );
    assert!(skill_dir.exists());
    assert_eq!(read(&lock_path), lock);
}

#[test]
fn removes_a_skill_tracked_in_a_project_lock_that_lives_in_home() {
    let d = project();
    let home = d.path().join("home");
    let skill_dir = create_skill(
        &home.join(format!(".agents{MAIN_SEPARATOR}skills")),
        "grilling",
        "A skill",
    );
    let local_lock_path = home.join("skills-lock.json");
    write_file(
        &local_lock_path,
        r#"{"version":2,"skills":{"grilling":{"source":"mattpocock/skills","sourceType":"github"}}}"#,
    );

    let result = run_cli(
        &["remove", "grilling", "-y"],
        Some(&home),
        Some(&home_env(&home)),
        None,
        None,
    );

    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(
        result.stdout.contains("Successfully removed 1 skill(s)"),
        "stdout={}",
        result.stdout
    );
    assert!(gone(&skill_dir));
    assert!(!lock_has(&local_lock_path, "grilling"));
    assert_eq!(lock_keys(&local_lock_path), Vec::<String>::new());
}

// ---------------------------------------------------------------------------
// non-skill directories
// ---------------------------------------------------------------------------

#[test]
fn should_not_offer_an_agent_internal_dot_directory_as_an_installed_skill() {
    let d = project();
    let p = d.path();
    let home = p.join("home");
    let real_skill_dir = create_skill(
        &home.join(format!(".agents{MAIN_SEPARATOR}skills")),
        "real-skill",
        "A real skill",
    );

    // Codex ships its own bundled skills in $CODEX_HOME/skills/.system.
    // It is not something this CLI installed, so it must not be removable.
    let codex_system_dir = home.join(format!(
        ".codex{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}.system"
    ));
    std::fs::create_dir_all(codex_system_dir.join("imagegen")).unwrap();
    write_file(&codex_system_dir.join(".codex-system-skills.marker"), "");

    let result = run_cli(
        &["remove", ".system", "--global", "-y"],
        Some(p),
        Some(&home_env(&home)),
        None,
        None,
    );

    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(
        result.stdout.contains("Found 1 unique installed skill(s)"),
        "stdout={}",
        result.stdout
    );
    assert!(
        result.stdout.contains("No matching skills found"),
        "stdout={}",
        result.stdout
    );
    assert!(
        !result.stdout.contains("Successfully removed"),
        "stdout={}",
        result.stdout
    );
    assert!(codex_system_dir.exists());
    assert!(real_skill_dir.exists());
}

#[test]
fn should_still_remove_a_lock_tracked_skill_whose_skill_md_is_missing() {
    let d = project();
    let p = d.path();
    // A half-finished install leaves a directory with no SKILL.md, so the
    // folder scan skips it. The lock entry still names it, so it stays
    // removable and both the directory and the entry get cleaned up.
    let broken_dir = skills_dir(p).join("broken-skill");
    std::fs::create_dir_all(&broken_dir).unwrap();
    let lock_path = p.join("skills-lock.json");
    write_file(
        &lock_path,
        r#"{
  "version": 2,
  "skills": {
    "broken-skill": {
      "source": "some-source",
      "sourceType": "github",
      "computedHash": "somehash"
    }
  }
}"#,
    );

    let result = run_cli(&["remove", "broken-skill", "-y"], Some(p), None, None, None);

    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(
        result.stdout.contains("Successfully removed"),
        "stdout={}",
        result.stdout
    );
    assert!(gone(&broken_dir));
    assert!(!lock_has(&lock_path, "broken-skill"));
    assert_eq!(lock_keys(&lock_path), Vec::<String>::new());
}

#[test]
fn should_ignore_directories_without_a_skill_md_when_scanning_agent_skill_dirs() {
    let d = project();
    let p = d.path();
    create_skill(
        &skills_dir(p),
        "installed-skill",
        "A test skill called installed-skill",
    );
    write_project_lock(p, &["installed-skill"]);

    // A source repo laid out like `skills/<category>/<skill>/SKILL.md`.
    // `skills/` is also OpenClaw's project install dir, so it gets scanned.
    std::fs::create_dir_all(p.join(format!("skills{MAIN_SEPARATOR}templates"))).unwrap();
    write_file(
        &p.join(format!(
            "skills{MAIN_SEPARATOR}templates{MAIN_SEPARATOR}base.md"
        )),
        "authoring template",
    );
    std::fs::create_dir_all(p.join(format!(
        "skills{MAIN_SEPARATOR}.experimental{MAIN_SEPARATOR}wip-skill"
    )))
    .unwrap();

    let result = run_cli(&["remove", "--all"], Some(p), None, None, None);

    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(
        result.stdout.contains("Found 1 unique installed skill(s)"),
        "stdout={}",
        result.stdout
    );
    assert!(p
        .join(format!(
            "skills{MAIN_SEPARATOR}templates{MAIN_SEPARATOR}base.md"
        ))
        .exists());
    assert!(p
        .join(format!(
            "skills{MAIN_SEPARATOR}.experimental{MAIN_SEPARATOR}wip-skill"
        ))
        .exists());
    assert!(gone(&skills_dir(p).join("installed-skill")));
}

// ---------------------------------------------------------------------------
// --all lockfile ownership (project scope)
// ---------------------------------------------------------------------------

#[cfg(unix)]
#[test]
fn all_removes_tracked_and_lock_only_entries_skips_untracked_dirs() {
    let d = project();
    let p = d.path();
    let tracked_dir = create_skill(
        &skills_dir(p),
        "tracked-skill",
        "A test skill called tracked-skill",
    );
    let claude_link = create_agent_skills_dir(p, ".claude").join("tracked-skill");
    symlink(&tracked_dir, &claude_link);
    let mine_dir = create_skill(&skills_dir(p), "mine", "A test skill called mine");
    let other_dir = create_skill(
        &p.join(format!(".claude{MAIN_SEPARATOR}skills")),
        "other-mine",
        "A test skill called other-mine",
    );
    write_project_lock(p, &["tracked-skill", "stale-skill"]);

    let result = run_cli(&["remove", "--all", "-y"], Some(p), None, None, None);

    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(
        result.stdout.contains("Successfully removed 2 skill(s)"),
        "stdout={}",
        result.stdout
    );
    let combined = format!("{}{}", result.stdout, result.stderr);
    assert!(
        combined.contains(
            "Skipped 2 untracked skill(s) not recorded in the lock file: mine, other-mine"
        ),
        "combined={combined}"
    );
    assert!(gone(&tracked_dir));
    assert!(gone(&claude_link));
    assert!(mine_dir.join("SKILL.md").exists());
    assert!(other_dir.join("SKILL.md").exists());
    assert_eq!(lock_keys(&p.join("skills-lock.json")), Vec::<String>::new());
}

#[test]
fn all_removes_nothing_and_does_not_error_when_no_skill_is_tracked() {
    let d = project();
    let mine_dir = create_skill(&skills_dir(d.path()), "mine", "A test skill called mine");

    let result = run_cli(&["remove", "--all", "-y"], Some(d.path()), None, None, None);

    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    let combined = format!("{}{}", result.stdout, result.stderr);
    assert!(
        combined.contains("Skipped 1 untracked skill(s)"),
        "combined={combined}"
    );
    assert!(
        result
            .stdout
            .contains("No lock-tracked skills found to remove"),
        "stdout={}",
        result.stdout
    );
    assert!(mine_dir.join("SKILL.md").exists());
}

#[test]
fn all_still_removes_an_untracked_skill_by_name() {
    let d = project();
    let p = d.path();
    let mine_dir = create_skill(&skills_dir(p), "mine", "A test skill called mine");
    write_project_lock(p, &["tracked-skill"]);
    create_skill(
        &skills_dir(p),
        "tracked-skill",
        "A test skill called tracked-skill",
    );

    let result = run_cli(&["remove", "mine", "-y"], Some(p), None, None, None);

    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(
        result.stdout.contains("Successfully removed 1 skill(s)"),
        "stdout={}",
        result.stdout
    );
    assert!(gone(&mine_dir));
    assert!(skills_dir(p).join("tracked-skill").exists());
    assert_eq!(
        lock_keys(&p.join("skills-lock.json")),
        vec!["tracked-skill".to_string()]
    );
}

// ---------------------------------------------------------------------------
// plain agent dirs that double as source folders (#1771)
// ---------------------------------------------------------------------------

#[test]
fn remove_all_keeps_the_repos_own_skills_source_after_installing_it() {
    let d = project();
    let p = d.path();
    let source_dir = create_skill(&p.join("skills"), "my-skill", "repo-owned source");
    write_file(&source_dir.join("notes.md"), "uncommitted work in progress");

    let add = run_cli(
        &["add", ".", "-a", "claude-code", "-y"],
        Some(p),
        None,
        None,
        None,
    );
    assert_eq!(
        add.exit_code, 0,
        "stdout={} stderr={}",
        add.stdout, add.stderr
    );
    assert_eq!(
        lock_keys(&p.join("skills-lock.json")),
        vec!["my-skill".to_string()]
    );

    let result = run_cli(&["remove", "--all", "-y"], Some(p), None, None, None);

    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(
        result.stdout.contains("Successfully removed 1 skill(s)"),
        "stdout={}",
        result.stdout
    );
    let combined = format!("{}{}", result.stdout, result.stderr);
    assert!(
        combined.contains(&format!("Kept {}", kept_path(&source_dir))),
        "combined={combined}"
    );
    assert_eq!(
        read(&source_dir.join("notes.md")),
        "uncommitted work in progress"
    );
    assert!(gone(&p.join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}my-skill"
    ))));
    assert!(gone(&skills_dir(p).join("my-skill")));
    assert_eq!(lock_keys(&p.join("skills-lock.json")), Vec::<String>::new());
}

#[test]
fn keeps_a_user_directory_that_shares_its_name_with_a_lock_tracked_skill() {
    let d = project();
    let p = d.path();
    create_skill(
        &skills_dir(p),
        "shared-name",
        "A test skill called shared-name",
    );
    write_project_lock(p, &["shared-name"]);
    let user_dir = create_skill(&p.join("skills"), "shared-name", "my own skill");

    let result = run_cli(&["remove", "shared-name", "-y"], Some(p), None, None, None);

    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    let combined = format!("{}{}", result.stdout, result.stderr);
    assert!(
        combined.contains(&format!("Kept {}", kept_path(&user_dir))),
        "combined={combined}"
    );
    assert!(user_dir.join("SKILL.md").exists());
    assert!(gone(&skills_dir(p).join("shared-name")));
    assert_eq!(lock_keys(&p.join("skills-lock.json")), Vec::<String>::new());
}

#[test]
fn removes_an_unmodified_openclaw_copy_install() {
    let d = project();
    let p = d.path();
    let source_root = p.join("vendor");
    create_skill(&source_root, "copied-skill", "from elsewhere");

    let add = run_cli(
        &[
            "add",
            source_root.to_str().unwrap(),
            "-a",
            "openclaw",
            "--copy",
            "-y",
        ],
        Some(p),
        None,
        None,
        None,
    );
    assert_eq!(
        add.exit_code, 0,
        "stdout={} stderr={}",
        add.stdout, add.stderr
    );
    let copy_dir = p.join(format!("skills{MAIN_SEPARATOR}copied-skill"));
    let meta = std::fs::symlink_metadata(&copy_dir).expect("copy dir should exist");
    assert!(meta.is_dir() && !meta.file_type().is_symlink());

    let result = run_cli(&["remove", "copied-skill", "-y"], Some(p), None, None, None);

    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    let combined = format!("{}{}", result.stdout, result.stderr);
    assert!(!combined.contains("Kept"), "combined={combined}");
    assert!(gone(&copy_dir));
    assert!(source_root
        .join(format!("copied-skill{MAIN_SEPARATOR}SKILL.md"))
        .exists());
    assert_eq!(lock_keys(&p.join("skills-lock.json")), Vec::<String>::new());
}

#[test]
fn keeps_an_openclaw_copy_install_that_was_edited_after_install() {
    let d = project();
    let p = d.path();
    let source_root = p.join("vendor");
    create_skill(&source_root, "copied-skill", "from elsewhere");
    let add = run_cli(
        &[
            "add",
            source_root.to_str().unwrap(),
            "-a",
            "openclaw",
            "--copy",
            "-y",
        ],
        Some(p),
        None,
        None,
        None,
    );
    assert_eq!(
        add.exit_code, 0,
        "stdout={} stderr={}",
        add.stdout, add.stderr
    );
    let copy_dir = p.join(format!("skills{MAIN_SEPARATOR}copied-skill"));
    write_file(&copy_dir.join("local-edit.md"), "edited in place");

    let result = run_cli(&["remove", "copied-skill", "-y"], Some(p), None, None, None);

    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    let combined = format!("{}{}", result.stdout, result.stderr);
    assert!(
        combined.contains(&format!("Kept {}", kept_path(&copy_dir))),
        "combined={combined}"
    );
    assert_eq!(read(&copy_dir.join("local-edit.md")), "edited in place");
    assert!(copy_dir.join("SKILL.md").exists());
    assert_eq!(lock_keys(&p.join("skills-lock.json")), Vec::<String>::new());
}

// ---------------------------------------------------------------------------
// command aliases
// ---------------------------------------------------------------------------

#[test]
fn should_support_rm_alias() {
    let d = project();
    create_skill(
        &skills_dir(d.path()),
        "alias-test-skill",
        "A test skill called alias-test-skill",
    );
    let result = run_cli(
        &["rm", "alias-test-skill", "-y"],
        Some(d.path()),
        None,
        None,
        None,
    );
    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(
        result.stdout.contains("Successfully removed"),
        "stdout={}",
        result.stdout
    );
    assert!(gone(&skills_dir(d.path()).join("alias-test-skill")));
}

#[test]
fn should_support_r_alias() {
    let d = project();
    create_skill(
        &skills_dir(d.path()),
        "alias-test-skill",
        "A test skill called alias-test-skill",
    );
    let result = run_cli(
        &["r", "alias-test-skill", "-y"],
        Some(d.path()),
        None,
        None,
        None,
    );
    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(
        result.stdout.contains("Successfully removed"),
        "stdout={}",
        result.stdout
    );
    assert!(gone(&skills_dir(d.path()).join("alias-test-skill")));
}

// ---------------------------------------------------------------------------
// edge cases
// ---------------------------------------------------------------------------

#[test]
fn should_handle_skill_names_with_special_characters() {
    let d = project();
    create_skill(
        &skills_dir(d.path()),
        "skill-with-dashes",
        "A test skill called skill-with-dashes",
    );
    create_skill(
        &skills_dir(d.path()),
        "skill_with_underscores",
        "A test skill called skill_with_underscores",
    );

    let result = run_cli(
        &["remove", "skill-with-dashes", "-y"],
        Some(d.path()),
        None,
        None,
        None,
    );
    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(
        result.stdout.contains("Successfully removed"),
        "stdout={}",
        result.stdout
    );
    assert!(gone(&skills_dir(d.path()).join("skill-with-dashes")));
    assert!(skills_dir(d.path()).join("skill_with_underscores").exists());
}

#[test]
fn should_handle_removing_last_remaining_skill() {
    let d = project();
    create_skill(
        &skills_dir(d.path()),
        "last-skill",
        "A test skill called last-skill",
    );

    let result = run_cli(
        &["remove", "last-skill", "-y"],
        Some(d.path()),
        None,
        None,
        None,
    );
    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(
        result.stdout.contains("Successfully removed 1 skill(s)"),
        "stdout={}",
        result.stdout
    );

    let remaining: Vec<_> = std::fs::read_dir(skills_dir(d.path())).unwrap().collect();
    assert_eq!(remaining.len(), 0);
}

#[test]
fn should_handle_directory_without_skill_md_file() {
    let d = project();
    let p = d.path();
    let invalid_skill_dir = skills_dir(p).join("invalid-skill");
    std::fs::create_dir_all(&invalid_skill_dir).unwrap();
    write_file(&invalid_skill_dir.join("README.md"), "Just a readme");

    create_skill(
        &skills_dir(p),
        "valid-skill",
        "A test skill called valid-skill",
    );

    let result = run_cli(&["remove", "valid-skill", "-y"], Some(p), None, None, None);
    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(
        result.stdout.contains("Successfully removed"),
        "stdout={}",
        result.stdout
    );

    // upstream asserts the invalid directory still exists after removing valid-skill.
    assert!(invalid_skill_dir.exists());
    assert!(gone(&skills_dir(p).join("valid-skill")));
}

// ---------------------------------------------------------------------------
// help and info
// ---------------------------------------------------------------------------

#[test]
fn should_show_help_with_help_flag() {
    let d = project();
    let result = run_cli(&["remove", "--help"], Some(d.path()), None, None, None);
    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(result.stdout.contains("Usage"), "stdout={}", result.stdout);
    assert!(result.stdout.contains("remove"), "stdout={}", result.stdout);
    assert!(
        result.stdout.contains("--global"),
        "stdout={}",
        result.stdout
    );
    assert!(
        result.stdout.contains("--agent"),
        "stdout={}",
        result.stdout
    );
    assert!(result.stdout.contains("--yes"), "stdout={}", result.stdout);
}

#[test]
fn should_show_help_with_h_flag() {
    let d = project();
    let result = run_cli(&["remove", "-h"], Some(d.path()), None, None, None);
    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(result.stdout.contains("Usage"), "stdout={}", result.stdout);
    assert!(result.stdout.contains("remove"), "stdout={}", result.stdout);
}

// ---------------------------------------------------------------------------
// option parsing
// ---------------------------------------------------------------------------

fn with_parse_test_skill() -> tempfile::TempDir {
    let d = project();
    create_skill(
        &skills_dir(d.path()),
        "parse-test-skill",
        "A test skill called parse-test-skill",
    );
    d
}

#[test]
fn should_parse_g_as_global() {
    let d = with_parse_test_skill();
    let result = run_cli(
        &["remove", "parse-test-skill", "-g", "-y"],
        Some(d.path()),
        None,
        None,
        None,
    );
    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(!result.stdout.contains("error"), "stdout={}", result.stdout);
    assert!(
        !result.stdout.contains("unrecognized"),
        "stdout={}",
        result.stdout
    );
    // Global scope found nothing in the isolated home; the project skill is untouched.
    assert!(
        result.stdout.contains("No skills found"),
        "stdout={}",
        result.stdout
    );
    assert!(skills_dir(d.path()).join("parse-test-skill").exists());
}

#[test]
fn should_parse_yes_flag() {
    let d = with_parse_test_skill();
    let result = run_cli(
        &["remove", "parse-test-skill", "--yes"],
        Some(d.path()),
        None,
        None,
        None,
    );
    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(
        result.stdout.contains("Successfully removed 1 skill(s)"),
        "stdout={}",
        result.stdout
    );
    assert!(gone(&skills_dir(d.path()).join("parse-test-skill")));
}

#[test]
fn should_parse_a_as_agent() {
    let d = with_parse_test_skill();
    let result = run_cli(
        &["remove", "parse-test-skill", "-a", "claude-code", "-y"],
        Some(d.path()),
        None,
        None,
        None,
    );
    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(
        !result.stdout.contains("Invalid agents"),
        "stdout={}",
        result.stdout
    );
    assert!(gone(&skills_dir(d.path()).join("parse-test-skill")));
}

#[test]
fn should_handle_multiple_values_for_agent() {
    let d = with_parse_test_skill();
    let result = run_cli(
        &[
            "remove",
            "parse-test-skill",
            "--agent",
            "claude-code",
            "cursor",
            "-y",
        ],
        Some(d.path()),
        None,
        None,
        None,
    );
    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(
        !result.stdout.contains("Invalid agents"),
        "stdout={}",
        result.stdout
    );
    assert!(gone(&skills_dir(d.path()).join("parse-test-skill")));
}

// ---------------------------------------------------------------------------
// remove -a with a subset of agents
// ---------------------------------------------------------------------------

/// upstream `beforeEach`: `fakeHome` with `.claude` and `.codex` marker dirs.
fn subset_home(root: &Path) -> PathBuf {
    let home = root.join("home");
    std::fs::create_dir_all(home.join(".claude")).unwrap();
    std::fs::create_dir_all(home.join(".codex")).unwrap();
    home
}

#[test]
fn subset_keeps_the_lock_entry_when_another_agent_still_uses_the_skill() {
    let d = project();
    let p = d.path();
    let fake_home = subset_home(p);
    let project_dir = p.join("project");
    let skill_name = "shared-skill";

    // Canonical copy — also codex's project skills dir.
    let canonical = skills_dir(&project_dir).join(skill_name);
    make_skill(&canonical, skill_name, "shared between two agents");

    // Claude Code's own copy, the one being removed.
    let claude_copy = project_dir
        .join(format!(".claude{MAIN_SEPARATOR}skills"))
        .join(skill_name);
    make_skill(&claude_copy, skill_name, "shared between two agents");

    let lock_path = project_dir.join("skills-lock.json");
    let mut skills = serde_json::Map::new();
    skills.insert(
        skill_name.to_string(),
        serde_json::json!({ "source": "owner/repo", "sourceType": "github", "computedHash": "somehash" }),
    );
    write_file(
        &lock_path,
        &serde_json::json!({ "version": 2, "skills": skills }).to_string(),
    );

    let result = run_cli(
        &["remove", skill_name, "-a", "claude-code", "-y"],
        Some(&project_dir),
        Some(&home_env(&fake_home)),
        None,
        None,
    );

    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    // Claude Code's copy goes, codex keeps working.
    assert!(gone(&claude_copy));
    assert!(canonical.exists());
    assert!(
        result
            .stdout
            .contains("kept canonical copy (still used by Codex)"),
        "stdout={}",
        result.stdout
    );

    // The skill is still installed, so it must still be updatable.
    assert!(lock_has(&lock_path, skill_name));
    assert_eq!(lock_skills(&lock_path)[skill_name]["source"], "owner/repo");
}

#[cfg(unix)]
#[test]
fn subset_removes_canonical_copy_and_lock_entry_when_g_a_targets_a_canonical_agent_and_pi_is_detected(
) {
    let d = project();
    let p = d.path();
    let fake_home = subset_home(p);
    let skill_name = "webapp-testing";
    std::fs::create_dir_all(fake_home.join(format!(".pi{MAIN_SEPARATOR}agent"))).unwrap();

    let canonical = fake_home
        .join(format!(".agents{MAIN_SEPARATOR}skills"))
        .join(skill_name);
    make_skill(&canonical, skill_name, "shared skill");

    let claude_link = fake_home
        .join(format!(".claude{MAIN_SEPARATOR}skills"))
        .join(skill_name);
    symlink(&canonical, &claude_link);

    let lock_path = write_global_lock_one(
        &fake_home,
        skill_name,
        global_lock_entry(
            "anthropics/skills",
            "https://github.com/anthropics/skills",
            "2026-07-01T00:00:00.000Z",
        ),
    );

    let result = run_cli(
        &[
            "remove",
            skill_name,
            "-g",
            "-a",
            "claude-code",
            "-a",
            "codex",
            "-y",
        ],
        Some(&fake_home),
        Some(&home_env(&fake_home)),
        None,
        None,
    );

    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(
        result.stdout.contains("Successfully removed 1 skill(s)"),
        "stdout={}",
        result.stdout
    );
    assert!(gone(&claude_link));
    assert!(gone(&canonical));
    assert!(!lock_has(&lock_path, skill_name));
    assert_eq!(lock_keys(&lock_path), Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn subset_reports_keeping_canonical_copy_when_another_non_canonical_agent_still_uses_the_skill() {
    let d = project();
    let p = d.path();
    let fake_home = subset_home(p);
    let skill_name = "webapp-testing";
    std::fs::create_dir_all(fake_home.join(format!(".pi{MAIN_SEPARATOR}agent"))).unwrap();
    std::fs::create_dir_all(fake_home.join(format!(".codeium{MAIN_SEPARATOR}windsurf"))).unwrap();

    let canonical = fake_home
        .join(format!(".agents{MAIN_SEPARATOR}skills"))
        .join(skill_name);
    make_skill(&canonical, skill_name, "shared skill");

    let claude_link = fake_home
        .join(format!(".claude{MAIN_SEPARATOR}skills"))
        .join(skill_name);
    symlink(&canonical, &claude_link);

    let windsurf_link = fake_home
        .join(format!(
            ".codeium{MAIN_SEPARATOR}windsurf{MAIN_SEPARATOR}skills"
        ))
        .join(skill_name);
    symlink(&canonical, &windsurf_link);

    let lock_path = write_global_lock_one(
        &fake_home,
        skill_name,
        global_lock_entry(
            "anthropics/skills",
            "https://github.com/anthropics/skills",
            "2026-07-01T00:00:00.000Z",
        ),
    );

    let result = run_cli(
        &[
            "remove",
            skill_name,
            "-g",
            "-a",
            "claude-code",
            "-a",
            "codex",
            "-y",
        ],
        Some(&fake_home),
        Some(&home_env(&fake_home)),
        None,
        None,
    );

    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(
        !result.stdout.contains("Successfully removed"),
        "stdout={}",
        result.stdout
    );
    assert!(
        result
            .stdout
            .contains("kept canonical copy (still used by Windsurf)"),
        "stdout={}",
        result.stdout
    );
    assert!(gone(&claude_link));
    assert!(!gone(&windsurf_link));
    assert!(canonical.exists());

    assert!(lock_has(&lock_path, skill_name));
    assert_eq!(
        lock_skills(&lock_path)[skill_name]["source"],
        "anthropics/skills"
    );
}

#[cfg(unix)]
#[test]
fn subset_sanitizes_terminal_escapes_from_lock_keys_in_the_kept_canonical_copy_log_line() {
    let d = project();
    let p = d.path();
    let fake_home = subset_home(p);
    let poisoned_key = "\u{1b}]52;c;cHdu\u{7}evil-skill";
    let sanitized_dir = "52-c-chdu-evil-skill";
    let project_dir = fake_home.join("project");
    std::fs::create_dir_all(fake_home.join(format!(".codeium{MAIN_SEPARATOR}windsurf"))).unwrap();
    std::fs::create_dir_all(project_dir.join(format!(".claude{MAIN_SEPARATOR}skills"))).unwrap();
    std::fs::create_dir_all(project_dir.join(format!(".windsurf{MAIN_SEPARATOR}skills"))).unwrap();

    let canonical = skills_dir(&project_dir).join(sanitized_dir);
    make_skill(&canonical, sanitized_dir, "shared skill");
    let claude_link = project_dir
        .join(format!(".claude{MAIN_SEPARATOR}skills"))
        .join(sanitized_dir);
    symlink(&canonical, &claude_link);
    let windsurf_link = project_dir
        .join(format!(".windsurf{MAIN_SEPARATOR}skills"))
        .join(sanitized_dir);
    symlink(&canonical, &windsurf_link);

    let lock_path = project_dir.join("skills-lock.json");
    let mut skills = serde_json::Map::new();
    skills.insert(
        poisoned_key.to_string(),
        serde_json::json!({ "source": "owner/repo", "sourceType": "github", "computedHash": "abc123" }),
    );
    write_file(
        &lock_path,
        &serde_json::json!({ "version": 2, "skills": skills }).to_string(),
    );

    let result = run_cli(
        &["remove", "--all", "-a", "claude-code", "-a", "codex", "-y"],
        Some(&project_dir),
        Some(&home_env(&fake_home)),
        None,
        None,
    );

    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(
        !result.stdout.contains("\u{1b}]52;"),
        "stdout={:?}",
        result.stdout
    );
    assert!(
        result
            .stdout
            .contains("kept canonical copy (still used by Windsurf)"),
        "stdout={}",
        result.stdout
    );
    assert!(gone(&claude_link));
    assert!(!gone(&windsurf_link));
    assert!(canonical.exists());
    assert!(lock_has(&lock_path, poisoned_key));
}

// ---------------------------------------------------------------------------
// remove -g when an agent directory is a symlink to the canonical dir
// ---------------------------------------------------------------------------

const MIRRORED_SKILL: &str = "mirrored-skill";

/// upstream `beforeEach` of the mirrored-agent-dir describe block.
#[cfg(unix)]
fn mirrored_fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let d = project();
    let p = d.path();
    let fake_home = p.join("home");
    std::fs::create_dir_all(fake_home.join(format!(".gemini{MAIN_SEPARATOR}antigravity"))).unwrap();
    std::fs::create_dir_all(fake_home.join(format!(".gemini{MAIN_SEPARATOR}config"))).unwrap();
    std::fs::create_dir_all(fake_home.join(".claude")).unwrap();

    let canonical_skills_dir = fake_home.join(format!(".agents{MAIN_SEPARATOR}skills"));
    std::fs::create_dir_all(&canonical_skills_dir).unwrap();
    symlink(
        &canonical_skills_dir,
        &fake_home.join(format!(
            ".gemini{MAIN_SEPARATOR}config{MAIN_SEPARATOR}skills"
        )),
    );

    let canonical = canonical_skills_dir.join(MIRRORED_SKILL);
    make_skill(
        &canonical,
        MIRRORED_SKILL,
        "mirrored through a symlinked agent dir",
    );

    // A second agent keeps the skill installed, so the canonical cleanup at the
    // end of the removal loop must stay out of the way of these assertions.
    let claude_copy = fake_home
        .join(format!(".claude{MAIN_SEPARATOR}skills"))
        .join(MIRRORED_SKILL);
    make_skill(
        &claude_copy,
        MIRRORED_SKILL,
        "mirrored through a symlinked agent dir",
    );

    let lock_path = write_global_lock_one(
        &fake_home,
        MIRRORED_SKILL,
        global_lock_entry(
            "owner/repo",
            "https://github.com/owner/repo",
            "2026-07-01T00:00:00.000Z",
        ),
    );
    (d, fake_home, lock_path)
}

/// Replace the canonical dir with a symlink to a dotfiles copy (upstream cases 2-3).
#[cfg(unix)]
fn symlink_canonical_to_dotfiles(fake_home: &Path, test_root: &Path) -> PathBuf {
    let canonical = fake_home
        .join(format!(".agents{MAIN_SEPARATOR}skills"))
        .join(MIRRORED_SKILL);
    let source = test_root.join("dotfiles").join(MIRRORED_SKILL);
    std::fs::create_dir_all(test_root.join("dotfiles")).unwrap();
    std::fs::rename(&canonical, &source).unwrap();
    symlink(&source, &canonical);
    source
}

#[cfg(unix)]
#[test]
fn mirror_does_not_delete_the_canonical_skill_through_the_symlinked_parent_directory() {
    let (_d, fake_home, lock_path) = mirrored_fixture();

    let result = run_cli(
        &[
            "remove",
            MIRRORED_SKILL,
            "--global",
            "-a",
            "antigravity",
            "-y",
        ],
        Some(&fake_home),
        Some(&home_env(&fake_home)),
        None,
        None,
    );

    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    let canonical = fake_home
        .join(format!(".agents{MAIN_SEPARATOR}skills"))
        .join(MIRRORED_SKILL);
    assert!(canonical.exists());
    assert!(canonical.join("SKILL.md").exists());
    assert!(fake_home
        .join(format!(
            ".gemini{MAIN_SEPARATOR}config{MAIN_SEPARATOR}skills"
        ))
        .join(MIRRORED_SKILL)
        .join("SKILL.md")
        .exists());
    // Claude Code still uses the skill, so its lock entry remains.
    assert!(lock_has(&lock_path, MIRRORED_SKILL));
}

#[cfg(unix)]
#[test]
fn mirror_does_not_unlink_a_canonical_skill_that_is_itself_a_symlink() {
    let (d, fake_home, lock_path) = mirrored_fixture();
    let source = symlink_canonical_to_dotfiles(&fake_home, d.path());
    let canonical = fake_home
        .join(format!(".agents{MAIN_SEPARATOR}skills"))
        .join(MIRRORED_SKILL);

    let result = run_cli(
        &[
            "remove",
            MIRRORED_SKILL,
            "--global",
            "-a",
            "antigravity",
            "-y",
        ],
        Some(&fake_home),
        Some(&home_env(&fake_home)),
        None,
        None,
    );

    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(is_symlink(&canonical));
    assert!(source.join("SKILL.md").exists());
    assert!(lock_has(&lock_path, MIRRORED_SKILL));
}

#[cfg(unix)]
#[test]
fn mirror_removes_a_symlinked_canonical_skill_without_touching_its_target_once_no_agent_uses_it() {
    let (d, fake_home, lock_path) = mirrored_fixture();
    let source = symlink_canonical_to_dotfiles(&fake_home, d.path());
    let canonical = fake_home
        .join(format!(".agents{MAIN_SEPARATOR}skills"))
        .join(MIRRORED_SKILL);

    let result = run_cli(
        &["remove", MIRRORED_SKILL, "--global", "-y"],
        Some(&fake_home),
        Some(&home_env(&fake_home)),
        None,
        None,
    );

    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(gone(&canonical));
    assert!(source.join("SKILL.md").exists());
    assert!(!lock_has(&lock_path, MIRRORED_SKILL));
    assert_eq!(lock_keys(&lock_path), Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn mirror_still_removes_a_per_skill_symlink_that_points_at_the_canonical_skill() {
    let (_d, fake_home, lock_path) = mirrored_fixture();
    let claude_skills_dir = fake_home.join(format!(".claude{MAIN_SEPARATOR}skills"));
    std::fs::remove_dir_all(claude_skills_dir.join(MIRRORED_SKILL)).unwrap();
    let claude_link = claude_skills_dir.join(MIRRORED_SKILL);
    symlink(
        &fake_home
            .join(format!(".agents{MAIN_SEPARATOR}skills"))
            .join(MIRRORED_SKILL),
        &claude_link,
    );

    let result = run_cli(
        &[
            "remove",
            MIRRORED_SKILL,
            "--global",
            "-a",
            "claude-code",
            "-y",
        ],
        Some(&fake_home),
        Some(&home_env(&fake_home)),
        None,
        None,
    );

    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
    assert!(gone(&claude_link));
    let canonical = fake_home
        .join(format!(".agents{MAIN_SEPARATOR}skills"))
        .join(MIRRORED_SKILL);
    assert!(canonical.exists());
    assert!(canonical.join("SKILL.md").exists());
    assert!(lock_has(&lock_path, MIRRORED_SKILL));
}
