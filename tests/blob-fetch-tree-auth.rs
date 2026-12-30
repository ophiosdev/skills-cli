//!
//! upstream mocks `fetch` with queued responses and `execFile` for `gh api`, and
//! passes token-resolver callbacks (`getToken`) plus an explicit host to
//! `fetchRepoTree`/`fetchTreeCommit`/`tryBlobInstall`. Rust signatures have
//! none of those parameters:
//! - token resolver count -> the token comes from `GITHUB_TOKEN` env; the
//!   observable equivalent is which recorded requests carry
//!   `Authorization: Bearer <token>` (and when the resolver would have run).
//! - explicit host parameter -> `GH_HOST` env for `fetch_repo_tree`; the
//!   `tryBlobInstall` cases assert the upstream rule that tryBlobInstall stays on
//!   github.com (gh `--hostname github.com`) even with `GH_HOST` set.
//! - GitHub API base -> `SKILLS_GITHUB_API_URL` localhost server; full-URL
//!   assertions become exact path assertions on that server.
//! - `gh api` -> fake `gh` script on PATH (unix) logging its argv.
//!   upstream `null` maps to `Err` for `fetch_repo_tree` (returns `Result<RepoTree>`)
//!   and to `Ok(None)` for `fetch_tree_commit`/`try_blob_install`.
mod common;

use skills::sources::blob::{RepoTree, TreeEntry, TryBlobInstallOptions};

use common::env_guard;
use common::{gh_log_lines, path_with, EnvGuard, Resp, TestServer as Server};

#[cfg(unix)]
fn fake_gh(dir: &std::path::Path, stdout_file: Option<&std::path::Path>) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let log = dir.join("gh.log");
    if let Some(file) = stdout_file {
        std::fs::write(file, sample_tree_json()).unwrap();
    }
    let script = bin.join("gh");
    std::fs::write(
        &script,
        "#!/bin/sh\necho \"$@\" >> \"$GH_FAKE_LOG\"\nif [ -n \"$GH_FAKE_STDOUT\" ] && [ -f \"$GH_FAKE_STDOUT\" ]; then cat \"$GH_FAKE_STDOUT\"; exit 0; fi\necho 'gh is not authenticated' >&2\nexit 1\n",
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    log
}

#[cfg(unix)]
fn has_flag_pair(line: &str, flag: &str, value: &str) -> bool {
    let tokens: Vec<&str> = line.split_whitespace().collect();
    tokens.windows(2).any(|w| w[0] == flag && w[1] == value)
}

fn sample_tree_json() -> String {
    serde_json::json!({
        "sha": "deadbeef",
        "tree": [
            { "path": "README.md", "type": "blob", "sha": "aaaa" },
            { "path": "skills", "type": "tree", "sha": "bbbb" },
        ],
    })
    .to_string()
}

fn sample_tree(sha: &str, branch: &str) -> RepoTree {
    RepoTree {
        sha: sha.to_string(),
        branch: branch.to_string(),
        tree: vec![
            TreeEntry {
                path: "README.md".to_string(),
                ty: "blob".to_string(),
                sha: "aaaa".to_string(),
                size: None,
                mode: None,
            },
            TreeEntry {
                path: "skills".to_string(),
                ty: "tree".to_string(),
                sha: "bbbb".to_string(),
                size: None,
                mode: None,
            },
        ],
    }
}

fn sample_resp(sha: &str) -> Resp {
    let mut value: serde_json::Value = serde_json::from_str(&sample_tree_json()).unwrap();
    value["sha"] = serde_json::Value::String(sha.to_string());
    Resp::json(200, value)
}

fn api_env<'a>(
    base: &'a str,
    extra: &'a [(&'a str, Option<String>)],
) -> Vec<(&'a str, Option<String>)> {
    let mut pairs: Vec<(&str, Option<String>)> = vec![
        ("SKILLS_GITHUB_API_URL", Some(base.to_string())),
        ("SKILLS_DOWNLOAD_URL", Some(base.to_string())),
        ("SKILLS_RAW_URL", Some(base.to_string())),
        ("SKILLS_GITHUB_RAW_URL", Some(base.to_string())),
        ("GH_TOKEN", None),
        ("GH_HOST", None),
    ];
    pairs.extend(extra.iter().cloned());
    pairs
}

#[cfg(unix)]
struct GhSetup {
    _dir: tempfile::TempDir,
    gh_log: std::path::PathBuf,
    server: Server,
    _guard: EnvGuard,
}

