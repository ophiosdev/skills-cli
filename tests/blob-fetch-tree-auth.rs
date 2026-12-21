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

use skills::sources::blob::{RepoTree, TreeEntry, TryBlobInstallOptions};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

#[derive(Debug, Clone)]
struct Recorded {
    path: String,
    authorization: Option<String>,
}

#[derive(Debug, Clone)]
struct Resp {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

impl Resp {
    fn json(status: u16, body: serde_json::Value) -> Self {
        Self {
            status,
            headers: vec![("content-type".to_string(), "application/json".to_string())],
            body: body.to_string(),
        }
    }
    fn rate_limited() -> Self {
        Self::json(
            403,
            serde_json::json!({ "message": "API rate limit exceeded" }),
        )
        .with_header("x-ratelimit-remaining", "0")
    }
    fn permission_denied() -> Self {
        Self::json(403, serde_json::json!({ "message": "Not Found" }))
            .with_header("x-ratelimit-remaining", "59")
    }
    fn not_found() -> Self {
        Self::json(404, serde_json::json!({ "message": "Not Found" }))
    }
    fn with_header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_string(), value.to_string()));
        self
    }
}

struct Server {
    base: String,
    requests: Arc<Mutex<Vec<Recorded>>>,
    shutdown: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Server {
    fn start<F: Fn(&Recorded) -> Resp + Send + 'static>(handler: F) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind server");
        listener.set_nonblocking(true).expect("nonblocking");
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let requests: Arc<Mutex<Vec<Recorded>>> = Arc::new(Mutex::new(Vec::new()));
        let shutdown = Arc::new(AtomicBool::new(false));
        let recorded = requests.clone();
        let stop = shutdown.clone();
        let handle = std::thread::spawn(move || loop {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream.set_nonblocking(false).expect("blocking stream");
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut buf: Vec<u8> = Vec::new();
                    let mut chunk = [0u8; 4096];
                    loop {
                        match stream.read(&mut chunk) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                buf.extend_from_slice(&chunk[..n]);
                                if buf.windows(4).any(|w| w == b"\r\n\r\n") || buf.len() > 65536 {
                                    break;
                                }
                            }
                        }
                    }
                    let raw = String::from_utf8_lossy(&buf).into_owned();
                    let path = raw
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().nth(1))
                        .unwrap_or("")
                        .to_string();
                    let authorization = raw.lines().find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        if name.trim().eq_ignore_ascii_case("authorization") {
                            Some(value.trim().to_string())
                        } else {
                            None
                        }
                    });
                    let req = Recorded {
                        path,
                        authorization,
                    };
                    recorded
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(req.clone());
                    let resp = handler(&req);
                    let mut out = format!(
                        "HTTP/1.1 {} X\r\nContent-Length: {}\r\nConnection: close\r\n",
                        resp.status,
                        resp.body.len()
                    );
                    for (name, value) in &resp.headers {
                        out.push_str(&format!("{name}: {value}\r\n"));
                    }
                    out.push_str(&format!("\r\n{}", resp.body));
                    let _ = stream.write_all(out.as_bytes());
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(_) => std::thread::sleep(Duration::from_millis(5)),
            }
        });
        Self {
            base,
            requests,
            shutdown,
            handle: Some(handle),
        }
    }

    fn queue(responses: Vec<Resp>, fallback: Resp) -> Self {
        let queue: Arc<Mutex<VecDeque<Resp>>> =
            Arc::new(Mutex::new(responses.into_iter().collect()));
        Self::start(move |_req| {
            queue
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .pop_front()
                .unwrap_or_else(|| fallback.clone())
        })
    }

    fn recorded(&self) -> Vec<Recorded> {
        self.requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn paths(&self) -> Vec<String> {
        self.recorded().iter().map(|r| r.path.clone()).collect()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct EnvGuard {
    _lock: MutexGuard<'static, ()>,
    saved: Vec<(String, Option<std::ffi::OsString>)>,
}

fn env_guard(pairs: &[(&str, Option<String>)]) -> EnvGuard {
    let lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut saved: Vec<(String, Option<std::ffi::OsString>)> = Vec::new();
    for (key, value) in pairs {
        if !saved.iter().any(|(k, _)| k == key) {
            saved.push((key.to_string(), std::env::var_os(key)));
        }
        match value {
            Some(v) => std::env::set_var(key, v),
            None => std::env::remove_var(key),
        }
    }
    EnvGuard { _lock: lock, saved }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (key, value) in &self.saved {
            match value {
                Some(v) => std::env::set_var(key, v),
                None => std::env::remove_var(key),
            }
        }
    }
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
fn path_with(bin_dir: &std::path::Path) -> String {
    let orig = std::env::var("PATH").unwrap_or_default();
    format!("{}:{orig}", bin_dir.display())
}

fn gh_log_lines(log: &std::path::Path) -> Vec<String> {
    std::fs::read_to_string(log)
        .map(|s| s.lines().map(str::to_string).collect())
        .unwrap_or_default()
}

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

#[cfg(unix)]
#[test]
fn unauthenticated_success_skips_token_resolver_and_gh() {
    let dir = tempfile::tempdir().unwrap();
    let gh_log = fake_gh(dir.path(), None);
    let bin = dir.path().join("bin");
    let server = Server::queue(vec![sample_resp("deadbeef")], Resp::not_found());
    let _guard = env_guard(&api_env(
        &server.base,
        &[
            ("GITHUB_TOKEN", Some("should-not-be-called".to_string())),
            ("PATH", Some(path_with(&bin))),
            ("GH_FAKE_LOG", Some(gh_log.to_string_lossy().into_owned())),
        ],
    ));
    skills::sources::blob::reset_repo_tree_auth_state();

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
    assert_eq!(gh_log_lines(&gh_log).len(), 0);
}

#[cfg(unix)]
#[test]
fn rate_limit_retry_uses_env_token_with_bearer() {
    let dir = tempfile::tempdir().unwrap();
    let gh_log = fake_gh(dir.path(), None);
    let bin = dir.path().join("bin");
    let server = Server::queue(
        vec![Resp::rate_limited(), sample_resp("deadbeef")],
        Resp::not_found(),
    );
    let _guard = env_guard(&api_env(
        &server.base,
        &[
            ("GITHUB_TOKEN", Some("ghp_fake_token".to_string())),
            ("PATH", Some(path_with(&bin))),
            ("GH_FAKE_LOG", Some(gh_log.to_string_lossy().into_owned())),
        ],
    ));
    skills::sources::blob::reset_repo_tree_auth_state();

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
    assert_eq!(gh_log_lines(&gh_log).len(), 0);
}

#[cfg(unix)]
#[test]
fn non_rate_limit_403_never_invokes_token_or_gh() {
    let dir = tempfile::tempdir().unwrap();
    let gh_log = fake_gh(dir.path(), None);
    let bin = dir.path().join("bin");
    let server = Server::queue(vec![], Resp::permission_denied());
    let _guard = env_guard(&api_env(
        &server.base,
        &[
            ("GITHUB_TOKEN", Some("should-not-be-called".to_string())),
            ("PATH", Some(path_with(&bin))),
            ("GH_FAKE_LOG", Some(gh_log.to_string_lossy().into_owned())),
        ],
    ));
    skills::sources::blob::reset_repo_tree_auth_state();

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
    assert_eq!(gh_log_lines(&gh_log).len(), 0);
}

#[cfg(unix)]
#[test]
fn private_repo_404_retry_uses_env_token() {
    let dir = tempfile::tempdir().unwrap();
    let gh_log = fake_gh(dir.path(), None);
    let bin = dir.path().join("bin");
    let server = Server::queue(
        vec![Resp::not_found(), sample_resp("deadbeef")],
        Resp::not_found(),
    );
    let _guard = env_guard(&api_env(
        &server.base,
        &[
            ("GITHUB_TOKEN", Some("ghp_fake_token".to_string())),
            ("PATH", Some(path_with(&bin))),
            ("GH_FAKE_LOG", Some(gh_log.to_string_lossy().into_owned())),
        ],
    ));
    skills::sources::blob::reset_repo_tree_auth_state();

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
    assert_eq!(gh_log_lines(&gh_log).len(), 0);
}

#[cfg(unix)]
#[test]
fn gh_api_fallback_returns_private_tree_without_exporting_credential() {
    let dir = tempfile::tempdir().unwrap();
    let stdout_file = dir.path().join("gh-stdout.json");
    let gh_log = fake_gh(dir.path(), Some(&stdout_file));
    let bin = dir.path().join("bin");
    let server = Server::queue(vec![Resp::not_found()], Resp::not_found());
    let _guard = env_guard(&api_env(
        &server.base,
        &[
            ("GITHUB_TOKEN", None),
            ("PATH", Some(path_with(&bin))),
            ("GH_FAKE_LOG", Some(gh_log.to_string_lossy().into_owned())),
            (
                "GH_FAKE_STDOUT",
                Some(stdout_file.to_string_lossy().into_owned()),
            ),
        ],
    ));
    skills::sources::blob::reset_repo_tree_auth_state();

    let tree =
        skills::sources::blob::fetch_repo_tree("private/repo", Some("main")).expect("gh api tree");

    assert_eq!(tree, sample_tree("deadbeef", "main"));
    let gh_lines = gh_log_lines(&gh_log);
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
    let dir = tempfile::tempdir().unwrap();
    let stdout_file = dir.path().join("gh-stdout.json");
    let gh_log = fake_gh(dir.path(), Some(&stdout_file));
    let bin = dir.path().join("bin");
    let server = Server::queue(vec![Resp::not_found()], Resp::not_found());
    let _guard = env_guard(&api_env(
        &server.base,
        &[
            ("GITHUB_TOKEN", None),
            ("GH_HOST", Some("github.example.com".to_string())),
            ("PATH", Some(path_with(&bin))),
            ("GH_FAKE_LOG", Some(gh_log.to_string_lossy().into_owned())),
            (
                "GH_FAKE_STDOUT",
                Some(stdout_file.to_string_lossy().into_owned()),
            ),
        ],
    ));
    skills::sources::blob::reset_repo_tree_auth_state();

    let tree =
        skills::sources::blob::fetch_repo_tree("private/repo", Some("main")).expect("gh api tree");

    assert_eq!(tree.sha, "deadbeef");
    assert_eq!(
        server.paths(),
        ["/repos/private/repo/git/trees/main?recursive=1"]
    );
    let gh_lines = gh_log_lines(&gh_log);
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
    let dir = tempfile::tempdir().unwrap();
    let gh_log = fake_gh(dir.path(), None);
    let bin = dir.path().join("bin");
    let server = Server::queue(
        vec![Resp::not_found(), sample_resp("deadbeef")],
        Resp::not_found(),
    );
    let _guard = env_guard(&api_env(
        &server.base,
        &[
            ("GITHUB_TOKEN", Some("ghp_fake_token".to_string())),
            ("GH_HOST", Some("ghe.corp.internal".to_string())),
            ("PATH", Some(path_with(&bin))),
            ("GH_FAKE_LOG", Some(gh_log.to_string_lossy().into_owned())),
        ],
    ));
    skills::sources::blob::reset_repo_tree_auth_state();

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
    let dir = tempfile::tempdir().unwrap();
    let gh_log = fake_gh(dir.path(), None);
    let bin = dir.path().join("bin");
    let server = Server::queue(vec![], Resp::not_found());
    let _guard = env_guard(&api_env(
        &server.base,
        &[
            ("GITHUB_TOKEN", Some("ghp_fake_token".to_string())),
            ("GH_HOST", Some("ghe.corp.internal".to_string())),
            ("PATH", Some(path_with(&bin))),
            ("GH_FAKE_LOG", Some(gh_log.to_string_lossy().into_owned())),
        ],
    ));
    skills::sources::blob::reset_repo_tree_auth_state();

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
    let gh_lines = gh_log_lines(&gh_log);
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
    let dir = tempfile::tempdir().unwrap();
    let gh_log = fake_gh(dir.path(), None);
    let bin = dir.path().join("bin");
    let server = Server::queue(vec![], sample_resp("deadbeef"));
    let _guard = env_guard(&api_env(
        &server.base,
        &[
            ("GITHUB_TOKEN", Some("ghp_fake_token".to_string())),
            ("PATH", Some(path_with(&bin))),
            ("GH_FAKE_LOG", Some(gh_log.to_string_lossy().into_owned())),
        ],
    ));
    skills::sources::blob::reset_repo_tree_auth_state();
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
    assert_eq!(gh_log_lines(&gh_log).len(), 0);
}

#[cfg(unix)]
#[test]
fn private_repo_404_does_not_flip_the_session_rate_limit_flag() {
    let dir = tempfile::tempdir().unwrap();
    let gh_log = fake_gh(dir.path(), None);
    let bin = dir.path().join("bin");
    let server = Server::queue(
        vec![
            Resp::not_found(),
            sample_resp("deadbeef"),
            sample_resp("public01"),
        ],
        Resp::not_found(),
    );
    let _guard = env_guard(&api_env(
        &server.base,
        &[
            ("GITHUB_TOKEN", Some("ghp_fake_token".to_string())),
            ("PATH", Some(path_with(&bin))),
            ("GH_FAKE_LOG", Some(gh_log.to_string_lossy().into_owned())),
        ],
    ));
    skills::sources::blob::reset_repo_tree_auth_state();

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
    let dir = tempfile::tempdir().unwrap();
    let gh_log = fake_gh(dir.path(), None);
    let bin = dir.path().join("bin");
    let server = Server::queue(vec![Resp::not_found()], Resp::not_found());
    let _guard = env_guard(&api_env(
        &server.base,
        &[
            ("GITHUB_TOKEN", None),
            ("PATH", Some(path_with(&bin))),
            ("GH_FAKE_LOG", Some(gh_log.to_string_lossy().into_owned())),
        ],
    ));
    skills::sources::blob::reset_repo_tree_auth_state();

    let result = skills::sources::blob::fetch_repo_tree("private/repo", Some("master"));

    assert!(result.is_err());
    assert_eq!(server.recorded().len(), 1);
    assert_eq!(gh_log_lines(&gh_log).len(), 1);
}

#[cfg(unix)]
#[test]
fn no_token_resolver_rate_limit_returns_error_gracefully() {
    let dir = tempfile::tempdir().unwrap();
    let gh_log = fake_gh(dir.path(), None);
    let bin = dir.path().join("bin");
    let server = Server::queue(vec![Resp::rate_limited()], Resp::rate_limited());
    let _guard = env_guard(&api_env(
        &server.base,
        &[
            ("GITHUB_TOKEN", None),
            ("PATH", Some(path_with(&bin))),
            ("GH_FAKE_LOG", Some(gh_log.to_string_lossy().into_owned())),
        ],
    ));
    skills::sources::blob::reset_repo_tree_auth_state();

    let result = skills::sources::blob::fetch_repo_tree("vercel/skills", Some("main"));

    assert!(result.is_err());
    let recorded = server.recorded();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].authorization, None);
    assert_eq!(gh_log_lines(&gh_log).len(), 1);
}

