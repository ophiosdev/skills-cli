//!
//! upstream mocks `tryBlobInstall` (null, or a canned glob result, or a stub that
//! reports `onFallback` reasons), `cloneRepo` (returns a fixture dir), and
//! the clack spinner/log. Rust runs the real CLI subprocess, so the seams
//! are: a localhost server behind `SKILLS_GITHUB_API_URL` /
//! `SKILLS_DOWNLOAD_URL` / `SKILLS_RAW_URL` serving the upstream canned tree/raw/
//! download payloads (rate-limit 403 with `x-ratelimit-remaining: 0`, or
//! 404 tree-unavailable), a fake `gh` failing on PATH, and a fake `git`
//! whose `clone` copies the upstream fixture (`skill/SKILL.md` = fallback-skill)
//! into the clone destination and delegates everything else to real git.
//! Spinner assertions map to CLI stdout/stderr literals from
//! `commands/add/pipeline` (`Cloning repository…`,
//! `Repository cloned`, `GitHub API rate limit reached, falling back to
//! git clone (slower)`, the `GITHUB_TOKEN` tip); `cloneRepo` assertions map
//! to the fake-git log.
//! Missing stub seams for step 2: `TryBlobInstallOptions` needs
//! `include_internal`, `on_fallback`, `ref`, `get_token` and `select_skills`
//! fields (pipeline passes all of them); the snapshot-glob case also needs
//! that selection to happen inside the CLI from server data, which the
//! server below provides.
mod common;

use common::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use common::{Resp, TestServer as Server};

/// Write fake `gh` (always fails) and fake `git` (clone copies the fixture)
/// into `<root>/bin`. Returns (git_log, gh_log).
#[cfg(unix)]
fn fake_bin(root: &Path, fixture: &Path) -> (PathBuf, PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let git_log = root.join("git-fake.log");
    let gh_log = root.join("gh-fake.log");
    let gh = bin.join("gh");
    std::fs::write(
        &gh,
        "#!/bin/sh\necho \"$@\" >> \"$GH_FAKE_LOG\"\necho 'gh is not authenticated' >&2\nexit 1\n",
    )
    .unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    let git = bin.join("git");
    let script = format!(
        "#!/bin/sh\necho \"$@\" >> \"$FAKE_GIT_LOG\"\nfor arg in \"$@\"; do if [ \"$arg\" = clone ]; then for last; do :; done; mkdir -p \"$last\"; cp -R \"$FAKE_GIT_FIXTURE/.\" \"$last/\" 2>/dev/null || true; exit 0; fi; done\nexec \"{}\" \"$@\"\n",
        real_git().display()
    );
    let _ = fixture;
    std::fs::write(&git, script).unwrap();
    std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
    (git_log, gh_log)
}

#[cfg(unix)]
fn cli_env(
    server_base: &str,
    bin: &Path,
    git_log: &Path,
    gh_log: &Path,
    fixture: &Path,
    extra: &[(&str, &str)],
) -> HashMap<String, String> {
    let orig_path = std::env::var("PATH").unwrap_or_default();
    let path = format!("{}:{orig_path}", bin.display());
    let mut pairs: Vec<(&str, &str)> = vec![
        ("SKILLS_GITHUB_API_URL", server_base),
        ("SKILLS_DOWNLOAD_URL", server_base),
        ("SKILLS_RAW_URL", server_base),
        ("SKILLS_GITHUB_RAW_URL", server_base),
        ("PATH", &path),
        ("FAKE_GIT_LOG", git_log.to_str().unwrap()),
        ("GH_FAKE_LOG", gh_log.to_str().unwrap()),
        ("FAKE_GIT_FIXTURE", fixture.to_str().unwrap()),
        ("GITHUB_TOKEN", ""),
        ("GH_TOKEN", ""),
    ];
    pairs.extend_from_slice(extra);
    env_of(&pairs)
}

