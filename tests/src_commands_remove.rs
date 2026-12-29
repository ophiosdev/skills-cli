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
fn run_remove(dir: &Path, args: &[&str]) -> CliResult {
    run_cli(args, Some(dir), None, None, None)
}

fn run_remove_with_input(dir: &Path, args: &[&str], input: &str) -> CliResult {
    run_cli_with_input(args, input, Some(dir), None)
}

fn write_stale_lock(dir: &Path) -> PathBuf {
    let lock_path = dir.join("skills-lock.json");
    write_file(
        &lock_path,
        r#"{"version":2,"skills":{"stale-skill":{"source":"some-source","sourceType":"github","computedHash":"somehash"}}}"#,
    );
    lock_path
}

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
    let result = run_remove(d.path(), &["remove", "-y"]);
    assert_ok(&result);
    assert_stdout_contains(&result, "No skills found");
    assert_stdout_contains(&result, "to remove");
}

#[test]
fn should_show_error_for_non_existent_skill_name_when_none_installed() {
    let d = project();
    let result = run_remove(d.path(), &["remove", "non-existent-skill", "-y"]);
    assert_exit1(&result);
    assert_stdout_contains(&result, "No matching skills found for: non-existent-skill");
}

#[test]
fn should_clean_stale_lock_entry_even_when_no_skills_are_installed_on_disk() {
    let d = project();
    let lock_path = write_stale_lock(d.path());

    let result = run_remove(d.path(), &["remove", "stale-skill", "-y"]);

    assert_ok(&result);
    assert_stdout_contains(&result, "◆  Removed ");
    assert!(!lock_has(&lock_path, "stale-skill"));
    assert_eq!(lock_keys(&lock_path), Vec::<String>::new());
}

#[test]
fn should_clean_all_stale_lock_entries_with_all() {
    let d = project();
    let lock_path = write_stale_lock(d.path());

    let result = run_remove(d.path(), &["remove", "--all", "-y"]);

    assert_ok(&result);
    assert_stdout_contains(&result, "◆  Removed ");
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

    let removed = run_remove(d.path(), &["remove", "--all", "--quiet"]);
    assert_ok(&removed);
    assert_eq!(removed.stdout, "");
    assert_stderr_contains(&removed, "SKILLS_REMOVE_UNTRACKED_SKIPPED");
    assert!(
        removed
            .stderr
            .contains("Skipped 1 untracked skill(s) not recorded in the lock file: personal"),
        "stderr={}",
        removed.stderr
    );
    assert!(gone(&skills_dir(d.path()).join("managed")));
    assert!(skills_dir(d.path()).join("personal").exists());

    let failed = run_remove(d.path(), &["remove", "personal", "--all", "-q"]);
    assert_eq!(failed.exit_code, 1);
    assert_eq!(failed.stdout, "");
    assert_stderr_contains(&failed, "SKILLS_REMOVE_ALL_WITH_NAMES");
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
    let result = run_remove(d.path(), &["remove", "missing", "--quiet", "-y"]);

    assert_exit1(&result);
    assert_eq!(result.stdout, "");
    assert_stderr_contains(&result, "SKILLS_NO_MATCHING_SKILLS");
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

    let result = run_remove_with_input(d.path(), &["remove", "managed", "--quiet"], "n");

    assert_ok(&result);
    assert_stdout_contains(&result, "Remove 1 skill?");
    assert_stderr_contains(&result, "managed");
    assert_stderr_contains(&result, "Skills to remove:");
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
    let result = run_remove(d.path(), &["remove", "skill-one", "-y"]);

    assert_ok(&result);
    assert_stdout_contains(&result, "Removed 1 skill");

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
    let result = run_remove(d.path(), &["remove", "--dry-run", "skill-one", "-y"]);

    assert_eq!(result.exit_code, 1);
    assert_stderr_contains(&result, "Unknown option: --dry-run");
    assert!(skills_dir(d.path()).join("skill-one").exists());
    assert!(skills_dir(d.path()).join("skill-two").exists());
    assert!(skills_dir(d.path()).join("skill-three").exists());
}

#[cfg(unix)]
#[test]
fn should_remove_multiple_skills_by_name() {
    let d = with_installed_skills();
    let result = run_remove(d.path(), &["remove", "skill-one", "skill-two", "-y"]);

    assert_ok(&result);
    assert_stdout_contains(&result, "Removed 2 skills");

    assert!(gone(&skills_dir(d.path()).join("skill-one")));
    assert!(gone(&skills_dir(d.path()).join("skill-two")));
    assert!(skills_dir(d.path()).join("skill-three").exists());
}

