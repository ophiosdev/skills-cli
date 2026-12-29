//!
//! upstream mocks `simple-git` and `child_process.execFile`. Rust has no
//! simple-git seam, so mock-only assertions are mapped to observable
//! outcomes against real local repos (and, where upstream asserted the exact
//! argv/env handed to a child process, a fake `git`/`gh` executable on
//! PATH that logs argv+env and delegates to the real git):
//!
//! - simple-git constructor config/unsafe/allowEnvironment lists ->
//!   LFS test: clone succeeds with a deliberately missing LFS filter
//!   executable and bogus inherited `EDITOR`/`GIT_ASKPASS`/`PAGER`, and
//!   `asset.bin` is byte-identical to `HEAD:asset.bin`.
//! - `submoduleUpdate(["--init","--recursive","--depth","1"])` and the
//!   submodule `GIT_ALLOW_PROTOCOL` env -> real parent/child fixture:
//!   `vendor/secret.txt` present only under the exact
//!   `protocol.file.allow=always` opt-in rows, absent otherwise.
//! - `console.warn` on submodule failure -> clone completes with the
//!   parent SKILL.md present and the submodule content absent (the
//!   warning literal itself is asserted via the CLI in
//!   `git-transport-allowlist.rs`).
//! - `execFile("gh", ...)` argv/env -> fake `gh` logs argv and
//!   `GIT_CONFIG_PARAMETERS`; outcomes asserted on cloned files/HEAD.
//! - SSH fallback `GIT_SSH_COMMAND` env -> fake `git` logs the env of
//!   the invocation carrying the rewritten SSH URL.
//! - clone argv (`--depth 1 --branch <ref> -- <url>`) -> fake `git` log
//!   contains `--branch main --`; HEAD outcome asserted too.
//! - high-risk simple-git unsafe flags -> no simple-git in Rust; the
//!   equivalent outcome asserted is a clone whose git argv carries no
//!   `--template`, `--upload-pack`, or `alias.` config (repo-supplied
//!   template/hook payloads are covered in `git-caller-env.rs`).
//! - client construction counts -> fake `git`/`gh` invocation logs.
//! - `getGitTreeHash`: upstream mock returned `'a'.repeat(40)`; the real
//!   reference is `git rev-parse HEAD:skills/private-skill` in the fixture.
//!
//! Env mutation is serialized on `ENV_LOCK` and restored on drop; every
//! clone test isolates `GIT_CONFIG_GLOBAL` to an empty file first (upstream
//! `beforeEach` stubs every inherited `GIT_*` var away).
use skills::sources::git::{
    cleanup_temp_dir, clone_repo, fetch_submodules, get_git_tree_hash, get_head_commit,
    git_remote_host, is_commit_sha, is_github_https_clone_url, is_github_sso_auth_error,
    is_missing_ref_error, is_same_host_submodule_url, normalize_sparse_subpath,
    parse_github_repo_url, CloneOptions, GitHubRepoUrl,
};
use skills::sources::git_env::git_env_for_other_repo;
use std::path::{Path, PathBuf, MAIN_SEPARATOR};
use std::process::Command;

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

const FULL_SHA: &str = "6c6076a293e7ffeb108bad2a231cbd855890d3b5";
const SSH_URL: &str = "git@github.com:Giphy/giphy-codex-skills.git";

const SAML_STDERR: &str = "remote: The 'Giphy' organization has enabled or enforced SAML SSO.\nfatal: unable to access 'https://github.com/Giphy/giphy-codex-skills.git/': The requested URL returned error: 403";
const SAML_MESSAGE: &str = "GitHub blocked HTTPS access to https://github.com/Giphy/giphy-codex-skills.git because the organization enforces SAML SSO.\n  skills tried your existing git credentials and available fallbacks, but none succeeded.\n  - Re-authorize your GitHub credentials/app for that org's SSO policy\n  - Or rerun with SSH: skills add git@github.com:Giphy/giphy-codex-skills.git\n  - Verify access with: gh auth status -h github.com or ssh -T git@github.com";

// ---------------------------------------------------------------------
// Env guard
// ---------------------------------------------------------------------

const ENV_KEYS: &[&str] = &[
    "GH_HOST",
    "GITEA_TOKEN",
    "LC_ALL",
    "LANG",
    "EDITOR",
    "PAGER",
    "GIT_ASKPASS",
    "GIT_SSH_COMMAND",
    "GIT_ALLOW_PROTOCOL",
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_SYSTEM",
    "GIT_CONFIG_NOSYSTEM",
    "GIT_CONFIG_COUNT",
    "GIT_CONFIG_KEY_0",
    "GIT_CONFIG_KEY_1",
    "GIT_CONFIG_KEY_2",
    "GIT_CONFIG_VALUE_0",
    "GIT_CONFIG_VALUE_1",
    "GIT_CONFIG_VALUE_2",
    "GIT_CONFIG_PARAMETERS",
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_EXEC_PATH",
    "GIT_TEMPLATE_DIR",
    "GIT_TERMINAL_PROMPT",
    "GIT_LFS_SKIP_SMUDGE",
    "PATH",
    "SKILLS_CLONE_TIMEOUT_MS",
];

mod common;
use common::{env_get, file_url, setup_root, SavedEnv};

fn isolate(env: &SavedEnv, root: &Path) {
    env.set(
        "GIT_CONFIG_GLOBAL",
        &root.join("empty.gitconfig").to_string_lossy(),
    );
    env.set("GIT_CONFIG_NOSYSTEM", "1");
    for key in [
        "GH_HOST",
        "GITEA_TOKEN",
        "GIT_ASKPASS",
        "GIT_SSH_COMMAND",
        "GIT_ALLOW_PROTOCOL",
        "GIT_CONFIG_SYSTEM",
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_KEY_0",
        "GIT_CONFIG_KEY_1",
        "GIT_CONFIG_KEY_2",
        "GIT_CONFIG_VALUE_0",
        "GIT_CONFIG_VALUE_1",
        "GIT_CONFIG_VALUE_2",
        "GIT_CONFIG_PARAMETERS",
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_EXEC_PATH",
        "GIT_TEMPLATE_DIR",
        "GIT_TERMINAL_PROMPT",
        "GIT_LFS_SKIP_SMUDGE",
        "LC_ALL",
        "EDITOR",
        "PAGER",
    ] {
        env.remove(key);
    }
}

// ---------------------------------------------------------------------
// Fixture helpers
// ---------------------------------------------------------------------

fn real_git() -> PathBuf {
    for dir in std::env::var_os("PATH")
        .unwrap_or_default()
        .to_string_lossy()
        .split(':')
    {
        let candidate = Path::new(dir).join("git");
        if candidate.is_file() {
            return candidate;
        }
    }
    PathBuf::from("git")
}

fn git_ok(root: &Path, cwd: &Path, args: &[&str]) -> String {
    let output = Command::new(real_git())
        .args(args)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", root.join("home"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", root.join("empty.gitconfig"))
        .env("GIT_AUTHOR_NAME", "skills-test")
        .env("GIT_AUTHOR_EMAIL", "skills-test@example.com")
        .env("GIT_COMMITTER_NAME", "skills-test")
        .env("GIT_COMMITTER_EMAIL", "skills-test@example.com")
        .current_dir(cwd)
        .output()
        .expect("spawn git");
    assert!(
        output.status.success(),
        "git {args:?} in {} failed: {}",
        cwd.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn create_repo(root: &Path, name: &str, files: &[(&str, &str)]) -> (PathBuf, String, String) {
    let dir = root.join(name);
    for (path, content) in files {
        let file = dir.join(path);
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent).expect("mkdir repo file parent");
        }
        std::fs::write(&file, content).expect("write repo file");
    }
    let dir_str = dir.to_string_lossy().into_owned();
    git_ok(root, root, &["init", "-q", &dir_str]);
    git_ok(root, &dir, &["symbolic-ref", "HEAD", "refs/heads/main"]);
    git_ok(root, &dir, &["add", "-A"]);
    git_ok(root, &dir, &["commit", "-qm", "init"]);
    let head = git_ok(root, &dir, &["rev-parse", "HEAD"]);
    (dir.clone(), file_url(&dir), head)
}