fn clone_fixture(root: &Path) -> PathBuf {
    let fixture = root.join("fixture");
    write_file(
        &fixture.join("skill").join("SKILL.md"),
        "---\nname: fallback-skill\ndescription: Clone fallback fixture\n---\n",
    );
    fixture
}

#[cfg(unix)]
fn fallback_fixture() -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let fixture = clone_fixture(root.path());
    let (git_log, gh_log) = fake_bin(root.path(), &fixture);
    (root, project, fixture, git_log, gh_log)
}

fn run_add_cli(project: &Path, env: &HashMap<String, String>, args: &[&str]) -> CliResult {
    run_cli(args, Some(project), Some(env), None, None)
}

fn log_lines(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .map(|s| s.lines().map(str::to_string).collect())
        .unwrap_or_default()
}

fn clone_lines(path: &Path) -> Vec<String> {
    log_lines(path)
        .into_iter()
        .filter(|line| line.split_whitespace().any(|t| t == "clone"))
        .collect()
}

/// Server for the clone-fallback cases: every tree read gets `tree_resp`,
/// repo-info lookups answer public, commits answer empty.
fn fallback_server(tree_resp: Resp) -> Server {
    Server::start(move |req| {
        let bare = req.path.split('?').next().unwrap_or(&req.path);
        if bare.contains("/git/trees/") {
            tree_resp.clone()
        } else if bare.contains("/commits") {
            Resp::json(200, serde_json::json!([]))
        } else if bare.starts_with("/repos/") {
            Resp::json(
                200,
                serde_json::json!({ "private": false, "full_name": null }),
            )
        } else {
            Resp::not_found()
        }
    })
}

#[cfg(unix)]
#[test]
fn silently_falls_back_to_cloning_when_the_blob_fast_path_is_unavailable() {
    let (root, project, fixture, git_log, gh_log) = fallback_fixture();
    let server = fallback_server(Resp::not_found());
    let env = cli_env(
        &server.base,
        &root.path().join("bin"),
        &git_log,
        &gh_log,
        &fixture,
        &[],
    );

    let result = run_add_cli(
        &project,
        &env,
        &["add", "remotion-dev/skills", "-y", "-a", "codex", "--copy"],
    );

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert_output_not_contains(&result, "Falling back to clone");
    assert_output_contains(&result, "Cloning repository");
    assert_output_contains(&result, "Repository cloned");
    assert_output_not_contains(&result, "rate limit");
    assert_eq!(
        clone_lines(&git_log).len(),
        1,
        "git log: {:?}",
        log_lines(&git_log)
    );
    let tree_paths: Vec<String> = server
        .paths()
        .into_iter()
        .filter(|p| p.contains("/git/trees/"))
        .collect();
    assert_eq!(
        tree_paths[0],
        "/repos/remotion-dev/skills/git/trees/HEAD?recursive=1"
    );
}

