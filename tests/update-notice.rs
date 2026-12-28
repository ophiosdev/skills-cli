//!
//! upstream mocks `readSkillLock` / `readLocalLock` and global `fetch` (GitHub
//! Trees API). The Rust `src` stub has no lock or fetch injection seam:
//! `count_outdated_skills` reads the real lock files (global:
//! `$XDG_STATE_HOME/skills/.skill-lock.json`, project:
//! `<cwd>/skills-lock.json`) and, for eligible GitHub entries, makes live
//! Trees API requests (`api.github.com`, or `https://$GH_HOST/api/v3`).
//!
//! Limits of this port, by design:
//! - The upstream exact-count cases ("counts global GitHub skills..." -> 2, with
//!   `exclude: ['b']` -> 1; "compares project skills..." -> 1; the
//!   rate-limit case) need a live Trees fetch, so they are not asserted
//!   live here. They are covered only at the gate / no-eligible-entry
//!   level below.
//! - `should_check_for_updates()` is false under `cargo test`: test
//!   stdout is piped, so stdin/stdout are not TTYs (upstream stubs `isTTY`).
//!   The positive interactive gate case cannot be ported without a TTY.
//!   `get_update_notice` therefore returns `Ok(None)` here regardless of
//!   lock contents, matching the upstream non-interactive / CI cases.
//!
//! The `count_outdated_skills` cases use fixtures whose eligible list is
//! empty (missing lock, non-GitHub entries, missing `skillPath`, missing
//! or non-Tree-SHA pins, excluded names), so the function can return
//! `Some(0)` before any request, plus invalid-lock fixtures -> `None`.
//! All env mutation is serialized on `ENV_LOCK` and restored on drop.
mod common;

use common::{Resp, TestServer};
use skills::utils::ci::is_ci;
use skills::utils::update_notice::{
    count_outdated_skills, get_update_notice, should_check_for_updates, UpdateNoticeOptions,
};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

const CI_VARS: &[&str] = &[
    "CI",
    "GITHUB_ACTIONS",
    "GITLAB_CI",
    "CIRCLECI",
    "TRAVIS",
    "BUILDKITE",
    "JENKINS_URL",
    "TEAMCITY_VERSION",
];

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct EnvGuard {
    _lock: MutexGuard<'static, ()>,
    saved: Vec<(String, Option<OsString>)>,
}

impl EnvGuard {
    fn new(vars: &[&str]) -> Self {
        let lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let saved = vars
            .iter()
            .map(|name| (name.to_string(), std::env::var_os(name)))
            .collect();
        Self { _lock: lock, saved }
    }

    fn set(&self, name: &str, value: &str) {
        std::env::set_var(name, value);
    }

    fn remove(&self, name: &str) {
        std::env::remove_var(name);
    }