#[cfg(unix)]
fn gh_setup(
    responses: Vec<Resp>,
    fallback: Resp,
    token: Option<&str>,
    stdout: bool,
    extra: &[(&str, Option<String>)],
) -> GhSetup {
    let dir = tempfile::tempdir().unwrap();
    let stdout_file = dir.path().join("gh-stdout.json");
    let gh_log = fake_gh(dir.path(), stdout.then_some(&stdout_file));
    let bin = dir.path().join("bin");
    let server = Server::queue(responses, fallback);
    let mut pairs: Vec<(&str, Option<String>)> = vec![
        ("GITHUB_TOKEN", token.map(str::to_string)),
        ("PATH", Some(path_with(&bin))),
        ("GH_FAKE_LOG", Some(gh_log.to_string_lossy().into_owned())),
    ];
    if stdout {
        pairs.push((
            "GH_FAKE_STDOUT",
            Some(stdout_file.to_string_lossy().into_owned()),
        ));
    }
    pairs.extend(extra.iter().cloned());
    let _guard = env_guard(&api_env(&server.base, &pairs));
    skills::sources::blob::reset_repo_tree_auth_state();
    GhSetup {
        _dir: dir,
        gh_log,
        server,
        _guard,
    }
}

fn commit_setup(responses: Vec<Resp>) -> (Server, EnvGuard) {
    let server = Server::queue(responses, Resp::not_found());
    let guard = env_guard(&api_env(&server.base, &[("GITHUB_TOKEN", None)]));
    skills::sources::blob::reset_repo_tree_auth_state();
    (server, guard)
}

#[cfg(unix)]
#[test]
fn unauthenticated_success_skips_token_resolver_and_gh() {
    let fx = gh_setup(
        vec![sample_resp("deadbeef")],
        Resp::not_found(),
        Some("should-not-be-called"),
        false,
        &[],
    );
    let server = &fx.server;
    let gh_log = &fx.gh_log;

    let tree =
        skills::sources::blob::fetch_repo_tree("vercel/skills", Some("main")).expect("unauth tree");

    assert_eq!(tree, sample_tree("deadbeef", "main"));
    let recorded = server.recorded();
    assert_eq!(recorded.len(), 1);
    assert_eq!(
        recorded[0].path,
        "/repos/vercel/skills/git/trees/main?recursive=1"
    );
    assert_eq!(recorded[0].authorization, None);
    assert_eq!(gh_log_lines(gh_log).len(), 0);
}

#[cfg(unix)]
#[test]
fn rate_limit_retry_uses_env_token_with_bearer() {
    let fx = gh_setup(
        vec![Resp::rate_limited(), sample_resp("deadbeef")],
        Resp::not_found(),
        Some("ghp_fake_token"),
        false,
        &[],
    );
    let server = &fx.server;
    let gh_log = &fx.gh_log;

    let tree = skills::sources::blob::fetch_repo_tree("vercel/skills", Some("main"))
        .expect("authenticated retry");

    assert_eq!(tree.sha, "deadbeef");
    let recorded = server.recorded();
    assert_eq!(recorded.len(), 2);
    assert_eq!(
        server.paths(),
        [
            "/repos/vercel/skills/git/trees/main?recursive=1",
            "/repos/vercel/skills/git/trees/main?recursive=1",
        ]
    );
    assert_eq!(recorded[0].authorization, None);
    assert_eq!(
        recorded[1].authorization.as_deref(),
        Some("Bearer ghp_fake_token")
    );
    assert_eq!(gh_log_lines(gh_log).len(), 0);
}

#[cfg(unix)]
#[test]
fn non_rate_limit_403_never_invokes_token_or_gh() {
    let fx = gh_setup(
        vec![],
        Resp::permission_denied(),
        Some("should-not-be-called"),
        false,
        &[],
    );
    let server = &fx.server;
    let gh_log = &fx.gh_log;

    let result = skills::sources::blob::fetch_repo_tree("private/repo", None);

    assert!(result.is_err());
    assert_eq!(
        server.paths(),
        [
            "/repos/private/repo/git/trees/HEAD?recursive=1",
            "/repos/private/repo/git/trees/main?recursive=1",
            "/repos/private/repo/git/trees/master?recursive=1",
        ]
    );
    for req in server.recorded() {
        assert_eq!(req.authorization, None);
    }
    assert_eq!(gh_log_lines(gh_log).len(), 0);
}

#[cfg(unix)]
#[test]
fn private_repo_404_retry_uses_env_token() {
    let fx = gh_setup(
        vec![Resp::not_found(), sample_resp("deadbeef")],
        Resp::not_found(),
        Some("ghp_fake_token"),
        false,
        &[],
    );
    let server = &fx.server;
    let gh_log = &fx.gh_log;

    let tree = skills::sources::blob::fetch_repo_tree("private/repo", Some("master"))
        .expect("authenticated retry");

    assert_eq!(tree, sample_tree("deadbeef", "master"));
    let recorded = server.recorded();
    assert_eq!(recorded.len(), 2);
    assert_eq!(recorded[0].authorization, None);
    assert_eq!(
        recorded[1].authorization.as_deref(),
        Some("Bearer ghp_fake_token")
    );
    assert_eq!(gh_log_lines(gh_log).len(), 0);
}