/// Parent repo whose `vendor` submodule is the local child repo over the
/// `file:` transport (built with an explicit fixture-time opt-in).
fn make_parent_with_file_submodule(root: &Path) -> (PathBuf, String, String) {
    let (_child_dir, child_url, _child_head) =
        create_repo(root, "child", &[("secret.txt", "local data")]);
    let parent = root.join("parent");
    std::fs::create_dir_all(&parent).expect("mkdir parent");
    std::fs::write(
        parent.join("SKILL.md"),
        "---\nname: parent\ndescription: parent\n---\n",
    )
    .expect("write parent SKILL.md");
    let parent_str = parent.to_string_lossy().into_owned();
    git_ok(root, root, &["init", "-q", &parent_str]);
    git_ok(root, &parent, &["symbolic-ref", "HEAD", "refs/heads/main"]);
    git_ok(root, &parent, &["add", "."]);
    git_ok(root, &parent, &["commit", "-qm", "parent"]);
    git_ok(
        root,
        &parent,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            &child_url,
            "vendor",
        ],
    );
    git_ok(root, &parent, &["commit", "-qm", "add submodule"]);
    let head = git_ok(root, &parent, &["rev-parse", "HEAD"]);
    (parent.clone(), file_url(&parent), head)
}

fn chmod_755(path: &Path) {
    #[cfg(unix)]
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("chmod script");
    #[cfg(not(unix))]
    let _ = path;
}

fn python_list_of_pairs(pairs: &[(&str, &str)]) -> String {
    let inner: Vec<String> = pairs
        .iter()
        .map(|(a, b)| format!("({a:?}, {b:?})"))
        .collect();
    format!("[{}]", inner.join(", "))
}

fn python_dict(pairs: &[(&str, &str)]) -> String {
    let inner: Vec<String> = pairs.iter().map(|(a, b)| format!("{a:?}: {b:?}")).collect();
    format!("{{{}}}", inner.join(", "))
}

const FAKE_GIT_SCRIPT: &str = r##"#!/usr/bin/env python3
import os, subprocess, sys
LOG = __LOG__
REAL = __REAL__
FAIL_PREFIX = __FAIL_PREFIX__
FAIL_EXACT = __FAIL_EXACT__
REWRITES = __REWRITES__
args = sys.argv[1:]
entry = "ARGV " + " ".join(args)
entry += " ENV GIT_CONFIG_PARAMETERS=" + os.environ.get("GIT_CONFIG_PARAMETERS", "<unset>")
entry += " GIT_SSH_COMMAND=" + os.environ.get("GIT_SSH_COMMAND", "<unset>")
entry += " GIT_ALLOW_PROTOCOL=" + os.environ.get("GIT_ALLOW_PROTOCOL", "<unset>")
entry += " LC_ALL=" + os.environ.get("LC_ALL", "<unset>")
with open(LOG, "a", encoding="utf-8") as fh:
    fh.write(entry + "\n")
for prefix, message in FAIL_PREFIX:
    if any(a.startswith(prefix) for a in args):
        sys.stderr.write(message if message.endswith("\n") else message + "\n")
        sys.exit(128)
for token, message in FAIL_EXACT:
    if token in args:
        sys.stderr.write(message if message.endswith("\n") else message + "\n")
        sys.exit(128)
new_args = [REWRITES.get(a, a) for a in args]
sys.exit(subprocess.run([REAL] + new_args).returncode)
"##;

fn fake_git(
    root: &Path,
    fail_prefix: &[(&str, &str)],
    fail_exact: &[(&str, &str)],
    rewrites: &[(&str, &str)],
) -> (PathBuf, PathBuf) {
    let bin_dir = root.join("bin");
    std::fs::create_dir_all(&bin_dir).expect("mkdir fake bin");
    let log = root.join("git.log");
    let script = FAKE_GIT_SCRIPT
        .replace(
            "__LOG__",
            &format!("{:?}", log.to_string_lossy().into_owned()),
        )
        .replace(
            "__REAL__",
            &format!("{:?}", real_git().to_string_lossy().into_owned()),
        )
        .replace("__FAIL_PREFIX__", &python_list_of_pairs(fail_prefix))
        .replace("__FAIL_EXACT__", &python_list_of_pairs(fail_exact))
        .replace("__REWRITES__", &python_dict(rewrites));
    let git_path = bin_dir.join("git");
    std::fs::write(&git_path, script).expect("write fake git");
    chmod_755(&git_path);
    (bin_dir, log)
}

const FAKE_GH_SCRIPT: &str = r##"#!/usr/bin/env python3
import os, subprocess, sys
LOG = __LOG__
REAL = __REAL__
FIXTURE_URL = __FIXTURE_URL__
AUTH_MODE = __AUTH_MODE__
CLONE_MODE = __CLONE_MODE__
args = sys.argv[1:]
entry = "GHARGV " + " ".join(args)
entry += " ENV GIT_CONFIG_PARAMETERS=" + os.environ.get("GIT_CONFIG_PARAMETERS", "<unset>")
with open(LOG, "a", encoding="utf-8") as fh:
    fh.write(entry + "\n")
if args[:2] == ["auth", "status"]:
    if AUTH_MODE == "fail":
        sys.stderr.write("gh auth unavailable\n")
        sys.exit(1)
    sys.stdout.write("Git operations protocol: " + AUTH_MODE + "\n")
    sys.exit(0)
if args[:2] == ["repo", "clone"]:
    if CLONE_MODE == "fail":
        sys.stderr.write("gh repo clone failed\n")
        sys.exit(1)
    target = args[3]
    cmd = [REAL, "clone", "--depth", "1"]
    if "--branch" in args:
        cmd += ["--branch", args[args.index("--branch") + 1]]
    cmd += [FIXTURE_URL, target]
    sys.exit(subprocess.run(cmd).returncode)
sys.exit(1)
"##;

/// Writes fake `gh` into the same bin dir as fake `git` (creates it).
fn fake_gh(
    bin_dir: &Path,
    root: &Path,
    auth_mode: &str,
    clone_mode: &str,
    fixture_url: &str,
) -> PathBuf {
    std::fs::create_dir_all(bin_dir).expect("mkdir fake bin");
    let log = root.join("gh.log");
    let script = FAKE_GH_SCRIPT
        .replace(
            "__LOG__",
            &format!("{:?}", log.to_string_lossy().into_owned()),
        )
        .replace(
            "__REAL__",
            &format!("{:?}", real_git().to_string_lossy().into_owned()),
        )
        .replace("__FIXTURE_URL__", &format!("{fixture_url:?}"))
        .replace("__AUTH_MODE__", &format!("{auth_mode:?}"))
        .replace("__CLONE_MODE__", &format!("{clone_mode:?}"));
    let gh_path = bin_dir.join("gh");
    std::fs::write(&gh_path, script).expect("write fake gh");
    chmod_755(&gh_path);
    log
}

fn prepend_path(env: &SavedEnv, bin_dir: &Path) {
    let orig = std::env::var("PATH").unwrap_or_default();
    let mut paths = vec![bin_dir.to_path_buf()];
    paths.extend(std::env::split_paths(&orig));
    let joined = std::env::join_paths(paths)
        .expect("join PATH")
        .to_string_lossy()
        .into_owned();
    env.set("PATH", &joined);
}