#[cfg(unix)]
#[test]
fn should_remove_all_skills_with_all_flag() {
    let d = with_installed_skills();
    write_project_lock(d.path(), &["skill-one", "skill-two", "skill-three"]);
    let result = run_remove(d.path(), &["remove", "--all", "-y"]);

    assert_ok(&result);
    assert_stdout_contains(&result, "Removed 3 skills");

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
    let result = run_remove(d.path(), &["remove", "--skill", "skill-one", "--all", "-y"]);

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
    let result = run_remove(d.path(), &["remove", "--skill", "skill-two", "-y"]);

    assert_ok(&result);
    assert_stdout_contains(&result, "◆  Removed ");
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
    assert_stdout_contains(&listed, "linked-pet");

    let result = run_remove(p, &["remove", "linked-pet", "-y"]);

    assert_ok(&result);
    assert_stdout_contains(&result, "Removed 1 skill");
    assert!(gone(&skill_link));
    assert!(gone(&claude_link));
    // Only the links go; the directory they pointed at is left untouched.
    assert!(read(&source_dir.join("SKILL.md")).contains("name: linked-pet"));

    let listed_after = run_cli(&["list", "--json"], Some(p), None, None, None);
    assert_stdout_not_contains(&listed_after, "linked-pet");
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

    let result = run_remove(p, &["remove", "--all", "-y"]);

    assert_ok(&result);
    // skill-one..three from the fixture plus the linked one.
    assert_stdout_contains(&result, "Removed 4 skills");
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

    let result = run_remove(p, &["remove", "not-a-skill", "-y"]);

    assert_exit1(&result);
    assert_stdout_contains(&result, "No matching skills");
    assert!(is_symlink(&link));
    assert!(target_dir.join("README.md").exists());
}

#[cfg(unix)]
#[test]
fn should_show_error_for_non_existent_skill_name_when_skills_exist() {
    let d = with_installed_skills();
    let result = run_remove(d.path(), &["remove", "non-existent", "-y"]);

    assert_exit1(&result);
    assert_stdout_contains(&result, "No matching skills");
    assert!(skills_dir(d.path()).join("skill-one").exists());
    assert!(skills_dir(d.path()).join("skill-two").exists());
    assert!(skills_dir(d.path()).join("skill-three").exists());
}