#[cfg(unix)]
#[test]
fn gh_api_fallback_returns_private_tree_without_exporting_credential() {
    let fx = gh_setup(vec![Resp::not_found()], Resp::not_found(), None, true, &[]);
    let server = &fx.server;
    let gh_log = &fx.gh_log;

    let tree =
        skills::sources::blob::fetch_repo_tree("private/repo", Some("main")).expect("gh api tree");

    assert_eq!(tree, sample_tree("deadbeef", "main"));
    let gh_lines = gh_log_lines(gh_log);
    assert_eq!(gh_lines.len(), 1, "gh log: {gh_lines:?}");
    let tokens: Vec<&str> = gh_lines[0].split_whitespace().collect();
    assert!(tokens.contains(&"api"), "gh args: {tokens:?}");
    assert!(
        tokens.contains(&"repos/private/repo/git/trees/main?recursive=1"),
        "gh args: {tokens:?}"
    );
    assert!(!tokens.contains(&"auth"), "gh args: {tokens:?}");
    assert!(!tokens.contains(&"token"), "gh args: {tokens:?}");
    assert_eq!(server.recorded().len(), 1);
}

#[cfg(unix)]
#[test]
fn gh_host_enterprise_hostname_used_for_gh_api() {
    // upstream also asserts the fetch URL is https://github.example.com/api/v3/...;
    // with SKILLS_GITHUB_API_URL the host becomes the localhost base, so the
    // enterprise selection is asserted through the gh --hostname argument
    // and the exact request path instead.
    let fx = gh_setup(
        vec![Resp::not_found()],
        Resp::not_found(),
        None,
        true,
        &[("GH_HOST", Some("github.example.com".to_string()))],
    );
    let server = &fx.server;
    let gh_log = &fx.gh_log;

    let tree =
        skills::sources::blob::fetch_repo_tree("private/repo", Some("main")).expect("gh api tree");

    assert_eq!(tree.sha, "deadbeef");
    assert_eq!(
        server.paths(),
        ["/repos/private/repo/git/trees/main?recursive=1"]
    );
    let gh_lines = gh_log_lines(gh_log);
    assert_eq!(gh_lines.len(), 1, "gh log: {gh_lines:?}");
    assert!(
        has_flag_pair(&gh_lines[0], "--hostname", "github.example.com"),
        "gh args: {}",
        gh_lines[0]
    );
}

#[cfg(unix)]
#[test]
fn explicit_github_com_host_keeps_token_off_gh_host() {
    // upstream passes host 'github.com' explicitly while GH_HOST points elsewhere
    // and asserts every URL starts with https://api.github.com/. Rust has
    // no host parameter; the observable parts are: requests go to the
    // github.com API base (here the localhost SKILLS_GITHUB_API_URL stand-in,
    // path /repos/...) and the retry carries the token there.
    let fx = gh_setup(
        vec![Resp::not_found(), sample_resp("deadbeef")],
        Resp::not_found(),
        Some("ghp_fake_token"),
        false,
        &[("GH_HOST", Some("ghe.corp.internal".to_string()))],
    );
    let server = &fx.server;
    let _gh_log = &fx.gh_log;

    let tree = skills::sources::blob::fetch_repo_tree("owner/repo", Some("main"))
        .expect("authenticated retry");

    assert_eq!(tree.sha, "deadbeef");
    let paths = server.paths();
    assert_eq!(paths.len(), 2);
    for path in &paths {
        assert!(
            path.starts_with("/repos/owner/repo/git/trees/main?recursive=1"),
            "path: {path}"
        );
    }
    assert_eq!(
        server.recorded()[1].authorization.as_deref(),
        Some("Bearer ghp_fake_token")
    );
}

#[cfg(unix)]
#[test]
fn try_blob_install_stays_on_github_com_when_gh_host_is_set() {
    let fx = gh_setup(
        vec![],
        Resp::not_found(),
        Some("ghp_fake_token"),
        false,
        &[("GH_HOST", Some("ghe.corp.internal".to_string()))],
    );
    let server = &fx.server;
    let gh_log = &fx.gh_log;

    let result =
        skills::sources::blob::try_blob_install("vercel/skills", &TryBlobInstallOptions::default())
            .expect("try blob install");

    assert_eq!(result, None);
    let paths = server.paths();
    assert!(!paths.is_empty());
    for path in &paths {
        assert!(
            path.starts_with("/repos/vercel/skills/git/trees/"),
            "path: {path}"
        );
    }
    // One `gh api` attempt per candidate branch (HEAD, main, master), each
    // pinned to github.com despite GH_HOST.
    let gh_lines = gh_log_lines(gh_log);
    assert_eq!(gh_lines.len(), 3, "gh log: {gh_lines:?}");
    for line in &gh_lines {
        assert!(
            has_flag_pair(line, "--hostname", "github.com"),
            "gh args: {line}"
        );
    }
}