    fn clear_ci(&self) {
        for name in CI_VARS {
            self.remove(name);
        }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (name, value) in &self.saved {
            match value {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
    }
}

/// Guard with `XDG_STATE_HOME` pointed at `state` and all CI vars cleared.
fn xdg_guard(state: &Path) -> EnvGuard {
    let mut vars = vec!["XDG_STATE_HOME"];
    vars.extend(CI_VARS.iter().copied());
    let guard = EnvGuard::new(&vars);
    guard.set("XDG_STATE_HOME", &state.to_string_lossy());
    guard.clear_ci();
    guard
}

fn sha(c: char) -> String {
    c.to_string().repeat(40)
}

fn options(cwd: Option<&Path>, exclude: &[&str]) -> UpdateNoticeOptions {
    UpdateNoticeOptions {
        cwd: cwd.map(Path::to_path_buf),
        exclude: exclude.iter().map(|name| name.to_string()).collect(),
    }
}

fn insert_opt(
    map: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    value: Option<&str>,
) {
    if let Some(value) = value {
        map.insert(
            key.to_string(),
            serde_json::Value::String(value.to_string()),
        );
    }
}

/// upstream `globalEntry`, with selectable source type / skill path.
fn global_entry(
    name: &str,
    hash: &str,
    source_type: &str,
    skill_path: Option<&str>,
) -> serde_json::Value {
    let mut entry = serde_json::json!({
        "source": "owner/repo",
        "sourceType": source_type,
        "sourceUrl": "https://github.com/owner/repo",
        "skillFolderHash": hash,
        "installedAt": "",
        "updatedAt": "",
    });
    // `skill_path` is present-shaped (`Some(_)`) or absent (`None`).
    if skill_path.is_some() {
        insert_opt(
            entry.as_object_mut().unwrap(),
            "skillPath",
            Some(&format!("skills/{name}/SKILL.md")),
        );
    }
    entry
}

/// upstream project entry, with selectable commit.
fn project_entry(name: &str, source_type: &str, commit: Option<&str>) -> serde_json::Value {
    let mut entry = serde_json::json!({
        "source": "owner/repo",
        "sourceType": source_type,
        "skillPath": format!("skills/{name}/SKILL.md"),
        "computedHash": "x",
    });
    insert_opt(entry.as_object_mut().unwrap(), "commit", commit);
    entry
}

fn global_lock_path(state: &Path) -> PathBuf {
    state.join("skills").join(".skill-lock.json")
}

fn write_global_lock(state: &Path, skills: serde_json::Value) -> PathBuf {
    let path = global_lock_path(state);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        &path,
        serde_json::json!({ "version": 3, "skills": skills }).to_string(),
    )
    .unwrap();
    path
}

fn write_project_lock(project: &Path, skills: serde_json::Value) -> PathBuf {
    let path = project.join("skills-lock.json");
    fs::create_dir_all(project).unwrap();
    fs::write(
        &path,
        serde_json::json!({ "version": 2, "skills": skills }).to_string(),
    )
    .unwrap();
    path
}

// upstream "sends no requests outside an interactive terminal or in CI":
// the CI half of the gate.
#[test]
fn should_check_is_false_for_each_ci_env_var() {
    let guard = EnvGuard::new(CI_VARS);
    guard.clear_ci();
    for name in CI_VARS {
        guard.clear_ci();
        guard.set(name, "true");
        assert!(!should_check_for_updates(), "{name} must skip the check");
    }
    guard.clear_ci();
}

// With CI cleared the gate still fails under `cargo test`: stdout (and
// stdin) are pipes, not TTYs. upstream forces `isTTY = true` here; without a
// TTY seam in `src` this is the strongest gate assertion available.
#[test]
fn should_check_is_false_when_ci_cleared_under_cargo_test() {
    let guard = EnvGuard::new(CI_VARS);
    guard.clear_ci();
    assert!(!should_check_for_updates());
}

// The `isCI()` half of upstream `shouldCheckForUpdates`, ported directly:
// empty string counts as unset (upstream `Boolean(process.env[name])`).
#[test]
fn is_ci_treats_empty_env_as_unset_and_nonempty_as_ci() {
    let guard = EnvGuard::new(CI_VARS);
    guard.clear_ci();
    assert!(!is_ci());
    guard.set("CI", "");
    assert!(!is_ci());
    for name in CI_VARS {
        guard.clear_ci();
        guard.set(name, "1");
        assert!(is_ci(), "{name} must mark CI");
    }
    guard.clear_ci();
    assert!(!is_ci());
}

// upstream non-interactive / CI cases: `getUpdateNotice` prints nothing and
// sends no requests. Under the cargo-test gate it returns `Ok(None)`
// even with eligible-looking lock entries present.
#[test]
fn get_update_notice_is_none_under_gate_for_global_and_project() {
    let state = tempfile::tempdir().unwrap();
    let project = state.path().join("project");
    let _guard = xdg_guard(state.path());
    write_global_lock(
        state.path(),
        serde_json::json!({ "a": global_entry("a", &sha('1'), "github", Some("x")) }),
    );
    write_project_lock(
        &project,
        serde_json::json!({ "a": project_entry("a", "github", Some(&sha('c'))) }),
    );

    assert_eq!(
        get_update_notice(true, &UpdateNoticeOptions::default()).unwrap(),
        None
    );
    assert_eq!(
        get_update_notice(false, &options(Some(&project), &[])).unwrap(),
        None
    );
}

// Missing global lock reads as empty -> count 0, no request.
#[test]
fn count_global_missing_lock_file_is_zero() {
    let state = tempfile::tempdir().unwrap();
    let _guard = xdg_guard(state.path());
    assert_eq!(
        count_outdated_skills(true, &options(None, &[])).unwrap(),
        Some(0)
    );
}

// upstream global case fixtures, minus the live Trees fetch: `d` is a non-GitHub
// / non-Tree-SHA entry, and the one eligible-shaped entry is excluded
// (upstream asserts the excluded count drops from 2 to 1 with `exclude`).
// Everything here is filtered before any request, so the count is 0.
#[test]
fn count_global_with_no_eligible_entries_is_zero_without_fetch() {
    let state = tempfile::tempdir().unwrap();
    let _guard = xdg_guard(state.path());
    write_global_lock(
        state.path(),
        serde_json::json!({
            // github + Tree SHA, but no skillPath
            "a": global_entry("a", &sha('1'), "github", None),
            // not a GitHub entry
            "b": global_entry("b", &sha('2'), "git", Some("x")),
            // GitHub, but the pin is not a 40-hex tree SHA
            "c": global_entry("c", "abc", "github", Some("x")),
            // eligible-shaped, but excluded by name
            "d": global_entry("d", &sha('4'), "github", Some("x")),
        }),
    );
    assert_eq!(
        count_outdated_skills(true, &options(None, &["d"])).unwrap(),
        Some(0)
    );
}

// upstream "prints nothing when ... the check fails": an unreadable global
// lock makes the whole count `None`, not a partial number.
#[test]
fn count_global_with_invalid_lock_is_none() {
    let state = tempfile::tempdir().unwrap();
    let _guard = xdg_guard(state.path());
    let path = global_lock_path(state.path());
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "not json {").unwrap();
    assert_eq!(
        count_outdated_skills(true, &options(None, &[])).unwrap(),
        None
    );
}