#[cfg(unix)]
#[test]
fn should_remove_skill_that_is_missing_from_disk_but_exists_in_local_lock_file() {
    let d = with_installed_skills();
    let lock_path = write_stale_lock(d.path());

    let result = run_remove(d.path(), &["remove", "stale-skill", "-y"]);

    assert_ok(&result);
    assert_stdout_contains(&result, "Removed 1 skill");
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

    let result = run_remove(p, &["remove", "ce:review", "-y"]);

    assert_ok(&result);
    assert_stdout_contains(&result, "◆  Removed ");
    assert!(gone(&skills_dir(p).join("ce-review")));
    assert!(!lock_has(&lock_path, "ce:review"));
    assert_eq!(lock_keys(&lock_path), Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn should_be_case_insensitive_when_matching_skill_names() {
    let d = with_installed_skills();
    let result = run_remove(d.path(), &["remove", "SKILL-ONE", "-y"]);

    assert_ok(&result);
    assert_stdout_contains(&result, "◆  Removed ");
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

    let result = run_remove(p, &["remove", "mattpocock/skills", "-y"]);

    assert_ok(&result);
    assert_stdout_contains(&result, "Removed 2 skills");
    assert!(gone(&skills_dir(p).join("skill-one")));
    assert!(gone(&skills_dir(p).join("skill-two")));
    assert!(skills_dir(p).join("skill-three").exists());
    assert_eq!(lock_keys(&lock_path), vec!["skill-three".to_string()]);
}

#[cfg(unix)]
#[test]
fn should_remove_only_the_specified_skill_and_leave_others() {
    let d = with_installed_skills();
    let result = run_remove(d.path(), &["remove", "skill-two", "-y"]);

    assert_ok(&result);
    assert!(gone(&skills_dir(d.path()).join("skill-two")));
    assert!(skills_dir(d.path()).join("skill-one").exists());
    assert!(skills_dir(d.path()).join("skill-three").exists());
}

#[cfg(unix)]
#[test]
fn should_list_skills_to_remove_before_confirmation() {
    let d = with_installed_skills();
    // Answer 'n' to cancel the confirmation prompt.
    let result = run_remove_with_input(d.path(), &["remove", "skill-one", "skill-two"], "n");

    assert_ok(&result);
    assert_stdout_contains(&result, "Skills to remove");
    assert_stdout_contains(&result, "skill-one");
    assert_stdout_contains(&result, "skill-two");
    assert_stdout_contains(&result, "Remove 2 skills?");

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
    let result = run_remove(
        d.path(),
        &["remove", "test-skill", "--agent", "invalid-agent", "-y"],
    );

    assert_eq!(result.exit_code, 1);
    assert_stdout_contains(&result, "Invalid agents");
    assert_stdout_contains(&result, "invalid-agent");
    assert_stdout_contains(&result, "Valid agents");
    assert!(skills_dir(d.path()).join("test-skill").exists());
}

#[test]
fn should_accept_valid_agent_names() {
    let d = with_agent_filtering_fixture();
    let result = run_remove(
        d.path(),
        &["remove", "test-skill", "--agent", "claude-code", "-y"],
    );

    assert_ok(&result);
    assert_stdout_not_contains(&result, "Invalid agents");
    assert!(gone(&skills_dir(d.path()).join("test-skill")));
}

#[test]
fn should_accept_multiple_agent_names() {
    let d = with_agent_filtering_fixture();
    let result = run_remove(
        d.path(),
        &[
            "remove",
            "test-skill",
            "--agent",
            "claude-code",
            "cursor",
            "-y",
        ],
    );

    assert_ok(&result);
    assert_stdout_not_contains(&result, "Invalid agents");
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

    assert_ok(&result);
    assert_stdout_contains(&result, "◆  Removed ");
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

    assert_ok(&result);
    assert_stdout_contains(&result, "◆  Removed ");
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
    assert_stdout_contains(&result, "skills remove grilling -g");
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

    assert_ok(&result);
    assert_stdout_contains(&result, "Removed 1 skill");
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

    assert_exit1(&result);
    assert_stdout_contains(&result, "Found 1 installed skill");
    assert_stdout_contains(&result, "No matching skills found");
    assert_stdout_not_contains(&result, "◆  Removed ");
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

    let result = run_remove(p, &["remove", "broken-skill", "-y"]);

    assert_ok(&result);
    assert_stdout_contains(&result, "◆  Removed ");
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

    let result = run_remove(p, &["remove", "--all"]);

    assert_ok(&result);
    assert_stdout_contains(&result, "Found 1 installed skill");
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

    let result = run_remove(p, &["remove", "--all", "-y"]);

    assert_ok(&result);
    assert_stdout_contains(&result, "Removed 2 skills");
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

    let result = run_remove(d.path(), &["remove", "--all", "-y"]);

    assert_ok(&result);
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

    let result = run_remove(p, &["remove", "mine", "-y"]);

    assert_ok(&result);
    assert_stdout_contains(&result, "Removed 1 skill");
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

fn add_astrbot_copy(p: &Path, source_root: &Path) -> PathBuf {
    let add = run_cli(
        &[
            "add",
            source_root.to_str().unwrap(),
            "-a",
            "astrbot",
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
    p.join(format!(
        "data{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}copied-skill"
    ))
}

#[test]
fn removes_an_unmodified_astrbot_copy_install() {
    let d = project();
    let p = d.path();
    let source_root = p.join("vendor");
    create_skill(&source_root, "copied-skill", "from elsewhere");

    let copy_dir = add_astrbot_copy(p, &source_root);
    let meta = std::fs::symlink_metadata(&copy_dir).expect("copy dir should exist");
    assert!(meta.is_dir() && !meta.file_type().is_symlink());

    let result = run_remove(p, &["remove", "copied-skill", "-y"]);

    assert_ok(&result);
    let combined = format!("{}{}", result.stdout, result.stderr);
    assert!(!combined.contains("Kept"), "combined={combined}");
    assert!(gone(&copy_dir));
    assert!(source_root
        .join(format!("copied-skill{MAIN_SEPARATOR}SKILL.md"))
        .exists());
    assert_eq!(lock_keys(&p.join("skills-lock.json")), Vec::<String>::new());
}

#[test]
fn keeps_an_astrbot_copy_install_that_was_edited_after_install() {
    let d = project();
    let p = d.path();
    let source_root = p.join("vendor");
    create_skill(&source_root, "copied-skill", "from elsewhere");
    let copy_dir = add_astrbot_copy(p, &source_root);
    write_file(&copy_dir.join("local-edit.md"), "edited in place");

    let result = run_remove(p, &["remove", "copied-skill", "-y"]);

    assert_ok(&result);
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
    assert_ok(&result);
    assert_stdout_contains(&result, "◆  Removed ");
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
    assert_ok(&result);
    assert_stdout_contains(&result, "◆  Removed ");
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

    let result = run_remove(d.path(), &["remove", "skill-with-dashes", "-y"]);
    assert_ok(&result);
    assert_stdout_contains(&result, "◆  Removed ");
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

    let result = run_remove(d.path(), &["remove", "last-skill", "-y"]);
    assert_ok(&result);
    assert_stdout_contains(&result, "Removed 1 skill");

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

    let result = run_remove(p, &["remove", "valid-skill", "-y"]);
    assert_ok(&result);
    assert_stdout_contains(&result, "◆  Removed ");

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
    let result = run_remove(d.path(), &["remove", "--help"]);
    assert_ok(&result);
    assert_stdout_contains(&result, "Usage");
    assert_stdout_contains(&result, "remove");
    assert_stdout_contains(&result, "--global");
    assert_stdout_contains(&result, "--agent");
    assert_stdout_contains(&result, "--yes");
}

#[test]
fn should_show_help_with_h_flag() {
    let d = project();
    let result = run_remove(d.path(), &["remove", "-h"]);
    assert_ok(&result);
    assert_stdout_contains(&result, "Usage");
    assert_stdout_contains(&result, "remove");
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
    let result = run_remove(d.path(), &["remove", "parse-test-skill", "-g", "-y"]);
    assert_exit1(&result);
    assert_stdout_not_contains(&result, "error");
    assert_stdout_not_contains(&result, "unrecognized");
    // Global scope found nothing in the isolated home; the project skill is untouched.
    assert_stdout_contains(&result, "No matching skills found for: parse-test-skill");
    assert!(skills_dir(d.path()).join("parse-test-skill").exists());
}

#[test]
fn should_parse_yes_flag() {
    let d = with_parse_test_skill();
    let result = run_remove(d.path(), &["remove", "parse-test-skill", "--yes"]);
    assert_ok(&result);
    assert_stdout_contains(&result, "Removed 1 skill");
    assert!(gone(&skills_dir(d.path()).join("parse-test-skill")));
}

#[test]
fn should_parse_a_as_agent() {
    let d = with_parse_test_skill();
    let result = run_remove(
        d.path(),
        &["remove", "parse-test-skill", "-a", "claude-code", "-y"],
    );
    assert_ok(&result);
    assert_stdout_not_contains(&result, "Invalid agents");
    assert!(gone(&skills_dir(d.path()).join("parse-test-skill")));
}

#[test]
fn should_handle_multiple_values_for_agent() {
    let d = with_parse_test_skill();
    let result = run_remove(
        d.path(),
        &[
            "remove",
            "parse-test-skill",
            "--agent",
            "claude-code",
            "cursor",
            "-y",
        ],
    );
    assert_ok(&result);
    assert_stdout_not_contains(&result, "Invalid agents");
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

    assert_ok(&result);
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

    assert_ok(&result);
    assert_stdout_contains(&result, "Removed 1 skill");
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
    std::fs::create_dir_all(fake_home.join(".aider-desk")).unwrap();

    let canonical = fake_home
        .join(format!(".agents{MAIN_SEPARATOR}skills"))
        .join(skill_name);
    make_skill(&canonical, skill_name, "shared skill");

    let claude_link = fake_home
        .join(format!(".claude{MAIN_SEPARATOR}skills"))
        .join(skill_name);
    symlink(&canonical, &claude_link);

    let aider_link = fake_home
        .join(format!(".aider-desk{MAIN_SEPARATOR}skills"))
        .join(skill_name);
    symlink(&canonical, &aider_link);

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

    assert_ok(&result);
    assert_stdout_not_contains(&result, "◆  Removed ");
    assert!(
        result
            .stdout
            .contains("kept canonical copy (still used by AiderDesk)"),
        "stdout={}",
        result.stdout
    );
    assert!(gone(&claude_link));
    assert!(!gone(&aider_link));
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
    std::fs::create_dir_all(fake_home.join(".aider-desk")).unwrap();
    std::fs::create_dir_all(project_dir.join(format!(".claude{MAIN_SEPARATOR}skills"))).unwrap();
    std::fs::create_dir_all(project_dir.join(format!(".aider-desk{MAIN_SEPARATOR}skills")))
        .unwrap();

    let canonical = skills_dir(&project_dir).join(sanitized_dir);
    make_skill(&canonical, sanitized_dir, "shared skill");
    let claude_link = project_dir
        .join(format!(".claude{MAIN_SEPARATOR}skills"))
        .join(sanitized_dir);
    symlink(&canonical, &claude_link);
    let aider_link = project_dir
        .join(format!(".aider-desk{MAIN_SEPARATOR}skills"))
        .join(sanitized_dir);
    symlink(&canonical, &aider_link);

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

    assert_ok(&result);
    assert!(
        !result.stdout.contains("\u{1b}]52;"),
        "stdout={:?}",
        result.stdout
    );
    assert!(
        result
            .stdout
            .contains("kept canonical copy (still used by AiderDesk)"),
        "stdout={}",
        result.stdout
    );
    assert!(gone(&claude_link));
    assert!(!gone(&aider_link));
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

    assert_ok(&result);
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

    assert_ok(&result);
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

    assert_ok(&result);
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

    assert_ok(&result);
    assert!(gone(&claude_link));
    let canonical = fake_home
        .join(format!(".agents{MAIN_SEPARATOR}skills"))
        .join(MIRRORED_SKILL);
    assert!(canonical.exists());
    assert!(canonical.join("SKILL.md").exists());
    assert!(lock_has(&lock_path, MIRRORED_SKILL));
}

#[test]
fn remove_keeps_folder_and_lock_when_two_locked_names_share_a_folder() {
    let p = project();
    let dir = p.path();
    create_skill(&skills_dir(dir), "code-review", "Code review skill");
    create_skill(&skills_dir(dir), "other", "Other skill");
    write_project_lock(dir, &["Code Review", "code-review", "other"]);
    let lock = dir.join("skills-lock.json");
    let before = read(&lock);
    let file = skills_dir(dir).join(format!("code-review{MAIN_SEPARATOR}SKILL.md"));
    let installed = read(&file);

    for args in [
        vec!["remove", "other", "Code Review"],
        vec!["remove", "example/code-review"],
        vec!["remove", "--all"],
    ] {
        let mut full: Vec<&str> = args.clone();
        full.push("-y");
        let result = run_remove(dir, &full);
        assert_eq!(result.exit_code, 1, "{args:?}: {}", result.stdout);
        assert!(
            format!("{}{}", result.stdout, result.stderr).contains("SKILLS_INSTALL_NAME_COLLISION"),
            "{args:?}: {} {}",
            result.stdout,
            result.stderr
        );
        assert_eq!(read(&lock), before, "{args:?}");
        assert_eq!(read(&file), installed, "{args:?}");
        assert!(skills_dir(dir).join("other").exists(), "{args:?}");
    }

    let result = run_remove(dir, &["remove", "other", "-y"]);
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    assert_eq!(lock_keys(&lock), ["Code Review", "code-review"]);
}

#[test]
fn remove_keeps_skill_whose_folder_the_other_scope_lock_shares() {
    for (from_home, args) in [
        (true, vec!["Code Review"]),
        (true, vec!["code-review", "-g"]),
        (false, vec!["code-review", "-g"]),
    ] {
        let p = project();
        let dir = p.path();
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let env = env_of(&[
            ("HOME", home.to_str().unwrap()),
            ("USERPROFILE", home.to_str().unwrap()),
            ("XDG_STATE_HOME", ""),
        ]);
        for (name, extra) in [("Code Review", vec![]), ("code-review", vec!["-g"])] {
            let source = home.join(format!("sources{MAIN_SEPARATOR}{name}"));
            make_skill(&source, name, "A skill");
            let mut add_args: Vec<&str> = vec![
                "add",
                source.to_str().unwrap(),
                "-a",
                "claude-code",
                "--copy",
                "-y",
            ];
            add_args.extend(extra.iter());
            let add = run_cli(&add_args, Some(&home), Some(&env), None, None);
            assert_eq!(add.exit_code, 0, "{name}: {} {}", add.stdout, add.stderr);
        }
        let files = [
            home.join(format!(
                ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}code-review{MAIN_SEPARATOR}SKILL.md"
            )),
            home.join("skills-lock.json"),
            home.join(format!(".agents{MAIN_SEPARATOR}.skill-lock.json")),
        ];
        let before: Vec<String> = files.iter().map(|f| read(f)).collect();

        let mut remove_args: Vec<&str> = vec!["remove"];
        remove_args.extend(args.iter().copied());
        remove_args.push("-y");
        let cwd = if from_home {
            home.clone()
        } else {
            dir.to_path_buf()
        };
        let result = run_cli(&remove_args, Some(&cwd), Some(&env), None, None);
        assert_eq!(
            result.exit_code,
            1,
            "{args:?} from {}: {} {}",
            cwd.display(),
            result.stdout,
            result.stderr
        );
        assert!(
            format!("{}{}", result.stdout, result.stderr).contains("SKILLS_INSTALL_NAME_COLLISION"),
            "{args:?}: {} {}",
            result.stdout,
            result.stderr
        );
        let after: Vec<String> = files.iter().map(|f| read(f)).collect();
        assert_eq!(after, before, "{args:?}");
    }
}

#[cfg(unix)]
fn targeted_removal_setup(detected: bool) -> (tempfile::TempDir, PathBuf, PathBuf, String) {
    let d = project();
    let root = d.path().to_path_buf();
    let project_dir = root.join("project");
    let home = root.join("home");
    std::fs::create_dir_all(&project_dir).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    make_skill(&root.join("alpha"), "alpha", "Test alpha");
    if detected {
        std::fs::create_dir_all(home.join(".claude")).unwrap();
    }
    let env = env_of(&[("HOME", home.to_str().unwrap())]);
    let add = run_cli(
        &["add", "../alpha", "-a", "codex", "-a", "claude-code", "-y"],
        Some(&project_dir),
        Some(&env),
        None,
        None,
    );
    assert_eq!(add.exit_code, 0, "add: {} {}", add.stdout, add.stderr);
    let content = read(&root.join(format!("alpha{MAIN_SEPARATOR}SKILL.md")));
    (d, project_dir, home, content)
}

#[cfg(unix)]
#[test]
fn targeted_remove_keeps_claude_link_readable_detected_and_undetected() {
    for detected in [false, true] {
        let (_d, project_dir, _home, content) = targeted_removal_setup(detected);
        let canonical = skills_dir(&project_dir).join("alpha");
        let link = project_dir
            .join(format!(".claude{MAIN_SEPARATOR}skills"))
            .join("alpha");
        assert!(std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(read(&link.join("SKILL.md")), content);
        let entry = lock_skills(&project_dir.join("skills-lock.json"))["alpha"].clone();

        let env_home = _home.to_str().unwrap().to_string();
        let env = env_of(&[("HOME", &env_home)]);
        let result = run_cli(
            &["remove", "alpha", "-a", "codex", "-y"],
            Some(&project_dir),
            Some(&env),
            None,
            None,
        );
        assert_eq!(
            result.exit_code, 0,
            "detected={detected}: {}",
            result.stdout
        );
        assert!(std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(read(&link.join("SKILL.md")), content);
        assert_eq!(read(&canonical.join("SKILL.md")), content);
        assert_eq!(
            lock_skills(&project_dir.join("skills-lock.json"))["alpha"],
            entry
        );
    }
}

#[cfg(unix)]
#[test]
fn remove_keeps_skills_reached_through_undetected_agents_linked_dir() {
    let d = project();
    let root = d.path().to_path_buf();
    let project_dir = root.join("project");
    let home = root.join("home");
    std::fs::create_dir_all(&project_dir).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    make_skill(&root.join("alpha"), "alpha", "Test alpha");
    let shared = skills_dir(&project_dir);
    std::fs::create_dir_all(&shared).unwrap();
    std::fs::create_dir_all(project_dir.join(".claude")).unwrap();
    let dir = project_dir.join(format!(".claude{MAIN_SEPARATOR}skills"));
    symlink(&shared, &dir);

    let env = env_of(&[("HOME", home.to_str().unwrap())]);
    let add = run_cli(
        &["add", "../alpha", "-a", "codex", "-a", "claude-code", "-y"],
        Some(&project_dir),
        Some(&env),
        None,
        None,
    );
    assert_eq!(add.exit_code, 0, "add: {} {}", add.stdout, add.stderr);

    symlink(&root.join("alpha"), &shared.join("linked"));
    write_project_lock(&project_dir, &["alpha", "linked"]);
    let before = lock_skills(&project_dir.join("skills-lock.json"));
    let content = read(&root.join(format!("alpha{MAIN_SEPARATOR}SKILL.md")));
    assert!(!home.join(".claude").exists());
    assert_eq!(
        read(&dir.join(format!("alpha{MAIN_SEPARATOR}SKILL.md"))),
        content
    );

    let result = run_cli(
        &["remove", "alpha", "linked", "-a", "codex", "-y"],
        Some(&project_dir),
        Some(&env),
        None,
        None,
    );
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    assert_eq!(
        read(&dir.join(format!("alpha{MAIN_SEPARATOR}SKILL.md"))),
        content
    );
    assert_eq!(
        read(&dir.join(format!("linked{MAIN_SEPARATOR}SKILL.md"))),
        content
    );
    assert_eq!(lock_skills(&project_dir.join("skills-lock.json")), before);
}

#[cfg(unix)]
#[test]
fn remove_symlink_dotdot_keeps_shared_entry_only_when_used() {
    for used in [true, false] {
        let d = project();
        let root = d.path().to_path_buf();
        let project_dir = root.join("project");
        let other = root.join("other");
        let home = root.join("home");
        std::fs::create_dir_all(&project_dir).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        let canonical = create_skill(&skills_dir(&project_dir), "alpha", "Shared");
        create_skill(&skills_dir(&other), "alpha", "Independent");
        write_project_lock(&project_dir, &["alpha"]);

        let child = root
            .join(if used { "project" } else { "other" })
            .join("child");
        std::fs::create_dir_all(&child).unwrap();
        symlink(
            &child,
            &root
                .join(if used { "other" } else { "project" })
                .join("vendor"),
        );
        let dir = project_dir.join(format!(".claude{MAIN_SEPARATOR}skills"));
        std::fs::create_dir_all(&dir).unwrap();
        let base = if used { "../../../other" } else { "../.." };
        symlink(
            Path::new(&format!("{base}/vendor/../.agents/skills/alpha")),
            &dir.join("alpha"),
        );
        let before = read(&dir.join(format!("alpha{MAIN_SEPARATOR}SKILL.md")));
        assert!(
            before.contains(if used { "Shared" } else { "Independent" }),
            "used={used}: {before}"
        );

        let env = env_of(&[("HOME", home.to_str().unwrap())]);
        let result = run_cli(
            &["remove", "alpha", "-a", "codex", "-y"],
            Some(&project_dir),
            Some(&env),
            None,
            None,
        );
        assert_eq!(result.exit_code, 0, "used={used}: {}", result.stdout);
        assert_eq!(canonical.exists(), used, "used={used}");
        assert_eq!(
            lock_skills(&project_dir.join("skills-lock.json"))
                .get("alpha")
                .is_some(),
            used,
            "used={used}"
        );
        assert_eq!(
            read(&dir.join(format!("alpha{MAIN_SEPARATOR}SKILL.md"))),
            before
        );
    }
}

#[cfg(unix)]
#[test]
fn remove_cleans_up_last_use_with_independent_claude_entry() {
    for kind in ["directory", "unrelated link", "same external target"] {
        let d = project();
        let root = d.path().to_path_buf();
        let project_dir = root.join("project");
        let home = root.join("home");
        std::fs::create_dir_all(&project_dir).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        make_skill(&root.join("alpha"), "alpha", "Test alpha");
        let env = env_of(&[("HOME", home.to_str().unwrap())]);
        let add = run_cli(
            &["add", "../alpha", "-a", "codex", "-y"],
            Some(&project_dir),
            Some(&env),
            None,
            None,
        );
        assert_eq!(
            add.exit_code, 0,
            "add {kind}: {} {}",
            add.stdout, add.stderr
        );
        let canonical = skills_dir(&project_dir).join("alpha");
        assert!(canonical.is_dir());
        assert!(lock_skills(&project_dir.join("skills-lock.json"))
            .get("alpha")
            .is_some());

        let dir = project_dir.join(format!(".claude{MAIN_SEPARATOR}skills"));
        let other = dir.join("alpha");
        if kind == "directory" {
            create_skill(&dir, "alpha", "Independent");
        } else {
            if kind == "same external target" {
                std::fs::rename(&canonical, project_dir.join("backup")).unwrap();
                symlink(&root.join("alpha"), &canonical);
            }
            std::fs::create_dir_all(&dir).unwrap();
            symlink(&root.join("alpha"), &other);
        }
        let before = read(&other.join("SKILL.md"));

        let result = run_cli(
            &["remove", "alpha", "-a", "codex", "-y"],
            Some(&project_dir),
            Some(&env),
            None,
            None,
        );
        assert_eq!(result.exit_code, 0, "{kind}: {}", result.stdout);
        assert!(std::fs::symlink_metadata(&canonical).is_err(), "{kind}");
        assert!(
            lock_skills(&project_dir.join("skills-lock.json"))
                .get("alpha")
                .is_none(),
            "{kind}"
        );
        assert_eq!(
            std::fs::symlink_metadata(&other)
                .unwrap()
                .file_type()
                .is_symlink(),
            kind != "directory",
            "{kind}"
        );
        assert_eq!(read(&other.join("SKILL.md")), before, "{kind}");
    }
}

#[cfg(unix)]
#[test]
fn remove_json_prints_removed_missing_and_skipped_entries() {
    let d = with_installed_skills();
    let dir = d.path();
    write_project_lock(dir, &["skill-one"]);

    let result = run_remove(
        dir,
        &["remove", "skill-one", "no-such-skill", "--json", "-y"],
    );
    assert_eq!(result.exit_code, 1, "{}", result.stdout);
    let entries: Value = serde_json::from_str(&result.stdout).unwrap();
    let arr = entries.as_array().unwrap();
    assert_eq!(arr.len(), 2, "{entries}");
    assert_eq!(arr[0]["name"], "no-such-skill");
    assert_eq!(arr[0]["status"], "not_found");
    assert_eq!(
        arr[0]["error"],
        "No matching skills found for: no-such-skill"
    );
    assert_eq!(arr[0]["code"], "SKILLS_NO_MATCHING_SKILLS");
    assert_eq!(arr[1]["name"], "skill-one");
    assert_eq!(arr[1]["status"], "removed");
    assert_eq!(arr[1]["source"], "example/skill-one");
    assert_eq!(arr[1]["sourceType"], "github");
    assert!(
        arr[1]["path"].as_str().unwrap().contains("skill-one"),
        "{entries}"
    );
    assert_eq!(arr[1]["scope"], "project");
    let agents: Vec<&str> = arr[1]["agents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap())
        .collect();
    assert!(agents.contains(&"Claude Code"), "{agents:?}");
    assert_eq!(arr[1]["keptByAgents"], serde_json::json!([]));
    assert!(!skills_dir(dir).join("skill-one").exists());
    assert!(lock_keys(&dir.join("skills-lock.json")).is_empty());

    let all_result = run_remove(dir, &["remove", "--all", "--json"]);
    assert_eq!(all_result.exit_code, 0, "{}", all_result.stdout);
    let all_entries: Value = serde_json::from_str(&all_result.stdout).unwrap();
    assert_eq!(
        all_entries,
        serde_json::json!([
            {
                "name": "skill-three",
                "status": "skipped",
                "reason": "Not recorded in the lock file",
                "code": "SKILLS_REMOVE_UNTRACKED_SKIPPED",
            },
            {
                "name": "skill-two",
                "status": "skipped",
                "reason": "Not recorded in the lock file",
                "code": "SKILLS_REMOVE_UNTRACKED_SKIPPED",
            },
        ])
    );
    assert!(skills_dir(dir).join("skill-two").exists());
    assert!(skills_dir(dir).join("skill-three").exists());
}

#[cfg(unix)]
#[test]
fn remove_json_requires_yes_names_and_no_quiet() {
    let d = with_installed_skills();
    let dir = d.path();
    for (args, expected) in [
        (
            vec!["skill-one"],
            serde_json::json!({"status": "failed", "error": "The --json flag requires --yes (or --all) to run non-interactively."}),
        ),
        (
            vec!["-y"],
            serde_json::json!({"status": "failed", "error": "The --json flag requires skill names or --all."}),
        ),
        (
            vec!["skill-one", "-q"],
            serde_json::json!({"status": "failed", "error": "--quiet must be used without --json", "code": "SKILLS_INVALID_OPTION_VALUE"}),
        ),
    ] {
        let mut full: Vec<&str> = vec!["remove"];
        full.extend(args.iter().copied());
        full.push("--json");
        let result = run_remove(dir, &full);
        assert_eq!(result.exit_code, 1, "{args:?}: {}", result.stdout);
        let entries: Value = serde_json::from_str(&result.stdout)
            .unwrap_or_else(|e| panic!("{args:?}: stdout not JSON ({e}): {}", result.stdout));
        assert_eq!(entries, serde_json::json!([expected.clone()]), "{args:?}");
        if expected.get("code").is_some() {
            assert!(
                result.stderr.contains(expected["code"].as_str().unwrap()),
                "{args:?}: {}",
                result.stderr
            );
        }
    }
    assert!(skills_dir(dir).join("skill-one").exists());
}

// upstream #3221: exact lock keys and lock sources beat sanitized collisions.
#[test]
fn resolve_skills_to_remove_prefers_exact_keys_and_sources() {
    use skills::commands::remove::resolve_skills_to_remove;
    use std::collections::HashMap;

    let none: HashMap<String, Option<String>> = HashMap::new();
    assert_eq!(
        resolve_skills_to_remove(
            &["ce:review".to_string()],
            &["ce-review".to_string()],
            &["ce:review".to_string(), "ce-review".to_string()],
            &none,
        ),
        vec!["ce:review".to_string()]
    );
    assert_eq!(
        resolve_skills_to_remove(
            &["ce-review".to_string()],
            &["ce-review".to_string()],
            &["ce:review".to_string()],
            &none,
        ),
        vec!["ce:review".to_string()]
    );

    let mut by_key: HashMap<String, Option<String>> = HashMap::new();
    by_key.insert("acme-tools".to_string(), Some("other/repo".to_string()));
    by_key.insert("lint".to_string(), Some("acme/tools".to_string()));
    by_key.insert("fmt".to_string(), Some("acme/tools".to_string()));
    assert_eq!(
        resolve_skills_to_remove(
            &["acme/tools".to_string()],
            &[
                "acme-tools".to_string(),
                "lint".to_string(),
                "fmt".to_string()
            ],
            &[
                "acme-tools".to_string(),
                "lint".to_string(),
                "fmt".to_string()
            ],
            &by_key,
        ),
        vec!["lint".to_string(), "fmt".to_string()]
    );
}

#[test]
fn reports_names_that_are_not_installed_removes_the_others_and_exits_1() {
    let d = project();
    for name in ["skill-one", "skill-two"] {
        create_skill(&skills_dir(d.path()), name, "A test skill");
    }
    let partial = run_remove(d.path(), &["remove", "skill-one", "skil-two", "-y"]);
    assert_exit1(&partial);
    assert_stdout_contains(&partial, "No matching skills found for: skil-two");
    assert_stdout_contains(&partial, "Removed 1 skill");
    assert!(!skills_dir(d.path()).join("skill-one").exists());
    assert!(skills_dir(d.path()).join("skill-two").exists());

    let none = run_remove(d.path(), &["remove", "skil-two", "-y"]);
    assert_exit1(&none);
    assert_stdout_contains(&none, "No matching skills found for: skil-two");

    let empty_project = d.path().join("empty");
    std::fs::create_dir_all(&empty_project).unwrap();
    let empty = run_remove(&empty_project, &["remove", "skil-two", "-y"]);
    assert_exit1(&empty);
    assert_stdout_contains(&empty, "No matching skills found for: skil-two");
}