#[cfg(unix)]
#[test]
fn malformed_owner_repos_rejected_without_a_request() {
    let fx = gh_setup(
        vec![],
        sample_resp("deadbeef"),
        Some("ghp_fake_token"),
        false,
        &[],
    );
    let server = &fx.server;
    let gh_log = &fx.gh_log;
    let tree = RepoTree {
        sha: "a".repeat(40),
        branch: "main".to_string(),
        tree: Vec::new(),
    };

    for owner_repo in [
        "owner/repo/../other",
        "../etc/passwd",
        "owner/..",
        "owner repo",
    ] {
        let result = skills::sources::blob::fetch_repo_tree(owner_repo, Some("main"));
        assert!(result.is_err(), "{owner_repo} should be rejected");
        assert_eq!(
            skills::sources::blob::fetch_tree_commit(owner_repo, &tree).expect("commit lookup"),
            None,
            "{owner_repo}"
        );
        assert_eq!(
            skills::sources::blob::try_blob_install(owner_repo, &TryBlobInstallOptions::default())
                .expect("try blob install"),
            None,
            "{owner_repo}"
        );
    }
    assert_eq!(server.recorded().len(), 0);
    assert_eq!(gh_log_lines(gh_log).len(), 0);
}

#[cfg(unix)]
#[test]
fn private_repo_404_does_not_flip_the_session_rate_limit_flag() {
    let fx = gh_setup(
        vec![
            Resp::not_found(),
            sample_resp("deadbeef"),
            sample_resp("public01"),
        ],
        Resp::not_found(),
        Some("ghp_fake_token"),
        false,
        &[],
    );
    let server = &fx.server;
    let _gh_log = &fx.gh_log;

    let first = skills::sources::blob::fetch_repo_tree("private/repo", Some("master"))
        .expect("private tree");
    let second =
        skills::sources::blob::fetch_repo_tree("public/repo", Some("main")).expect("public tree");

    assert_eq!(first.sha, "deadbeef");
    assert_eq!(second.sha, "public01");
    let recorded = server.recorded();
    assert_eq!(recorded.len(), 3);
    assert_eq!(recorded[0].authorization, None);
    assert_eq!(
        recorded[1].authorization.as_deref(),
        Some("Bearer ghp_fake_token")
    );
    // Second call still starts anonymously: the 404 did not set the flag,
    // and the token is consulted only for the private repo.
    assert_eq!(recorded[2].authorization, None);
    assert_eq!(
        recorded[2].path,
        "/repos/public/repo/git/trees/main?recursive=1"
    );
}

#[cfg(unix)]
#[test]
fn no_token_resolver_private_404_returns_error_gracefully() {
    let fx = gh_setup(vec![Resp::not_found()], Resp::not_found(), None, false, &[]);
    let server = &fx.server;
    let gh_log = &fx.gh_log;

    let result = skills::sources::blob::fetch_repo_tree("private/repo", Some("master"));

    assert!(result.is_err());
    assert_eq!(server.recorded().len(), 1);
    assert_eq!(gh_log_lines(gh_log).len(), 1);
}

#[cfg(unix)]
#[test]
fn no_token_resolver_rate_limit_returns_error_gracefully() {
    let fx = gh_setup(
        vec![Resp::rate_limited()],
        Resp::rate_limited(),
        None,
        false,
        &[],
    );
    let server = &fx.server;
    let gh_log = &fx.gh_log;

    let result = skills::sources::blob::fetch_repo_tree("vercel/skills", Some("main"));

    assert!(result.is_err());
    let recorded = server.recorded();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].authorization, None);
    assert_eq!(gh_log_lines(gh_log).len(), 1);
}

#[cfg(unix)]
#[test]
fn null_token_resolver_rate_limit_returns_error_gracefully() {
    // upstream: resolver returns null (called once). Rust has no resolver: the
    // env token is absent, and the observable fallback is one gh attempt.
    let fx = gh_setup(
        vec![Resp::rate_limited()],
        Resp::rate_limited(),
        None,
        false,
        &[],
    );
    let server = &fx.server;
    let gh_log = &fx.gh_log;

    let result = skills::sources::blob::fetch_repo_tree("vercel/skills", Some("main"));

    assert!(result.is_err());
    assert_eq!(server.recorded().len(), 1);
    assert_eq!(server.recorded()[0].authorization, None);
    assert_eq!(gh_log_lines(gh_log).len(), 1);
}