// Missing project lock reads as empty -> count 0, no request.
#[test]
fn count_project_missing_lock_file_is_zero() {
    let project = tempfile::tempdir().unwrap();
    let _guard = EnvGuard::new(&["XDG_STATE_HOME"]);
    assert_eq!(
        count_outdated_skills(false, &options(Some(project.path()), &[])).unwrap(),
        Some(0)
    );
}

// upstream project case fixtures, minus the live Trees fetch: project entries
// need a locked `commit` pin, and the one pinned entry is excluded.
#[test]
fn count_project_with_no_eligible_entries_is_zero_without_fetch() {
    let project = tempfile::tempdir().unwrap();
    let _guard = EnvGuard::new(&["XDG_STATE_HOME"]);
    write_project_lock(
        project.path(),
        serde_json::json!({
            // github + skillPath, but no locked commit pin
            "a": project_entry("a", "github", None),
            // not a GitHub entry
            "b": project_entry("b", "git", Some(&sha('c'))),
            // pinned and eligible-shaped, but excluded by name
            "c": project_entry("c", "github", Some(&sha('c'))),
        }),
    );
    assert_eq!(
        count_outdated_skills(false, &options(Some(project.path()), &["c"])).unwrap(),
        Some(0)
    );
}

// upstream "prints nothing when ... the check fails" (project lock): an
// invalid local lock makes the whole count `None`.
#[test]
fn count_project_with_invalid_lock_is_none() {
    let project = tempfile::tempdir().unwrap();
    let _guard = EnvGuard::new(&["XDG_STATE_HOME"]);
    fs::write(project.path().join("skills-lock.json"), "not json {").unwrap();
    assert_eq!(
        count_outdated_skills(false, &options(Some(project.path()), &[])).unwrap(),
        None
    );
}

fn tree_json(folders: &[(&str, String)]) -> serde_json::Value {
    let tree: Vec<serde_json::Value> = folders
        .iter()
        .map(|(name, sha)| {
            serde_json::json!({ "path": format!("skills/{name}"), "type": "tree", "sha": sha })
        })
        .collect();
    serde_json::json!({ "sha": sha('0'), "tree": tree })
}

/// Runs the global count against a stub Trees API, one request at a time.
/// Returns the count and the number of requests.
fn count_with_stub(skills: serde_json::Value, response: Resp) -> (Option<usize>, usize) {
    let state = tempfile::tempdir().unwrap();
    let server = TestServer::queue(Vec::new(), response);
    let guard = EnvGuard::new(&[
        "XDG_STATE_HOME",
        "SKILLS_GITHUB_API_URL",
        "SKILLS_CLONE_CONCURRENCY",
    ]);
    guard.set("XDG_STATE_HOME", &state.path().to_string_lossy());
    guard.set("SKILLS_GITHUB_API_URL", &server.base);
    guard.set("SKILLS_CLONE_CONCURRENCY", "1");
    write_global_lock(state.path(), skills);
    let count = count_outdated_skills(true, &options(None, &[])).unwrap();
    (count, server.recorded().len())
}

#[test]
fn truncated_trees_skip_the_partial_count() {
    let skills = serde_json::json!({
        "a": global_entry("a", &sha('1'), "github", Some("")),
        "b": global_entry("b", &sha('2'), "github", Some("")),
    });
    let mut body = tree_json(&[("a", sha('9'))]);
    assert_eq!(
        count_with_stub(skills.clone(), Resp::json(200, body.clone())).0,
        Some(1),
        "the complete tree is counted"
    );
    body["truncated"] = serde_json::Value::Bool(true);
    assert_eq!(count_with_stub(skills, Resp::json(200, body)).0, None);
}

#[test]
fn rate_limited_answers_stop_checking_other_repos() {
    let mut other = global_entry("b", &sha('2'), "github", Some(""));
    other["source"] = "other/repo".into();
    let skills = serde_json::json!({
        "a": global_entry("a", &sha('1'), "github", Some("")),
        "b": other,
    });
    let low_quota = Resp::json(200, tree_json(&[("a", sha('9')), ("b", sha('9'))]))
        .with_header("x-ratelimit-remaining", "3");
    for (label, response) in [
        ("low remaining quota", low_quota),
        ("HTTP 403", Resp::text(403, "")),
        ("HTTP 429", Resp::text(429, "")),
    ] {
        assert_eq!(
            count_with_stub(skills.clone(), response),
            (None, 1),
            "{label}"
        );
    }
}