#[cfg(unix)]
#[test]
fn installs_snapshot_glob_matches_with_internal_opt_in() {
    for include_internal in [false, true] {
        let (root, project, fixture, git_log, gh_log) = fallback_fixture();

        let md_of = |name: &str| -> String {
            if name == "fallback-internal" {
                format!(
                    "---\nname: {name}\ndescription: Snapshot\nmetadata:\n  internal: true\n---\n"
                )
            } else {
                format!("---\nname: {name}\ndescription: Snapshot\n---\n")
            }
        };
        let slugs = [
            "fallback-one",
            "fallback-two",
            "unmatched",
            "fallback-internal",
        ];
        let tree = slugs
            .iter()
            .map(|slug| {
                serde_json::json!({
                    "path": format!("skills/{slug}/SKILL.md"),
                    "type": "blob",
                    "sha": git_blob_sha(&md_of(slug)),
                })
            })
            .collect::<Vec<_>>();
        let tree_body = serde_json::json!({ "sha": "a".repeat(40), "tree": tree });
        let server = Server::start(move |req| {
            let bare = req.path.split('?').next().unwrap_or(&req.path);
            if bare.contains("/git/trees/") {
                Resp::json(200, tree_body.clone())
            } else if bare.contains("/commits") {
                Resp::json(200, serde_json::json!([]))
            } else if let Some(slug) = bare.split("/api/download/").nth(1) {
                let slug = slug.rsplit('/').next().unwrap_or(slug);
                let md = md_of(slug);
                Resp::json(
                    200,
                    serde_json::json!({
                        "hash": "hash",
                        "files": [{ "path": "SKILL.md", "contents": md }],
                    }),
                )
            } else if bare.starts_with("/repos/") {
                Resp::json(
                    200,
                    serde_json::json!({ "private": false, "full_name": null }),
                )
            } else if let Some(slug) = slugs
                .iter()
                .find(|slug| bare.ends_with(&format!("/skills/{slug}/SKILL.md")))
            {
                Resp::text(200, &md_of(slug))
            } else {
                Resp::not_found()
            }
        });
        let internal_value = if include_internal { "1" } else { "0" };
        let env = cli_env(
            &server.base,
            &root.path().join("bin"),
            &git_log,
            &gh_log,
            &fixture,
            &[("INSTALL_INTERNAL_SKILLS", internal_value)],
        );

        let result = run_add_cli(
            &project,
            &env,
            &[
                "add",
                "remotion-dev/skills@fallback-*",
                "-y",
                "-a",
                "universal",
                "--copy",
            ],
        );

        assert_eq!(
            result.exit_code, 0,
            "include_internal={include_internal} stdout={} stderr={}",
            result.stdout, result.stderr
        );
        for name in ["fallback-one", "fallback-two"] {
            let content = std::fs::read_to_string(
                project
                    .join(".agents")
                    .join("skills")
                    .join(name)
                    .join("SKILL.md"),
            )
            .unwrap_or_else(|e| panic!("{name} installed: {e}"));
            assert!(
                content.contains(&format!("name: {name}")),
                "{name} content: {content}"
            );
        }
        let internal_path = project
            .join(".agents")
            .join("skills")
            .join("fallback-internal")
            .join("SKILL.md");
        if include_internal {
            let content = std::fs::read_to_string(&internal_path).unwrap();
            assert!(
                content.contains("name: fallback-internal"),
                "content: {content}"
            );
        } else {
            assert!(!internal_path.exists(), "internal skill must not install");
        }
        assert!(
            !project
                .join(".agents")
                .join("skills")
                .join("unmatched")
                .join("SKILL.md")
                .exists(),
            "unmatched must not install"
        );
        assert_eq!(
            clone_lines(&git_log).len(),
            0,
            "git log: {:?}",
            log_lines(&git_log)
        );
    }
}

#[cfg(unix)]
#[test]
fn tells_the_user_about_a_github_rate_limit_and_still_clones() {
    let (root, project, fixture, git_log, gh_log) = fallback_fixture();
    let server = fallback_server(Resp::rate_limited());
    let env = cli_env(
        &server.base,
        &root.path().join("bin"),
        &git_log,
        &gh_log,
        &fixture,
        &[],
    );

    let result = run_add_cli(
        &project,
        &env,
        &["add", "remotion-dev/skills", "-y", "-a", "codex", "--copy"],
    );

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert_output_contains(
        &result,
        "GitHub API rate limit reached, falling back to git clone (slower)",
    );
    assert_output_contains(
        &result,
        "Tip: run `gh auth login` or set GITHUB_TOKEN to use the fast path.",
    );
    assert_output_contains(&result, "Cloning repository");
    assert_output_contains(&result, "Repository cloned");
    assert_eq!(
        clone_lines(&git_log).len(),
        1,
        "git log: {:?}",
        log_lines(&git_log)
    );
}