#[cfg(unix)]
#[test]
fn after_rate_limit_subsequent_calls_skip_straight_to_authenticated() {
    let fx = gh_setup(
        vec![
            Resp::rate_limited(),
            sample_resp("deadbeef"),
            sample_resp("cafef00d"),
        ],
        Resp::not_found(),
        Some("ghp_fake_token"),
        false,
        &[],
    );
    let server = &fx.server;
    let _gh_log = &fx.gh_log;

    let first =
        skills::sources::blob::fetch_repo_tree("vercel/skills", Some("main")).expect("first tree");
    let second = skills::sources::blob::fetch_repo_tree("vercel/agent-skills", Some("main"))
        .expect("second tree");

    assert_eq!(first.sha, "deadbeef");
    assert_eq!(second.sha, "cafef00d");
    let recorded = server.recorded();
    assert_eq!(recorded.len(), 3);
    assert_eq!(recorded[0].authorization, None);
    assert_eq!(
        recorded[1].authorization.as_deref(),
        Some("Bearer ghp_fake_token")
    );
    assert_eq!(
        recorded[2].authorization.as_deref(),
        Some("Bearer ghp_fake_token")
    );
    assert_eq!(
        recorded[2].path,
        "/repos/vercel/agent-skills/git/trees/main?recursive=1"
    );
}

const COMMIT: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn commit_resp(tree_sha: &str) -> Resp {
    Resp::json(
        200,
        serde_json::json!([{ "sha": COMMIT, "commit": { "tree": { "sha": tree_sha } } }]),
    )
}

fn commit_tree() -> RepoTree {
    RepoTree {
        sha: "deadbeef".to_string(),
        branch: "main".to_string(),
        tree: Vec::new(),
    }
}

#[test]
fn fetch_tree_commit_returns_the_branch_tip_whose_tree_matches() {
    let (server, _guard) = commit_setup(vec![commit_resp("deadbeef")]);

    let result =
        skills::sources::blob::fetch_tree_commit("vercel/skills", &commit_tree()).expect("commit");

    assert_eq!(result.as_deref(), Some(COMMIT));
    assert_eq!(
        server.paths(),
        ["/repos/vercel/skills/commits?per_page=1&sha=main"]
    );
}

#[test]
fn fetch_tree_commit_accepts_the_commit_sha_reported_by_the_trees_api() {
    let (server, _guard) = commit_setup(vec![commit_resp("root-tree")]);
    let tree = RepoTree {
        sha: COMMIT.to_string(),
        branch: "main".to_string(),
        tree: Vec::new(),
    };

    let result = skills::sources::blob::fetch_tree_commit("vercel/skills", &tree).expect("commit");

    assert_eq!(result.as_deref(), Some(COMMIT));
    assert_eq!(server.recorded().len(), 1);
}

#[test]
fn fetch_tree_commit_returns_none_when_the_branch_moved() {
    let (server, _guard) = commit_setup(vec![commit_resp("newer-tree")]);

    let result =
        skills::sources::blob::fetch_tree_commit("vercel/skills", &commit_tree()).expect("commit");

    assert_eq!(result, None);
    assert_eq!(
        server.paths(),
        ["/repos/vercel/skills/commits?per_page=1&sha=main"]
    );
}

#[test]
fn fetch_tree_commit_asks_for_the_default_branch_for_a_head_tree() {
    let (server, _guard) = commit_setup(vec![commit_resp("deadbeef")]);
    let tree = RepoTree {
        sha: "deadbeef".to_string(),
        branch: "HEAD".to_string(),
        tree: Vec::new(),
    };

    let result = skills::sources::blob::fetch_tree_commit("vercel/skills", &tree).expect("commit");

    assert_eq!(result.as_deref(), Some(COMMIT));
    assert_eq!(server.paths(), ["/repos/vercel/skills/commits?per_page=1"]);
}

// --- upstream #3075: fetchTreeSkillFrontmatter(s) ---