#[cfg(unix)]
#[test]
fn null_token_resolver_rate_limit_returns_error_gracefully() {
    // upstream: resolver returns null (called once). Rust has no resolver: the
    // env token is absent, and the observable fallback is one gh attempt.
    let dir = tempfile::tempdir().unwrap();
    let gh_log = fake_gh(dir.path(), None);
    let bin = dir.path().join("bin");
    let server = Server::queue(vec![Resp::rate_limited()], Resp::rate_limited());
    let _guard = env_guard(&api_env(
        &server.base,
        &[
            ("GITHUB_TOKEN", None),
            ("PATH", Some(path_with(&bin))),
            ("GH_FAKE_LOG", Some(gh_log.to_string_lossy().into_owned())),
        ],
    ));
    skills::sources::blob::reset_repo_tree_auth_state();

    let result = skills::sources::blob::fetch_repo_tree("vercel/skills", Some("main"));

    assert!(result.is_err());
    assert_eq!(server.recorded().len(), 1);
    assert_eq!(server.recorded()[0].authorization, None);
    assert_eq!(gh_log_lines(&gh_log).len(), 1);
}

#[cfg(unix)]
#[test]
fn after_rate_limit_subsequent_calls_skip_straight_to_authenticated() {
    let dir = tempfile::tempdir().unwrap();
    let gh_log = fake_gh(dir.path(), None);
    let bin = dir.path().join("bin");
    let server = Server::queue(
        vec![
            Resp::rate_limited(),
            sample_resp("deadbeef"),
            sample_resp("cafef00d"),
        ],
        Resp::not_found(),
    );
    let _guard = env_guard(&api_env(
        &server.base,
        &[
            ("GITHUB_TOKEN", Some("ghp_fake_token".to_string())),
            ("PATH", Some(path_with(&bin))),
            ("GH_FAKE_LOG", Some(gh_log.to_string_lossy().into_owned())),
        ],
    ));
    skills::sources::blob::reset_repo_tree_auth_state();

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
    let server = Server::queue(vec![commit_resp("deadbeef")], Resp::not_found());
    let _guard = env_guard(&api_env(&server.base, &[("GITHUB_TOKEN", None)]));
    skills::sources::blob::reset_repo_tree_auth_state();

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
    let server = Server::queue(vec![commit_resp("root-tree")], Resp::not_found());
    let _guard = env_guard(&api_env(&server.base, &[("GITHUB_TOKEN", None)]));
    skills::sources::blob::reset_repo_tree_auth_state();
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
    let server = Server::queue(vec![commit_resp("newer-tree")], Resp::not_found());
    let _guard = env_guard(&api_env(&server.base, &[("GITHUB_TOKEN", None)]));
    skills::sources::blob::reset_repo_tree_auth_state();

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
    let server = Server::queue(vec![commit_resp("deadbeef")], Resp::not_found());
    let _guard = env_guard(&api_env(&server.base, &[("GITHUB_TOKEN", None)]));
    skills::sources::blob::reset_repo_tree_auth_state();
    let tree = RepoTree {
        sha: "deadbeef".to_string(),
        branch: "HEAD".to_string(),
        tree: Vec::new(),
    };

    let result = skills::sources::blob::fetch_tree_commit("vercel/skills", &tree).expect("commit");

    assert_eq!(result.as_deref(), Some(COMMIT));
    assert_eq!(server.paths(), ["/repos/vercel/skills/commits?per_page=1"]);
}