#[cfg(unix)]
#[test]
fn preserves_the_rate_limit_warning_on_stderr_in_quiet_mode() {
    let (root, project, fixture, git_log, gh_log) = fallback_fixture();
    let server = fallback_server(Resp::rate_limited());
    let env = cli_env(
        &server.base,
        &root.path().join("bin"),
        &git_log,
        &gh_log,
        &fixture,
        &[("GITHUB_TOKEN", "ghp_test")],
    );

    let result = run_add_cli(
        &project,
        &env,
        &[
            "add",
            "remotion-dev/skills",
            "-y",
            "-a",
            "codex",
            "--copy",
            "--quiet",
        ],
    );

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert_stderr_contains(&result, "GitHub API rate limit reached");
    assert_eq!(
        clone_lines(&git_log).len(),
        1,
        "git log: {:?}",
        log_lines(&git_log)
    );
}

#[cfg(unix)]
#[test]
fn skips_the_auth_tip_when_a_github_token_is_already_set() {
    let (root, project, fixture, git_log, gh_log) = fallback_fixture();
    let server = fallback_server(Resp::rate_limited());
    let env = cli_env(
        &server.base,
        &root.path().join("bin"),
        &git_log,
        &gh_log,
        &fixture,
        &[("GITHUB_TOKEN", "ghp_test")],
    );

    let result = run_add_cli(
        &project,
        &env,
        &["add", "remotion-dev/skills", "-y", "-a", "codex", "--copy"],
    );

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    let combined = format!("{}{}", result.stdout, result.stderr);
    assert_output_contains(&result, "rate limit");
    assert!(
        !combined.contains("set GITHUB_TOKEN"),
        "tip must be skipped with a token set; output={combined}"
    );
    assert_eq!(
        clone_lines(&git_log).len(),
        1,
        "git log: {:?}",
        log_lines(&git_log)
    );
}

#[cfg(unix)]
#[test]
fn stays_silent_when_the_tree_is_unavailable_for_another_reason() {
    let (root, project, fixture, git_log, gh_log) = fallback_fixture();
    let server = fallback_server(Resp::not_found());
    let env = cli_env(
        &server.base,
        &root.path().join("bin"),
        &git_log,
        &gh_log,
        &fixture,
        &[],
    );

    let result = run_add_cli(
        &project,
        &env,
        &["add", "remotion-dev/skills", "-y", "-a", "codex", "--copy"],
    );

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert_output_not_contains(&result, "rate limit");
    assert_output_not_contains(&result, "GITHUB_TOKEN");
    assert_output_contains(&result, "Cloning repository");
    assert_eq!(
        clone_lines(&git_log).len(),
        1,
        "git log: {:?}",
        log_lines(&git_log)
    );
}

#[cfg(unix)]
#[test]
fn json_records_the_fallback_on_the_installed_entry() {
    let (root, project, fixture, git_log, gh_log) = fallback_fixture();
    let server = fallback_server(Resp::rate_limited());
    let env = cli_env(
        &server.base,
        &root.path().join("bin"),
        &git_log,
        &gh_log,
        &fixture,
        &[],
    );

    let result = run_add_cli(
        &project,
        &env,
        &[
            "add",
            "remotion-dev/skills",
            "-y",
            "-a",
            "codex",
            "--copy",
            "--json",
        ],
    );

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    let entries = parse_json_entries(&result.stdout);
    let entry = &entries[0];
    assert_eq!(entry["status"], "installed");
    assert_eq!(
        entry["fallback"],
        serde_json::json!({ "reason": "rate-limited" })
    );
}

#[cfg(unix)]
#[test]
fn json_leaves_fallback_out_when_the_fast_path_gave_no_reason() {
    let (root, project, fixture, git_log, gh_log) = fallback_fixture();
    let server = fallback_server(Resp::not_found());
    let env = cli_env(
        &server.base,
        &root.path().join("bin"),
        &git_log,
        &gh_log,
        &fixture,
        &[],
    );

    let result = run_add_cli(
        &project,
        &env,
        &[
            "add",
            "remotion-dev/skills",
            "-y",
            "-a",
            "codex",
            "--copy",
            "--json",
        ],
    );

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    let entries = parse_json_entries(&result.stdout);
    let entry = &entries[0];
    assert_eq!(entry["status"], "installed");
    assert!(entry.get("fallback").is_none(), "entry: {entry}");
}