fn log_of(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

fn clone_expect(url: &str, reference: Option<&str>) -> PathBuf {
    clone_repo(url, reference, &CloneOptions::default()).expect("cloneRepo")
}

struct CloneFx {
    _root: tempfile::TempDir,
    root: PathBuf,
    env: SavedEnv,
    fixture_url: String,
    fixture_head: String,
    git_log: PathBuf,
    gh_log: PathBuf,
}

#[allow(clippy::too_many_arguments)]
fn clone_fx(
    files: &[(&str, &str)],
    fail_prefix: &[(&str, &str)],
    fail_exact: &[(&str, &str)],
    rewrite_key: Option<&str>,
    gh_auth: &str,
    gh_clone: &str,
    env_sets: &[(&str, &str)],
) -> CloneFx {
    let env = SavedEnv::capture_locked(ENV_KEYS);
    let (_root, root) = setup_root();
    isolate(&env, &root);
    for (k, v) in env_sets {
        env.set(k, v);
    }
    let (_dir, fixture_url, fixture_head) = create_repo(&root, "source", files);
    let rewrites: Vec<(&str, &str)> = match rewrite_key {
        Some(key) => vec![(key, fixture_url.as_str())],
        None => Vec::new(),
    };
    let (bin_dir, git_log) = fake_git(&root, fail_prefix, fail_exact, &rewrites);
    let gh_log = fake_gh(&bin_dir, &root, gh_auth, gh_clone, &fixture_url);
    prepend_path(&env, &bin_dir);
    CloneFx {
        _root,
        root,
        env,
        fixture_url,
        fixture_head,
        git_log,
        gh_log,
    }
}

// ---------------------------------------------------------------------
// Pure helpers (upstream literal rows)
// ---------------------------------------------------------------------

#[test]
fn parses_github_https_and_ssh_clone_urls() {
    let expected = GitHubRepoUrl {
        owner: "Giphy".to_string(),
        repo: "giphy-codex-skills".to_string(),
        slug: "Giphy/giphy-codex-skills".to_string(),
        ssh_url: "git@github.com:Giphy/giphy-codex-skills.git".to_string(),
    };
    assert_eq!(
        parse_github_repo_url("https://github.com/Giphy/giphy-codex-skills.git"),
        Some(expected.clone())
    );
    assert_eq!(
        parse_github_repo_url("git@github.com:Giphy/giphy-codex-skills.git"),
        Some(expected)
    );
}

#[test]
fn recognizes_the_configured_github_enterprise_host() {
    let env = SavedEnv::capture_locked(ENV_KEYS);
    env.set("GH_HOST", "github.example.com");
    assert_eq!(
        parse_github_repo_url("https://github.example.com/acme/agent-skills.git"),
        Some(GitHubRepoUrl {
            owner: "acme".to_string(),
            repo: "agent-skills".to_string(),
            slug: "acme/agent-skills".to_string(),
            ssh_url: "git@github.example.com:acme/agent-skills.git".to_string(),
        })
    );
    assert!(is_github_https_clone_url(
        "https://github.example.com/acme/agent-skills.git"
    ));
}

#[test]
fn detects_github_saml_sso_clone_failures() {
    assert!(is_github_sso_auth_error(
        "remote: The 'Giphy' organization has enabled or enforced SAML SSO."
    ));
    assert!(!is_github_sso_auth_error("fatal: Authentication failed"));
}

#[test]
fn only_enables_automatic_auth_fallback_for_github_https_clone_urls() {
    assert!(is_github_https_clone_url(
        "https://github.com/Giphy/giphy-codex-skills.git"
    ));
    assert!(!is_github_https_clone_url(
        "http://github.com/Giphy/giphy-codex-skills.git"
    ));
    assert!(!is_github_https_clone_url(
        "git@github.com:Giphy/giphy-codex-skills.git"
    ));
    assert!(!is_github_https_clone_url(
        "https://gitlab.com/Giphy/giphy-codex-skills.git"
    ));
}

#[test]
fn identifies_git_remote_hosts_without_accepting_ambiguous_urls() {
    for (url, host) in [
        ("https://github.com/acme/lib.git", Some("github.com")),
        ("git@github.com:acme/lib.git", Some("github.com")),
        ("ssh://git@example.com:22/acme/lib.git", Some("example.com")),
        ("https://github.com./acme/lib.git", Some("github.com")),
        ("git@[::1]:acme/lib.git", Some("[::1]")),
        ("/tmp/local-repo", Some("")),
        ("file:///tmp/local-repo", Some("")),
        ("file://localhost/share/repo", Some("")),
        ("file://github.com/share/repo", None),
        ("https://github.com\\@attacker.example/repo", None),
        (
            "https://github.com.attacker.example/repo",
            Some("github.com.attacker.example"),
        ),
        ("https://[invalid/repo", None),
        ("helper::address", None),
    ] {
        assert_eq!(git_remote_host(url).as_deref(), host, "{url:?}");
    }
    assert!(is_same_host_submodule_url(
        "https://github.com/acme/lib.git",
        Some("github.com")
    ));
    assert!(!is_same_host_submodule_url(
        "https://github.com.attacker.example/repo",
        Some("github.com")
    ));
    assert!(!is_same_host_submodule_url("/tmp/local-repo", None));
}

#[test]
fn returns_null_for_github_urls_whose_owner_starts_with_a_dash() {
    assert_eq!(
        parse_github_repo_url("https://github.com/-evil/repo.git"),
        None
    );
    assert_eq!(parse_github_repo_url("git@github.com:-evil/repo.git"), None);
}

#[test]
fn is_commit_sha_matches_a_full_40_character_hex_sha() {
    assert!(is_commit_sha(FULL_SHA));
    assert!(is_commit_sha("abcdef0123456789abcdef0123456789abcdef01"));
}

#[test]
fn is_commit_sha_rejects_non_hex_40_character_strings() {
    assert!(!is_commit_sha(&"z".repeat(40)));
    assert!(!is_commit_sha(&format!("g{}", "0".repeat(39))));
}

#[test]
fn is_commit_sha_rejects_abbreviated_shas() {
    assert!(!is_commit_sha("6c6076a"));
    assert!(!is_commit_sha("6c6076a293"));
}

#[test]
fn is_commit_sha_rejects_branch_and_tag_names() {
    assert!(!is_commit_sha("main"));
    assert!(!is_commit_sha("v1.2.3"));
    assert!(!is_commit_sha("deadbeef")); // hex but only 8 chars
    assert!(!is_commit_sha("release/2.0"));
}

#[test]
fn is_missing_ref_error_matches_clone_branch_message() {
    assert!(is_missing_ref_error(&format!(
        "fatal: Remote branch {FULL_SHA} not found in upstream origin"
    )));
}

#[test]
fn is_missing_ref_error_matches_fetch_shorthand_message() {
    assert!(is_missing_ref_error(
        "fatal: couldn't find remote ref deadbeef"
    ));
}

#[test]
fn is_missing_ref_error_matches_upload_pack_rejection() {
    assert!(is_missing_ref_error(&format!(
        "fatal: remote error: upload-pack: not our ref {FULL_SHA}"
    )));
}

#[test]
fn is_missing_ref_error_rejects_unrelated_errors() {
    assert!(!is_missing_ref_error("fatal: Authentication failed"));
    assert!(!is_missing_ref_error("fatal: unable to access: timed out"));
}

#[test]
fn normalize_sparse_subpath_trims_leading_and_trailing_slashes() {
    assert_eq!(
        normalize_sparse_subpath(Some("skills/my-skill")).as_deref(),
        Some("skills/my-skill")
    );
    assert_eq!(
        normalize_sparse_subpath(Some("/skills/my-skill/")).as_deref(),
        Some("skills/my-skill")
    );
    assert_eq!(
        normalize_sparse_subpath(Some("///skills/my-skill///")).as_deref(),
        Some("skills/my-skill")
    );
}

#[test]
fn normalize_sparse_subpath_rejects_invalid_subpaths() {
    assert_eq!(normalize_sparse_subpath(None), None);
    assert_eq!(normalize_sparse_subpath(Some("")), None);
    assert_eq!(normalize_sparse_subpath(Some("///")), None);
    assert_eq!(normalize_sparse_subpath(Some("skills//my-skill")), None);
    assert_eq!(normalize_sparse_subpath(Some("skills/./my-skill")), None);
    assert_eq!(normalize_sparse_subpath(Some("skills/../my-skill")), None);
    assert_eq!(normalize_sparse_subpath(Some("-leading-dash")), None);
    assert_eq!(normalize_sparse_subpath(Some("skills\\my-skill")), None);
    assert_eq!(normalize_sparse_subpath(Some("skills/bad\0path")), None);
    assert_eq!(normalize_sparse_subpath(Some(&"a".repeat(4097))), None);
}

#[test]
fn normalize_sparse_subpath_rejects_long_slash_runs_in_linear_time() {
    let within_limit = format!("a{}b", "/".repeat(4000));
    let over_limit = format!("a{}b", "/".repeat(100_000));
    let start = std::time::Instant::now();
    assert_eq!(normalize_sparse_subpath(Some(&within_limit)), None);
    assert_eq!(normalize_sparse_subpath(Some(&over_limit)), None);
    assert!(start.elapsed() < std::time::Duration::from_millis(100));
}

#[cfg(unix)]
#[test]
fn sparse_clone_keeps_sibling_symlinks_sparse_and_checks_out_symlink_subpaths() {
    let remote = "https://example.invalid/skills.git";
    let fx = clone_fx(
        &[
            ("apps/skills/demo/SKILL.md", "demo"),
            ("apps/web/demo", "content"),
        ],
        &[],
        &[],
        Some(remote),
        "https",
        "ok",
        &[],
    );
    let _env = &fx.env;
    let source = fx.root.join("source");
    // Record symlinks without requiring symlink creation privileges.
    let target = git_ok(
        &fx.root,
        &source,
        &["rev-parse", "HEAD:apps/skills/demo/SKILL.md"],
    );
    for link_path in ["apps/web/link", "apps/linked"] {
        git_ok(
            &fx.root,
            &source,
            &[
                "update-index",
                "--add",
                "--cacheinfo",
                "120000",
                &target,
                link_path,
            ],
        );
    }
    git_ok(
        &fx.root,
        &source,
        &["commit", "-qm", "add sibling and ancestor symlinks"],
    );
    git_ok(
        &fx.root,
        &source,
        &["config", "uploadpack.allowFilter", "true"],
    );

    let sparse = clone_repo(
        remote,
        None,
        &CloneOptions {
            subpath: Some("apps/skills/demo".to_string()),
        },
    )
    .expect("sparse clone");
    assert!(sparse.join("apps/skills/demo/SKILL.md").exists());
    assert!(!sparse.join("apps/web/demo").exists());
    assert_eq!(
        git_ok(
            &fx.root,
            &sparse,
            &["config", "--get", "core.sparseCheckout"]
        ),
        "true"
    );

    for full_subpath in ["apps/web", "apps/linked/demo"] {
        let full = clone_repo(
            remote,
            None,
            &CloneOptions {
                subpath: Some(full_subpath.to_string()),
            },
        )
        .expect("full clone for symlink subpath");
        assert!(full.join("apps/web/demo").exists(), "{full_subpath}");
        assert!(
            full.join("apps/skills/demo/SKILL.md").exists(),
            "{full_subpath}"
        );
        assert_eq!(
            git_ok(&fx.root, &full, &["config", "--get", "core.sparseCheckout"]),
            "false",
            "{full_subpath}"
        );
        assert_eq!(
            git_ok(&fx.root, &full, &["status", "--porcelain"]),
            "",
            "{full_subpath}"
        );
        let _ = cleanup_temp_dir(&full);
    }
    let _ = cleanup_temp_dir(&sparse);
}

// ---------------------------------------------------------------------
// cloneRepo against real local repos
// ---------------------------------------------------------------------

#[test]
fn allows_hard_coded_lfs_filter_overrides_required_for_clone() {
    let env = SavedEnv::capture_locked(ENV_KEYS);
    let (_root, root) = setup_root();
    isolate(&env, &root);
    let (_dir, source_url, _head) = create_repo(
        &root,
        "source",
        &[
            ("SKILL.md", "---\nname: demo\ndescription: demo\n---\n"),
            (".gitattributes", "*.bin filter=lfs\n"),
            ("asset.bin", "not-an-lfs-pointer\n"),
        ],
    );
    let global_config = root.join("global.gitconfig");
    std::fs::write(
        &global_config,
        "[filter \"lfs\"]\n  required = true\n  smudge = skills-test-missing-lfs smudge -- %f\n  clean = skills-test-missing-lfs clean -- %f\n  process = skills-test-missing-lfs filter-process\n",
    )
    .expect("write global config");

    // Env that upstream's simple-git mock asserts is forwarded (EDITOR,
    // GIT_ASKPASS, PAGER) plus cloneRepo's own GIT_TERMINAL_PROMPT /
    // GIT_LFS_SKIP_SMUDGE overrides: no Rust seam observes the list, so
    // the observable equivalent is a successful clone whose LFS-tracked
    // file is checked out unfiltered despite the missing executable.
    env.set("GIT_CONFIG_GLOBAL", &global_config.to_string_lossy());
    env.set("EDITOR", "skills-test-editor");
    env.set("GIT_ASKPASS", "skills-test-askpass");
    env.set("PAGER", "skills-test-pager");

    let dir = clone_expect(&source_url, None);
    assert_eq!(
        std::fs::read_to_string(dir.join("asset.bin")).expect("read asset.bin"),
        "not-an-lfs-pointer\n"
    );
    let clone_config = std::fs::read_to_string(dir.join(format!(".git{MAIN_SEPARATOR}config")))
        .expect("read clone config");
    assert!(
        !clone_config.contains("skills-test-missing-lfs"),
        "{clone_config:?}"
    );
    cleanup_temp_dir(&dir).expect("cleanup clone");
}

fn set_submodule_row(env: &SavedEnv, row: u32) {
    // Every row starts from no caller config at all.
    for key in [
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_KEY_0",
        "GIT_CONFIG_KEY_1",
        "GIT_CONFIG_VALUE_0",
        "GIT_CONFIG_VALUE_1",
        "GIT_CONFIG_PARAMETERS",
    ] {
        env.remove(key);
    }
    match row {
        // it.each opt-in rows: exact protocol.file.allow=always only.
        0 => {
            env.set("GIT_CONFIG_COUNT", "1");
            env.set("GIT_CONFIG_KEY_0", "protocol.file.allow");
            env.set("GIT_CONFIG_VALUE_0", "always");
        }
        1 => env.set("GIT_CONFIG_PARAMETERS", "'protocol.file.allow=always'"),
        2 => env.set("GIT_CONFIG_PARAMETERS", "'protocol.file.allow'='always'"),
        // it.each non-opt-in rows.
        3 => {
            env.set("GIT_CONFIG_COUNT", "1");
            env.set("GIT_CONFIG_KEY_0", "protocol.file.allow");
            env.set("GIT_CONFIG_VALUE_0", "user");
        }
        4 => {
            env.set("GIT_CONFIG_COUNT", "1");
            env.set("GIT_CONFIG_KEY_0", "protocol.ext.allow");
            env.set("GIT_CONFIG_VALUE_0", "always");
        }
        _ => env.set(
            "GIT_CONFIG_PARAMETERS",
            "'foo.bar'='protocol.file.allow=always'",
        ),
    }
}

#[test]
fn excludes_the_file_protocol_from_submodule_initialization() {
    let env = SavedEnv::capture_locked(ENV_KEYS);
    let (_root, root) = setup_root();
    isolate(&env, &root);
    let (_parent, parent_url, _head) = make_parent_with_file_submodule(&root);

    // upstream asserts subprocess env GIT_ALLOW_PROTOCOL=https:http:ssh:git;
    // observable equivalent: the file: submodule is not cloned.
    let dir = clone_expect(&parent_url, None);
    assert!(!dir.join("vendor").join("secret.txt").exists());
    cleanup_temp_dir(&dir).expect("cleanup clone");
}

#[test]
fn allows_the_file_protocol_for_submodules_only_on_explicit_opt_in() {
    let env = SavedEnv::capture_locked(ENV_KEYS);
    let (_root, root) = setup_root();
    isolate(&env, &root);
    let (_parent, parent_url, _head) = make_parent_with_file_submodule(&root);

    for row in 0..3 {
        set_submodule_row(&env, row);
        let dir = clone_expect(&parent_url, None);
        assert!(fetch_submodules(&dir, None, true), "row {row}");
        assert_eq!(
            std::fs::read_to_string(dir.join("vendor").join("secret.txt"))
                .unwrap_or_else(|e| panic!("row {row}: submodule secret missing: {e}")),
            "local data",
            "row {row}"
        );
        cleanup_temp_dir(&dir).expect("cleanup clone");
    }
}

#[test]
fn keeps_submodules_network_only_without_the_exact_opt_in() {
    let env = SavedEnv::capture_locked(ENV_KEYS);
    let (_root, root) = setup_root();
    isolate(&env, &root);
    let (_parent, parent_url, _head) = make_parent_with_file_submodule(&root);

    for row in 3..6 {
        set_submodule_row(&env, row);
        let dir = clone_expect(&parent_url, None);
        fetch_submodules(&dir, None, true);
        assert!(
            !dir.join("vendor").join("secret.txt").exists(),
            "row {row}: file: submodule must stay blocked without exact opt-in"
        );
        cleanup_temp_dir(&dir).expect("cleanup clone");
    }
}

#[cfg(unix)]
#[test]
fn excludes_the_file_protocol_from_submodules_after_the_ssh_fallback() {
    let env = SavedEnv::capture_locked(ENV_KEYS);
    let (_root, root) = setup_root();
    isolate(&env, &root);
    let (_parent, parent_url, _head) = make_parent_with_file_submodule(&root);
    let (bin_dir, _git_log) = fake_git(
        &root,
        &[(
            "https://github.com",
            "fatal: Authentication failed for the remote",
        )],
        &[],
        &[(SSH_URL, parent_url.as_str())],
    );
    let gh_log = fake_gh(&bin_dir, &root, "fail", "ok", &parent_url);
    prepend_path(&env, &bin_dir);

    let dir = clone_expect("https://github.com/Giphy/giphy-codex-skills.git", None);
    fetch_submodules(&dir, None, true);
    let skill_md = std::fs::read_to_string(dir.join("SKILL.md")).expect("read SKILL.md");
    assert!(skill_md.contains("name: parent"), "{skill_md:?}");
    assert!(!dir.join("vendor").join("secret.txt").exists());
    assert!(log_of(&gh_log).contains("auth status -h github.com"));
    cleanup_temp_dir(&dir).expect("cleanup clone");
}

#[test]
fn warns_but_completes_the_clone_when_submodule_initialization_fails() {
    let env = SavedEnv::capture_locked(ENV_KEYS);
    let (_root, root) = setup_root();
    isolate(&env, &root);
    let (_parent, parent_url, _head) = make_parent_with_file_submodule(&root);

    // upstream spies console.warn with the literal below; in-process there is
    // no console seam. Observable equivalent: the clone completes, the
    // parent skill is present, and the failed submodule is absent. The
    // literal is asserted on CLI stderr in git-transport-allowlist.rs:
    // "Failed to initialize Git submodules; installed skills may be incomplete"
    let dir = clone_expect(&parent_url, None);
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let sink = seen.clone();
    let fetched = skills::diagnostics::with_warning_handler(
        move |warning| sink.borrow_mut().push(warning.code.clone()),
        || Ok(fetch_submodules(&dir, None, true)),
    )
    .unwrap();
    assert!(!fetched);
    assert_eq!(*seen.borrow(), ["SKILLS_SUBMODULE_FETCH_FAILED"]);
    let skill_md = std::fs::read_to_string(dir.join("SKILL.md")).expect("read SKILL.md");
    assert!(skill_md.contains("name: parent"), "{skill_md:?}");
    assert!(!dir.join("vendor").join("secret.txt").exists());
    cleanup_temp_dir(&dir).expect("cleanup clone");
}

#[cfg(unix)]
#[test]
fn falls_back_to_gh_repo_clone_for_github_https_auth_failures() {
    let env = SavedEnv::capture_locked(ENV_KEYS);
    let (_root, root) = setup_root();
    isolate(&env, &root);
    let (_dir, fixture_url, fixture_head) = create_repo(
        &root,
        "source",
        &[
            ("SKILL.md", "---\nname: demo\ndescription: demo\n---\n"),
            ("file.txt", "demo-content\n"),
        ],
    );
    let (bin_dir, _git_log) = fake_git(&root, &[("https://github.com", SAML_STDERR)], &[], &[]);
    let gh_log = fake_gh(&bin_dir, &root, "https", "ok", &fixture_url);
    prepend_path(&env, &bin_dir);

    let dir = clone_expect("https://github.com/Giphy/giphy-codex-skills.git", None);
    assert_eq!(
        std::fs::read_to_string(dir.join("file.txt")).expect("read file.txt"),
        "demo-content\n"
    );
    assert_eq!(
        get_head_commit(&dir).expect("head"),
        Some(fixture_head.clone())
    );
    let gh_log = log_of(&gh_log);
    assert!(gh_log.contains("auth status -h github.com"), "{gh_log:?}");
    assert!(
        gh_log.contains(&format!(
            "repo clone Giphy/giphy-codex-skills {} -- --depth=1",
            dir.display()
        )),
        "{gh_log:?}"
    );
    assert!(
        gh_log.contains("GIT_CONFIG_PARAMETERS='core.hooksPath=/dev/null' 'core.fsmonitor=false'"),
        "{gh_log:?}"
    );
    cleanup_temp_dir(&dir).expect("cleanup clone");
}

#[cfg(unix)]
#[test]
fn uses_the_enterprise_host_for_gh_authentication_fallback() {
    let fx = clone_fx(
        &[("SKILL.md", "---\nname: demo\ndescription: demo\n---\n")],
        &[("https://github.example.com", "fatal: Authentication failed")],
        &[],
        None,
        "https",
        "ok",
        &[("GH_HOST", "github.example.com")],
    );
    let _env = &fx.env;
    let _fixture_url = &fx.fixture_url;
    let _fixture_head = &fx.fixture_head;
    let gh_log = &fx.gh_log;
    let _git_log = &fx.git_log;
    let _root = &fx.root;

    let dir = clone_expect("https://github.example.com/acme/agent-skills.git", None);
    let gh_log = log_of(gh_log);
    assert!(
        gh_log.contains("auth status -h github.example.com"),
        "{gh_log:?}"
    );
    assert!(
        gh_log.contains(&format!(
            "repo clone acme/agent-skills {} -- --depth=1",
            dir.display()
        )),
        "{gh_log:?}"
    );
    cleanup_temp_dir(&dir).expect("cleanup clone");
}

#[cfg(unix)]
#[test]
fn falls_back_to_ssh_when_gh_clone_is_unavailable_or_fails() {
    let fx = clone_fx(
        &[("SKILL.md", "---\nname: demo\ndescription: demo\n---\n")],
        &[("https://github.com", "fatal: Authentication failed")],
        &[],
        Some(SSH_URL),
        "ssh",
        "fail",
        &[],
    );
    let _env = &fx.env;
    let _fixture_url = &fx.fixture_url;
    let fixture_head = &fx.fixture_head;
    let gh_log = &fx.gh_log;
    let git_log = &fx.git_log;
    let _root = &fx.root;

    let dir = clone_expect("https://github.com/Giphy/giphy-codex-skills.git", None);
    assert_eq!(
        get_head_commit(&dir).expect("head"),
        Some(fixture_head.clone())
    );
    let gh_log = log_of(gh_log);
    assert!(gh_log.contains("auth status -h github.com"), "{gh_log:?}");
    assert!(
        gh_log.contains("repo clone git@github.com:Giphy/giphy-codex-skills.git"),
        "{gh_log:?}"
    );
    let git_log = log_of(git_log);
    assert!(
        git_log.contains("git@github.com:Giphy/giphy-codex-skills.git"),
        "{git_log:?}"
    );
    // upstream asserts the SSH client env carries this exact default.
    assert!(
        git_log.contains("GIT_SSH_COMMAND=ssh -o BatchMode=yes"),
        "{git_log:?}"
    );
    cleanup_temp_dir(&dir).expect("cleanup clone");
}

#[cfg(unix)]
#[test]
fn surfaces_a_targeted_saml_sso_message_when_all_fallbacks_fail() {
    let fx = clone_fx(
        &[("SKILL.md", "---\nname: demo\ndescription: demo\n---\n")],
        &[("https://github.com", SAML_STDERR)],
        &[(SSH_URL, "Permission denied (publickey).")],
        None,
        "fail",
        "ok",
        &[],
    );
    let _env = &fx.env;
    let _fixture_url = &fx.fixture_url;
    let _fixture_head = &fx.fixture_head;
    let _gh_log = &fx.gh_log;
    let _git_log = &fx.git_log;
    let _root = &fx.root;

    let err = clone_repo(
        "https://github.com/Giphy/giphy-codex-skills.git",
        None,
        &CloneOptions::default(),
    )
    .expect_err("all fallbacks fail");
    assert_eq!(err.code, "SKILLS_GIT_SAML_SSO_BLOCKED");
    assert_eq!(err.message, SAML_MESSAGE);
}

#[cfg(unix)]
#[test]
fn injects_gitea_token_as_a_scoped_header_without_putting_it_in_the_url() {
    let env = SavedEnv::capture_locked(ENV_KEYS);
    let (_root, root) = setup_root();
    isolate(&env, &root);
    let (_dir, fixture_url, _head) = create_repo(
        &root,
        "source",
        &[("SKILL.md", "---\nname: demo\ndescription: demo\n---\n")],
    );
    let (bin_dir, git_log) = fake_git(
        &root,
        &[],
        &[],
        &[(
            "https://gitea.example.com/acme/skills.git",
            fixture_url.as_str(),
        )],
    );
    prepend_path(&env, &bin_dir);
    env.set("GITEA_TOKEN", "test-token-123");
    env.set("GIT_CONFIG_PARAMETERS", "'url.example.insteadOf=base'");

    let dir = clone_expect("https://gitea.example.com/acme/skills.git", None);
    assert!(dir.join("SKILL.md").exists());
    let git_log = log_of(&git_log);
    // The clone URL handed to git is exact and token-free...
    assert!(
        git_log.contains("https://gitea.example.com/acme/skills.git"),
        "{git_log:?}"
    );
    // ...the token travels only as a scoped Authorization header...
    assert!(git_log.contains("url.example.insteadOf"), "{git_log:?}");
    assert!(
        git_log.contains(
            "http.https://gitea.example.com.extraHeader=Authorization: Basic dGVzdC10b2tlbi0xMjM6"
        ),
        "{git_log:?}"
    );
    // ...and the raw token never appears in argv or env.
    assert!(!git_log.contains("test-token-123"), "{git_log:?}");
    cleanup_temp_dir(&dir).expect("cleanup clone");
}

#[cfg(unix)]
#[test]
fn does_not_retry_ssh_for_a_private_gitea_https_clone_that_fails_auth() {
    let fx = clone_fx(
        &[("SKILL.md", "---\nname: demo\ndescription: demo\n---\n")],
        &[("https://gitea.example.com", "fatal: Authentication failed")],
        &[],
        None,
        "https",
        "ok",
        &[],
    );
    let _env = &fx.env;
    let _fixture_url = &fx.fixture_url;
    let _fixture_head = &fx.fixture_head;
    let gh_log = &fx.gh_log;
    let git_log = &fx.git_log;
    let _root = &fx.root;

    let err = clone_repo(
        "https://gitea.example.com/acme/skills.git",
        None,
        &CloneOptions::default(),
    )
    .expect_err("gitea auth failure");
    assert_eq!(err.code, "SKILLS_GIT_AUTH_FAILED");
    assert_eq!(
        err.message,
        "Could not access https://gitea.example.com/acme/skills.git.\n  - Check the repository URL. The repository may have been renamed or deleted.\n  - For private repos, ensure you have access\n  - For SSH: Check your keys with 'ssh -T git@gitea.example.com'\n  - For HTTPS: configure git credentials or set GITEA_TOKEN"
    );
    // upstream: primary clone ran exactly once; gh was never invoked.
    let git_log = log_of(git_log);
    let clone_invocations = git_log
        .lines()
        .filter(|line| line.starts_with("ARGV clone") || line.contains(" clone "))
        .count();
    assert_eq!(clone_invocations, 1, "{git_log:?}");
    assert_eq!(log_of(gh_log), "");
}

#[cfg(unix)]
#[test]
fn does_not_try_gh_fallback_for_gitlab_clone_urls() {
    let fx = clone_fx(
        &[("SKILL.md", "---\nname: demo\ndescription: demo\n---\n")],
        &[(
            "https://gitlab.com",
            "fatal: unable to access repo: The requested URL returned error: 403",
        )],
        &[],
        None,
        "https",
        "ok",
        &[],
    );
    let _env = &fx.env;
    let _fixture_url = &fx.fixture_url;
    let _fixture_head = &fx.fixture_head;
    let gh_log = &fx.gh_log;
    let _git_log = &fx.git_log;
    let _root = &fx.root;

    let err = clone_repo(
        "https://gitlab.com/Giphy/giphy-codex-skills.git",
        None,
        &CloneOptions::default(),
    )
    .expect_err("gitlab auth failure");
    assert_eq!(err.code, "SKILLS_GIT_AUTH_FAILED");
    assert_eq!(
        err.message,
        "Could not access https://gitlab.com/Giphy/giphy-codex-skills.git.\n  - Check the repository URL. The repository may have been renamed or deleted.\n  - For private repos, ensure you have access\n  - For SSH: Check your keys with 'ssh -T git@gitlab.com'\n  - For HTTPS: configure git credentials"
    );
    assert_eq!(log_of(gh_log), "");
}

#[cfg(unix)]
#[test]
fn does_not_try_gh_fallback_for_github_ssh_clone_urls() {
    let fx = clone_fx(
        &[("SKILL.md", "---\nname: demo\ndescription: demo\n---\n")],
        &[],
        &[(SSH_URL, "Permission denied (publickey).")],
        None,
        "https",
        "ok",
        &[],
    );
    let _env = &fx.env;
    let _fixture_url = &fx.fixture_url;
    let _fixture_head = &fx.fixture_head;
    let gh_log = &fx.gh_log;
    let _git_log = &fx.git_log;
    let _root = &fx.root;

    let err = clone_repo(SSH_URL, None, &CloneOptions::default()).expect_err("ssh auth failure");
    assert_eq!(err.code, "SKILLS_GIT_AUTH_FAILED");
    assert_eq!(
        err.message,
        "Could not access git@github.com:Giphy/giphy-codex-skills.git.\n  - Check the repository URL. The repository may have been renamed or deleted.\n  - For private repos, ensure you have access\n  - Retry with SSH: skills add git@github.com:Giphy/giphy-codex-skills.git\n  - Check access with: ssh -T git@github.com or `gh auth status -h github.com`"
    );
    assert_eq!(log_of(gh_log), "");
}

#[test]
fn reads_a_locked_skill_folder_tree_hash_from_an_authenticated_clone() {
    let env = SavedEnv::capture_locked(ENV_KEYS);
    let (_root, root) = setup_root();
    isolate(&env, &root);
    let (dir, _url, _head) = create_repo(
        &root,
        "source",
        &[(
            "skills/private-skill/SKILL.md",
            "---\nname: private-skill\ndescription: x\n---\n",
        )],
    );
    // upstream mock: execFile returns 'a'.repeat(40) and asserts argv
    // `git -C /tmp/private-repo rev-parse --verify --end-of-options
    // HEAD:skills/private-skill`. Real reference: the fixture's own
    // rev-parse of the same revision.
    let expected = git_ok(&root, &dir, &["rev-parse", "HEAD:skills/private-skill"]);
    assert_eq!(expected.len(), 40);
    assert_eq!(
        get_git_tree_hash(&dir, "skills/private-skill/SKILL.md").expect("tree hash"),
        Some(expected)
    );
    assert_eq!(
        get_git_tree_hash(&dir, "skills/missing/SKILL.md").expect("missing tree hash"),
        None
    );
}

#[test]
fn rejects_the_command_executing_ext_transport_before_invoking_git() {
    let err = clone_repo("ext::sh -c id", None, &CloneOptions::default())
        .expect_err("ext transport must be rejected");
    assert_eq!(err.code, "SKILLS_UNSUPPORTED_GIT_TRANSPORT");
    assert_eq!(err.message, "Unsupported Git transport: ext");
}

#[test]
fn rejects_unsafe_clone_urls_before_invoking_git() {
    for url in [
        "-oProxyCommand=x",
        "--upload-pack=x",
        "",
        "https://example.com/a\nb",
        "a\0b",
    ] {
        let err = clone_repo(url, None, &CloneOptions::default()).expect_err("unsafe URL");
        assert_eq!(err.code, "SKILLS_GIT_CLONE_FAILED", "{url:?}");
        assert_eq!(
            err.message,
            format!("Failed to clone {url}: Refusing unsafe git URL"),
            "{url:?}"
        );
    }
}

#[test]
fn rejects_unsafe_refs_before_invoking_git() {
    for reference in ["-x", "--upload-pack=x", "", "main\nother"] {
        let err = clone_repo(
            "https://github.com/acme/skills.git",
            Some(reference),
            &CloneOptions::default(),
        )
        .expect_err("unsafe ref");
        assert_eq!(err.code, "SKILLS_GIT_CLONE_FAILED", "{reference:?}");
        assert_eq!(
            err.message,
            "Failed to clone https://github.com/acme/skills.git: Refusing unsafe git ref",
            "{reference:?}"
        );
    }
}

#[cfg(unix)]
#[test]
fn ends_clone_options_with_double_dash_so_url_is_never_parsed_as_option() {
    let env = SavedEnv::capture_locked(ENV_KEYS);
    let (_root, root) = setup_root();
    isolate(&env, &root);
    let (_dir, fixture_url, fixture_head) = create_repo(
        &root,
        "source",
        &[("SKILL.md", "---\nname: demo\ndescription: demo\n---\n")],
    );
    let (bin_dir, git_log) = fake_git(&root, &[], &[], &[]);
    prepend_path(&env, &bin_dir);

    let dir = clone_expect(&fixture_url, Some("main"));
    assert_eq!(
        get_head_commit(&dir).expect("head"),
        Some(fixture_head.clone())
    );
    let git_log = log_of(&git_log);
    assert!(git_log.contains("--branch main --"), "{git_log:?}");
    cleanup_temp_dir(&dir).expect("cleanup clone");
}

#[cfg(unix)]
#[test]
fn does_not_enable_high_risk_unsafe_git_options() {
    let env = SavedEnv::capture_locked(ENV_KEYS);
    let (_root, root) = setup_root();
    isolate(&env, &root);
    let (_dir, fixture_url, _head) = create_repo(
        &root,
        "source",
        &[("SKILL.md", "---\nname: demo\ndescription: demo\n---\n")],
    );
    let (bin_dir, git_log) = fake_git(&root, &[], &[], &[]);
    prepend_path(&env, &bin_dir);

    // upstream asserts simple-git's allowUnsafePack/Exec/TemplateDir/Submodule/
    // Alias flags are absent from the client options. Rust has no
    // simple-git flag surface; the observable equivalent is that the
    // git argv for a plain clone carries none of those capabilities.
    let dir = clone_expect(&fixture_url, None);
    assert!(dir.join("SKILL.md").exists());
    let git_log = log_of(&git_log);
    assert!(!git_log.contains("--template"), "{git_log:?}");
    assert!(!git_log.contains("--upload-pack"), "{git_log:?}");
    assert!(!git_log.contains("alias."), "{git_log:?}");
    cleanup_temp_dir(&dir).expect("cleanup clone");
}

#[test]
fn resolves_relative_path_bearing_git_env_vars_against_the_caller_cwd() {
    let env = SavedEnv::capture_locked(ENV_KEYS);
    let (_root, root) = setup_root();
    isolate(&env, &root);
    env.set("GIT_EXEC_PATH", ".githooks");
    env.set("GIT_TEMPLATE_DIR", "templates");
    env.set("GIT_CONFIG_GLOBAL", ".gitconfig");
    env.set("GIT_CONFIG_SYSTEM", "");

    // upstream asserts the env object handed to both the clone client and the
    // submodule client; Rust exposes the same rebased map directly.
    let cwd = std::env::current_dir().expect("cwd");
    let expected_exec = cwd.join(".githooks").to_string_lossy().into_owned();
    let expected_template = cwd.join("templates").to_string_lossy().into_owned();
    let expected_global = cwd.join(".gitconfig").to_string_lossy().into_owned();
    let rebased = git_env_for_other_repo();
    assert_eq!(
        env_get(&rebased, "GIT_EXEC_PATH"),
        Some(expected_exec.as_str())
    );
    assert_eq!(
        env_get(&rebased, "GIT_TEMPLATE_DIR"),
        Some(expected_template.as_str())
    );
    assert_eq!(
        env_get(&rebased, "GIT_CONFIG_GLOBAL"),
        Some(expected_global.as_str())
    );
    assert_eq!(env_get(&rebased, "GIT_CONFIG_SYSTEM"), Some(""));
}

#[test]
fn falls_back_to_a_commit_sha_fetch_when_branch_reports_a_missing_ref() {
    let env = SavedEnv::capture_locked(ENV_KEYS);
    let (_root, root) = setup_root();
    isolate(&env, &root);
    let (_dir, fixture_url, fixture_head) = create_repo(
        &root,
        "source",
        &[("SKILL.md", "---\nname: demo\ndescription: demo\n---\n")],
    );

    // Real chain: `git clone --branch <sha>` fails with the missing-ref
    // message, then cloneAtSha init/remote-add/fetch/checkout runs.
    let dir = clone_expect(&fixture_url, Some(&fixture_head));
    assert_eq!(
        get_head_commit(&dir).expect("head"),
        Some(fixture_head.clone())
    );
    assert!(dir.join("SKILL.md").exists());
    cleanup_temp_dir(&dir).expect("cleanup clone");
}

#[cfg(unix)]
#[test]
fn overrides_a_translated_user_locale_with_lc_all_c_for_every_git_client() {
    let env = SavedEnv::capture_locked(ENV_KEYS);
    let (_root, root) = setup_root();
    isolate(&env, &root);
    env.set("LC_ALL", "ko_KR.UTF-8");
    let (_dir, fixture_url, fixture_head) = create_repo(
        &root,
        "source",
        &[("SKILL.md", "---\nname: demo\ndescription: demo\n---\n")],
    );
    let (bin_dir, git_log) = fake_git(&root, &[], &[], &[]);
    prepend_path(&env, &bin_dir);

    // upstream asserts both clients received LC_ALL=C; the fake git logs the
    // env of every delegated invocation (clone + SHA fetch clients).
    let dir = clone_expect(&fixture_url, Some(&fixture_head));
    assert_eq!(
        get_head_commit(&dir).expect("head"),
        Some(fixture_head.clone())
    );
    let git_log = log_of(&git_log);
    assert!(git_log.contains("LC_ALL=C"), "{git_log:?}");
    assert!(!git_log.contains("ko_KR.UTF-8"), "{git_log:?}");
    cleanup_temp_dir(&dir).expect("cleanup clone");
}

#[cfg(unix)]
#[test]
fn enables_core_longpaths_on_the_commit_sha_fetch_and_checkout() {
    let env = SavedEnv::capture_locked(ENV_KEYS);
    let (_root, root) = setup_root();
    isolate(&env, &root);
    let (_dir, fixture_url, fixture_head) = create_repo(
        &root,
        "source",
        &[("SKILL.md", "---\nname: demo\ndescription: demo\n---\n")],
    );
    let (bin_dir, git_log) = fake_git(&root, &[], &[], &[]);
    prepend_path(&env, &bin_dir);

    let dir = clone_expect(&fixture_url, Some(&fixture_head));
    assert_eq!(
        get_head_commit(&dir).expect("head"),
        Some(fixture_head.clone())
    );
    // upstream asserts the second simple-git client carried the config; the
    // fake git log captures argv (-c) and GIT_CONFIG_PARAMETERS alike.
    let git_log = log_of(&git_log);
    assert!(git_log.contains("core.longpaths=true"), "{git_log:?}");
    cleanup_temp_dir(&dir).expect("cleanup clone");
}

#[cfg(unix)]
#[test]
fn does_not_attempt_the_sha_fetch_for_a_non_sha_ref() {
    let env = SavedEnv::capture_locked(ENV_KEYS);
    let (_root, root) = setup_root();
    isolate(&env, &root);
    let (_dir, fixture_url, _head) = create_repo(
        &root,
        "source",
        &[("SKILL.md", "---\nname: demo\ndescription: demo\n---\n")],
    );
    let (bin_dir, git_log) = fake_git(&root, &[], &[], &[]);
    prepend_path(&env, &bin_dir);

    let err = clone_repo(&fixture_url, Some("deadbeef"), &CloneOptions::default())
        .expect_err("missing branch must fail");
    assert_eq!(err.code, "SKILLS_GIT_CLONE_FAILED");
    assert!(
        err.message
            .starts_with(&format!("Failed to clone {fixture_url}: ")),
        "{err:?}"
    );
    assert!(
        err.message
            .contains("Remote branch deadbeef not found in upstream origin"),
        "{err:?}"
    );
    // upstream: only the primary --branch client is constructed (no SHA-fetch
    // client); observable equivalent: no `fetch` invocation was logged.
    let git_log = log_of(&git_log);
    assert!(!git_log.contains(" fetch "), "{git_log:?}");
    assert!(!git_log.contains("ARGV fetch"), "{git_log:?}");
}

#[cfg(unix)]
#[test]
fn reports_the_sha_fetch_error_when_the_fallback_fails() {
    let env = SavedEnv::capture_locked(ENV_KEYS);
    let (_root, root) = setup_root();
    isolate(&env, &root);
    let (_dir, fixture_url, _head) = create_repo(
        &root,
        "source",
        &[("SKILL.md", "---\nname: demo\ndescription: demo\n---\n")],
    );
    let (bin_dir, git_log) = fake_git(&root, &[], &[], &[]);
    prepend_path(&env, &bin_dir);

    let bogus_sha = "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef";
    let err = clone_repo(&fixture_url, Some(bogus_sha), &CloneOptions::default())
        .expect_err("bogus SHA must fail");
    assert_eq!(err.code, "SKILLS_GIT_CLONE_FAILED", "{err:?}");
    assert!(
        err.message.contains(&format!("not our ref {bogus_sha}")),
        "{err:?}"
    );
    assert!(!err.message.contains("Remote branch"), "{err:?}");
    let git_log = log_of(&git_log);
    assert!(
        git_log.contains(&format!("fetch --depth 1 origin {bogus_sha}")),
        "{git_log:?}"
    );
}

#[cfg(unix)]
#[test]
fn does_not_attempt_the_sha_fetch_when_the_failure_is_not_a_missing_ref() {
    let env = SavedEnv::capture_locked(ENV_KEYS);
    let (_root, root) = setup_root();
    isolate(&env, &root);
    let (_dir, fixture_url, _head) = create_repo(
        &root,
        "source",
        &[("SKILL.md", "---\nname: demo\ndescription: demo\n---\n")],
    );
    let (bin_dir, git_log) = fake_git(
        &root,
        &[("https://gitlab.com", "fatal: Authentication failed")],
        &[],
        &[],
    );
    prepend_path(&env, &bin_dir);

    let err = clone_repo(
        "https://gitlab.com/group/repo.git",
        Some(FULL_SHA),
        &CloneOptions::default(),
    )
    .expect_err("auth failure must not trigger SHA fetch");
    assert_eq!(err.code, "SKILLS_GIT_AUTH_FAILED");
    assert_eq!(
        err.message,
        "Could not access https://gitlab.com/group/repo.git.\n  - Check the repository URL. The repository may have been renamed or deleted.\n  - For private repos, ensure you have access\n  - For SSH: Check your keys with 'ssh -T git@gitlab.com'\n  - For HTTPS: configure git credentials"
    );
    let git_log = log_of(&git_log);
    assert!(!git_log.contains(" fetch "), "{git_log:?}");
    assert!(!git_log.contains("ARGV fetch"), "{git_log:?}");
    let _ = fixture_url;
}

#[cfg(unix)]
#[test]
fn points_self_hosted_ssh_failures_at_the_real_host_and_the_ssh_form_for_a_port() {
    let port_url = "git@git.example.com:10022/team/skills.git";
    let hint = "skills add ssh://git@git.example.com:10022/team/skills.git";
    let host_key = "Host key verification failed.";
    let denied = "Permission denied (publickey).";
    let deploy_url = "deploy@git.example.com:team/skills.git";
    let _fx = clone_fx(
        &[("SKILL.md", "---\nname: demo\ndescription: demo\n---\n")],
        &[],
        &[
            (port_url, denied),
            ("git@git.example.com:team/skills.git", host_key),
            ("git@git.example.com:0/team/skills.git", host_key),
            ("git@git.example.com:99999/team/skills.git", host_key),
            ("git@git.example.com:2222/team/skills.git", host_key),
            (deploy_url, denied),
        ],
        None,
        "https",
        "ok",
        &[],
    );
    let clone = |url: &str| clone_repo(url, None, &CloneOptions::default()).unwrap_err();

    let auth = clone(port_url);
    assert_eq!(auth.code, "SKILLS_GIT_AUTH_FAILED");
    assert!(auth.message.contains("ssh -T git@git.example.com'"));
    assert!(!auth.message.contains("github.com"), "{}", auth.message);
    assert!(auth.fix.unwrap().contains(hint));

    let failed = clone("git@git.example.com:2222/team/skills.git");
    assert_eq!(failed.code, "SKILLS_GIT_CLONE_FAILED");
    assert!(failed
        .fix
        .unwrap()
        .contains("skills add ssh://git@git.example.com:2222/team/skills.git"));

    let deploy = clone(deploy_url);
    assert!(
        deploy.message.contains("ssh -T git@git.example.com'"),
        "{}",
        deploy.message
    );

    for url in [
        "git@git.example.com:team/skills.git",
        "git@git.example.com:0/team/skills.git",
        "git@git.example.com:99999/team/skills.git",
    ] {
        assert_eq!(clone(url).fix, None, "{url}");
    }
}