fn base64_encode_local(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[(triple >> 18) as usize & 63] as char);
        out.push(ALPHABET[(triple >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(triple >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[triple as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

fn blob_resp(text: &str) -> Resp {
    Resp::json(
        200,
        serde_json::json!({
            "encoding": "base64",
            "content": base64_encode_local(text.as_bytes()),
        }),
    )
}

fn git_blob_sha_of(content: &str) -> String {
    use std::io::Write;
    let mut child = std::process::Command::new("git")
        .args(["hash-object", "--stdin"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("spawn git hash-object");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(content.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn frontmatter_env<'a>(
    api_base: &'a str,
    raw_base: &'a str,
    extra: &'a [(&'a str, Option<String>)],
) -> Vec<(&'a str, Option<String>)> {
    let mut pairs: Vec<(&str, Option<String>)> = vec![
        ("SKILLS_GITHUB_API_URL", Some(api_base.to_string())),
        ("SKILLS_RAW_URL", Some(raw_base.to_string())),
        ("SKILLS_GITHUB_RAW_URL", Some(raw_base.to_string())),
        ("GH_TOKEN", None),
        ("GH_HOST", None),
    ];
    pairs.extend(extra.iter().cloned());
    pairs
}

#[test]
fn fetch_tree_skill_frontmatter_reads_blob_and_rejects_invalid() {
    use skills::sources::blob::fetch_tree_skill_frontmatter;
    let blob = "b".repeat(40);
    let api = Server::queue(
        vec![
            blob_resp(
                "---\nname: dev-copy\ndescription: D\nmetadata:\n  internal: true\n---\nBody\n",
            ),
            blob_resp("---\nname: x\n---\n"),
            Resp::text(500, "oops"),
        ],
        Resp::not_found(),
    );
    let raw = Server::routes();
    let _guard = env_guard(&frontmatter_env(
        &api.base,
        &raw.base,
        &[("GITHUB_TOKEN", None)],
    ));
    skills::sources::blob::reset_repo_tree_auth_state();

    let got = fetch_tree_skill_frontmatter("vercel/skills", &blob).expect("frontmatter");
    assert_eq!(got.name, "dev-copy");
    assert_eq!(got.metadata["internal"], true);
    assert_eq!(
        api.recorded()[0].path,
        format!("/repos/vercel/skills/git/blobs/{blob}")
    );

    assert!(fetch_tree_skill_frontmatter("vercel/skills", &blob).is_none());
    assert!(fetch_tree_skill_frontmatter("vercel/skills", &blob).is_none());
    assert!(fetch_tree_skill_frontmatter("vercel/skills", "not-a-sha").is_none());
    assert_eq!(api.recorded().len(), 3);
}

#[test]
fn fetch_tree_skill_frontmatters_public_raw_anonymous_with_blob_verification() {
    use skills::sources::blob::{fetch_tree_skill_frontmatters, TreeSkillCandidate};
    let public_md = "---\nname: public-skill\ndescription: Public skill\n---\nBody\n";
    let internal_md =
        "---\nname: dev-copy\ndescription: Dev\nmetadata:\n  internal: true\n---\nBody\n";
    let stale_md = "---\nname: stale-skill\ndescription: Old version\n---\n";
    let invalid_md = "---\nname: missing-description\n---\n";

    let contents: Vec<(&str, &str)> = vec![
        ("/skills/my%20skill/SKILL.md", public_md),
        ("/.agents/skills/dev-copy/SKILL.md", internal_md),
        ("/skills/stale/SKILL.md", stale_md),
        ("/skills/invalid/SKILL.md", invalid_md),
    ];
    let raw = Server::routes_with(move |req| {
        contents
            .iter()
            .find(|(suffix, _)| req.path.ends_with(suffix))
            .map(|(_, body)| Resp::bytes(200, body.as_bytes().to_vec()))
    });
    let api = Server::routes();
    let _guard = env_guard(&frontmatter_env(
        &api.base,
        &raw.base,
        &[(
            "GITHUB_TOKEN",
            Some("ghp_must_never_leak_to_raw".to_string()),
        )],
    ));
    skills::sources::blob::reset_repo_tree_auth_state();

    let candidates = vec![
        TreeSkillCandidate {
            path: "skills/my skill/SKILL.md".to_string(),
            blob_sha: git_blob_sha_of(public_md),
        },
        TreeSkillCandidate {
            path: ".agents/skills/dev-copy/SKILL.md".to_string(),
            blob_sha: git_blob_sha_of(internal_md),
        },
        TreeSkillCandidate {
            path: "skills/stale/SKILL.md".to_string(),
            blob_sha: "c".repeat(40),
        },
        TreeSkillCandidate {
            path: "skills/invalid/SKILL.md".to_string(),
            blob_sha: git_blob_sha_of(invalid_md),
        },
    ];
    let results = fetch_tree_skill_frontmatters("vercel/skills", "feat/v1 #2", &candidates);

    assert_eq!(
        results[0].as_ref().map(|f| f.name.as_str()),
        Some("public-skill")
    );
    assert_eq!(
        results[1].as_ref().map(|f| f.name.as_str()),
        Some("dev-copy")
    );
    assert_eq!(
        results[1].as_ref().map(|f| f.metadata["internal"].clone()),
        Some(serde_json::json!(true))
    );
    assert!(results[2].is_none());
    assert!(results[3].is_none());

    let raw_recorded = raw.recorded();
    assert_eq!(raw_recorded.len(), 4);
    assert_eq!(
        raw_recorded[0].path,
        "/vercel/skills/feat/v1%20%232/skills/my%20skill/SKILL.md"
    );
    for req in &raw_recorded {
        assert_eq!(req.authorization, None, "raw requests stay anonymous");
    }
    assert!(api.recorded().is_empty(), "zero REST API calls");
}

#[test]
fn fetch_tree_skill_frontmatters_private_fallback_caps_and_reuses_token() {
    use skills::sources::blob::{
        fetch_tree_skill_frontmatters, TreeSkillCandidate, MAX_TREE_SKILL_API_FALLBACKS,
    };
    use std::sync::Arc;
    let candidates: Vec<TreeSkillCandidate> = (0..MAX_TREE_SKILL_API_FALLBACKS + 4)
        .map(|i| TreeSkillCandidate {
            path: format!("skills/s{i}/SKILL.md"),
            blob_sha: format!("{i:040x}"),
        })
        .collect();
    let by_sha: std::collections::HashMap<String, usize> = candidates
        .iter()
        .enumerate()
        .map(|(i, c)| (c.blob_sha.clone(), i))
        .collect();
    let by_sha = Arc::new(by_sha);

    let raw = Server::routes_with(|_req| Some(Resp::text(404, "Not Found")));
    let api = {
        let by_sha = by_sha.clone();
        Server::routes_with(move |req| {
            if req.authorization.as_deref() != Some("Bearer ghp_private") {
                return Some(Resp::text(404, "Not Found"));
            }
            let sha = req.path.rsplit('/').next().unwrap_or("").to_string();
            match by_sha.get(&sha) {
                Some(idx) => Some(blob_resp(&format!(
                    "---\nname: skill-{idx}\ndescription: Desc {idx}\n---\n"
                ))),
                None => Some(Resp::text(404, "Not Found")),
            }
        })
    };
    let _guard = env_guard(&frontmatter_env(
        &api.base,
        &raw.base,
        &[("GITHUB_TOKEN", Some("ghp_private".to_string()))],
    ));
    skills::sources::blob::reset_repo_tree_auth_state();

    let results = fetch_tree_skill_frontmatters("org/private", "main", &candidates);
    assert_eq!(results.len(), candidates.len());
    for (i, result) in results
        .iter()
        .enumerate()
        .take(MAX_TREE_SKILL_API_FALLBACKS)
    {
        assert_eq!(
            result.as_ref().map(|f| f.name.as_str()),
            Some(format!("skill-{i}").as_str()),
            "index {i}"
        );
    }
    for result in results.iter().skip(MAX_TREE_SKILL_API_FALLBACKS) {
        assert!(result.is_none());
    }
    assert_eq!(raw.recorded().len(), 1);
    let recorded = api.recorded();
    assert_eq!(
        recorded
            .iter()
            .filter(|r| r.authorization.is_none())
            .count(),
        1
    );
    assert_eq!(
        recorded
            .iter()
            .filter(|r| r.authorization.as_deref() == Some("Bearer ghp_private"))
            .count(),
        MAX_TREE_SKILL_API_FALLBACKS
    );
}

#[cfg(unix)]
#[test]
fn fetch_tree_skill_frontmatters_stops_on_404_without_auth() {
    use skills::sources::blob::{fetch_tree_skill_frontmatters, TreeSkillCandidate};
    let dir = tempfile::tempdir().unwrap();
    let gh_log = fake_gh(dir.path(), None);
    let bin = dir.path().join("bin");
    let candidates: Vec<TreeSkillCandidate> = (0..6)
        .map(|i| TreeSkillCandidate {
            path: format!("skills/s{i}/SKILL.md"),
            blob_sha: format!("{i:040x}"),
        })
        .collect();
    let raw = Server::routes_with(|_req| Some(Resp::text(404, "Not Found")));
    let api = Server::routes_with(|_req| Some(Resp::text(404, "Not Found")));
    let _guard = env_guard(&frontmatter_env(
        &api.base,
        &raw.base,
        &[
            ("GITHUB_TOKEN", None),
            ("PATH", Some(path_with(&bin))),
            ("GH_FAKE_LOG", Some(gh_log.to_string_lossy().into_owned())),
        ],
    ));
    skills::sources::blob::reset_repo_tree_auth_state();

    let results = fetch_tree_skill_frontmatters("org/private", "main", &candidates);
    assert!(results.iter().all(|r| r.is_none()));
    assert_eq!(gh_log_lines(&gh_log).len(), 1);
    assert_eq!(api.recorded().len(), 1);
    assert_eq!(raw.recorded().len(), 1);
}

#[cfg(unix)]
#[cfg(unix)]
#[test]
fn fetch_tree_skill_frontmatters_stops_on_rate_limit() {
    use skills::sources::blob::{fetch_tree_skill_frontmatters, TreeSkillCandidate};
    let dir = tempfile::tempdir().unwrap();
    let empty_bin = dir.path().join("empty-bin");
    std::fs::create_dir_all(&empty_bin).unwrap();
    let candidates: Vec<TreeSkillCandidate> = (0..6)
        .map(|i| TreeSkillCandidate {
            path: format!("skills/s{i}/SKILL.md"),
            blob_sha: format!("{i:040x}"),
        })
        .collect();
    let raw = Server::routes_with(|_req| Some(Resp::text(404, "Not Found")));
    let api = Server::routes_with(|_req| {
        Some(Resp::text(403, "rate limit").with_header("x-ratelimit-remaining", "0"))
    });
    let _guard = env_guard(&frontmatter_env(
        &api.base,
        &raw.base,
        &[
            ("GITHUB_TOKEN", None),
            // No gh on PATH (spawn ENOENT), but keep coreutils reachable:
            // parallel gh_setup tests capture PATH before taking the env
            // lock, and their fake-gh scripts shell out to `cat`.
            (
                "PATH",
                Some(format!("{}:/usr/bin:/bin", empty_bin.display())),
            ),
        ],
    ));
    skills::sources::blob::reset_repo_tree_auth_state();

    let results = fetch_tree_skill_frontmatters("org/repo", "main", &candidates);
    assert!(results.iter().all(|r| r.is_none()));
    assert_eq!(api.recorded().len(), 1);
    assert_eq!(raw.recorded().len(), 1);
    skills::sources::blob::reset_repo_tree_auth_state();
}

#[test]
fn fetch_tree_skill_frontmatters_ghe_skips_raw_and_caps_api() {
    use skills::sources::blob::{
        fetch_tree_skill_frontmatters, TreeSkillCandidate, MAX_TREE_SKILL_API_FALLBACKS,
    };
    use std::sync::Arc;
    let candidates: Vec<TreeSkillCandidate> = (0..MAX_TREE_SKILL_API_FALLBACKS + 2)
        .map(|i| TreeSkillCandidate {
            path: format!("skills/s{i}/SKILL.md"),
            blob_sha: format!("{i:040x}"),
        })
        .collect();
    let by_sha: std::collections::HashMap<String, usize> = candidates
        .iter()
        .enumerate()
        .map(|(i, c)| (c.blob_sha.clone(), i))
        .collect();
    let by_sha = Arc::new(by_sha);
    let api = {
        let by_sha = by_sha.clone();
        Server::routes_with(move |req| {
            let sha = req.path.rsplit('/').next().unwrap_or("").to_string();
            match by_sha.get(&sha) {
                Some(idx) => Some(blob_resp(&format!(
                    "---\nname: ghe-{idx}\ndescription: GHE {idx}\n---\n"
                ))),
                None => Some(Resp::text(404, "Not Found")),
            }
        })
    };
    let raw = Server::routes();
    let _guard = env_guard(&frontmatter_env(
        &api.base,
        &raw.base,
        &[
            ("GITHUB_TOKEN", None),
            ("GH_HOST", Some("ghe.example.com".to_string())),
        ],
    ));
    skills::sources::blob::reset_repo_tree_auth_state();

    let results = fetch_tree_skill_frontmatters("org/repo", "main", &candidates);
    assert_eq!(
        results.iter().filter(|r| r.is_some()).count(),
        MAX_TREE_SKILL_API_FALLBACKS
    );
    for (i, result) in results
        .iter()
        .enumerate()
        .take(MAX_TREE_SKILL_API_FALLBACKS)
    {
        assert_eq!(
            result.as_ref().map(|f| f.name.as_str()),
            Some(format!("ghe-{i}").as_str()),
            "index {i}"
        );
    }
    assert_eq!(api.recorded().len(), MAX_TREE_SKILL_API_FALLBACKS);
    assert!(raw.recorded().is_empty(), "no raw fetches on GHE hosts");
}

#[test]
fn reads_any_tree_file_at_its_blob_sha_using_the_blob_api_when_the_raw_copy_is_stale() {
    let current = r#"{"name":"demo"}"#;
    let sha = git_blob_sha_of(current);
    let api = {
        let sha = sha.clone();
        Server::routes_with(move |req| {
            req.path
                .ends_with(&format!("/repos/org/repo/git/blobs/{sha}"))
                .then(|| blob_resp(current))
        })
    };
    let raw = Server::routes();
    let _guard = env_guard(&frontmatter_env(&api.base, &raw.base, &[]));
    skills::sources::blob::reset_repo_tree_auth_state();
    let read = || skills::sources::blob::fetch_tree_file("org/repo", "main", "a/plugin.json", &sha);

    raw.set_text("/org/repo/main/a/plugin.json", 200, current);
    assert_eq!(read().as_deref(), Some(current));
    assert!(api.recorded().is_empty());

    raw.set_text("/org/repo/main/a/plugin.json", 200, r#"{"name":"old"}"#);
    assert_eq!(read().as_deref(), Some(current));
    assert_eq!(api.recorded().len(), 1);
}

#[test]
fn truncated_head_falls_back_without_trying_a_different_branch() {
    let mut truncated: serde_json::Value = serde_json::from_str(&sample_tree_json()).unwrap();
    truncated["truncated"] = serde_json::Value::Bool(true);
    let (server, _guard) = commit_setup(vec![Resp::json(200, truncated), sample_resp("deadbeef")]);

    assert!(skills::sources::blob::fetch_repo_tree("owner/repo", None).is_err());
    assert_eq!(server.recorded().len(), 1);
}
