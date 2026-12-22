use skills::sources::blob::{reset_repo_tree_auth_state, GitHubRepoInfo};
use skills::sources::parser::{fetch_github_repo_info, is_repo_private};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

// upstream mocks global `fetch` and `execFile` (gh). Rust seams used here instead:
// a scripted TcpListener behind SKILLS_GITHUB_API_URL for fetch, and a fake
// `gh` executable on PATH (logging argv) for the execFile fallback. In-process
// env mutation is serialized with ENV_LOCK because tests run in parallel
// threads sharing one process environment. `fresh=true` is passed where upstream
// relied on the settled-promise memo evicting between calls (same slugs are
// reused across cases with different scripted outcomes).

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct EnvGuard {
    saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
}

impl EnvGuard {
    fn new(keys: &[&'static str]) -> (MutexGuard<'static, ()>, Self) {
        let guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let saved = keys.iter().map(|k| (*k, std::env::var_os(k))).collect();
        (guard, Self { saved })
    }
    fn set(&self, key: &str, value: &str) {
        std::env::set_var(key, value);
    }
    fn remove(&self, key: &str) {
        std::env::remove_var(key);
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (key, old) in &self.saved {
            match old {
                Some(v) => std::env::set_var(key, v),
                None => std::env::remove_var(key),
            }
        }
    }
}

struct ScriptedServer {
    base: String,
    requests: Arc<Mutex<Vec<String>>>,
}

fn ok(body: &str) -> (String, String, String) {
    (
        "200 OK".to_string(),
        "Content-Type: application/json".to_string(),
        body.to_string(),
    )
}

fn rate_limited() -> (String, String, String) {
    (
        "403 Forbidden".to_string(),
        "Content-Type: application/json\r\nx-ratelimit-remaining: 0".to_string(),
        r#"{"message":"API rate limit exceeded"}"#.to_string(),
    )
}

fn not_found() -> (String, String, String) {
    (
        "404 Not Found".to_string(),
        "Content-Type: application/json".to_string(),
        r#"{"message":"Not Found"}"#.to_string(),
    )
}

fn spawn_scripted(responses: Vec<(String, String, String)>) -> ScriptedServer {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind scripted server");
    listener.set_nonblocking(true).expect("nonblocking");
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let requests: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let captured = requests.clone();
    let queue: Arc<Mutex<VecDeque<(String, String, String)>>> =
        Arc::new(Mutex::new(responses.into_iter().collect()));
    std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream.set_nonblocking(false).expect("blocking stream");
                    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                    let mut buf = [0u8; 8192];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let request = String::from_utf8_lossy(&buf[..n]).into_owned();
                    captured
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(request);
                    let (status, extra, body) = queue
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .pop_front()
                        .unwrap_or_else(not_found);
                    let resp = format!(
                        "HTTP/1.1 {status}\r\n{extra}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });
    ScriptedServer { base, requests }
}

fn requests_of(server: &ScriptedServer) -> Vec<String> {
    server
        .requests
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

const PUBLIC_REPO: &str = r#"{"private":false,"full_name":"owner/repo"}"#;

// Fake `gh`: logs argv (one "a b c" line per call) to `log`, then per mode:
// "public" answers `gh api …` with PUBLIC_REPO JSON; anything else exits 1
// with a Not Found error; non-`api` invocations print a stored credential so
// a regression to `gh auth token` is visible in the log.
fn fake_gh(bin_dir: &Path, log: &Path, mode: &str) -> PathBuf {
    std::fs::create_dir_all(bin_dir).expect("mkdir fake gh bin");
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nif [ \"$1\" = \"api\" ]; then\n  if [ \"{mode}\" = \"public\" ]; then printf '%s' '{PUBLIC_REPO}'; exit 0; fi\n  echo 'gh: Not Found (HTTP 404)' >&2; exit 1\nfi\nprintf '%s\\n' 'ghp_stored_credential'\nexit 0\n",
        log.display()
    );
    let gh = bin_dir.join("gh");
    std::fs::write(&gh, script).expect("write fake gh");
    #[cfg(unix)]
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).expect("chmod fake gh");
    gh
}

fn gh_log(log: &Path) -> String {
    std::fs::read_to_string(log).unwrap_or_default()
}

fn path_with(bin_dir: &Path) -> String {
    let orig = std::env::var("PATH").unwrap_or_default();
    let mut paths = vec![bin_dir.to_path_buf()];
    paths.extend(std::env::split_paths(&orig));
    std::env::join_paths(paths)
        .expect("join PATH")
        .to_string_lossy()
        .into_owned()
}

fn no_gh_path(dir: &Path) -> String {
    // Empty dir: spawning `gh` fails with ENOENT, mirroring upstream's ENOENT mock.
    std::fs::create_dir_all(dir).expect("mkdir empty bin");
    dir.to_string_lossy().into_owned()
}

// upstream: "returns the canonical name GitHub reports, without credentials"
#[test]
fn returns_canonical_name_without_credentials() {
    let (_lock, env) =
        EnvGuard::new(&["GITHUB_TOKEN", "GH_TOKEN", "SKILLS_GITHUB_API_URL", "PATH"]);
    reset_repo_tree_auth_state();
    let root = tempfile::tempdir().expect("tempdir");
    let bin = root.path().join("bin");
    let log = root.path().join("gh.log");
    fake_gh(&bin, &log, "notfound");
    env.set("PATH", &path_with(&bin));
    env.set("GITHUB_TOKEN", "ghp_unused");
    env.remove("GH_TOKEN");

    let server = spawn_scripted(vec![ok(
        r#"{"private":false,"full_name":"new-owner/new-repo"}"#,
    )]);
    env.set("SKILLS_GITHUB_API_URL", &server.base);

    let info = fetch_github_repo_info("old-owner", "old-repo", false)
        .expect("fetch repo info")
        .expect("canonical repo info");
    assert_eq!(
        info,
        GitHubRepoInfo {
            private: Some(false),
            full_name: Some("new-owner/new-repo".to_string()),
        }
    );

    let requests = requests_of(&server);
    assert_eq!(requests.len(), 1, "requests={requests:?}");
    assert!(
        requests[0].contains("/repos/old-owner/old-repo"),
        "request={}",
        requests[0]
    );
    let lower = requests[0].to_lowercase();
    assert!(
        !lower.contains("authorization:"),
        "anonymous request must carry no Authorization header: {}",
        requests[0]
    );
    assert_eq!(
        gh_log(&log),
        "",
        "gh must not be invoked on anonymous success"
    );
}

// upstream: "ignores a malformed full_name"
#[test]
fn ignores_a_malformed_full_name() {
    let (_lock, env) =
        EnvGuard::new(&["GITHUB_TOKEN", "GH_TOKEN", "SKILLS_GITHUB_API_URL", "PATH"]);
    reset_repo_tree_auth_state();
    let root = tempfile::tempdir().expect("tempdir");
    let bin = root.path().join("bin");
    let log = root.path().join("gh.log");
    fake_gh(&bin, &log, "notfound");
    env.set("PATH", &path_with(&bin));
    env.remove("GITHUB_TOKEN");
    env.remove("GH_TOKEN");

    let server = spawn_scripted(vec![ok(r#"{"private":true,"full_name":"../x"}"#)]);
    env.set("SKILLS_GITHUB_API_URL", &server.base);

    // fresh=true: same slug as the canonical case above, different outcome.
    let info = fetch_github_repo_info("old-owner", "old-repo", true)
        .expect("fetch repo info")
        .expect("repo info");
    assert_eq!(
        info,
        GitHubRepoInfo {
            private: Some(true),
            full_name: None,
        }
    );
}

// upstream: "retries with GITHUB_TOKEN when the anonymous request is rate-limited"
#[test]
fn retries_with_github_token_when_anonymous_request_is_rate_limited() {
    let (_lock, env) =
        EnvGuard::new(&["GITHUB_TOKEN", "GH_TOKEN", "SKILLS_GITHUB_API_URL", "PATH"]);
    reset_repo_tree_auth_state();
    let root = tempfile::tempdir().expect("tempdir");
    let bin = root.path().join("bin");
    let log = root.path().join("gh.log");
    fake_gh(&bin, &log, "notfound");
    env.set("PATH", &path_with(&bin));
    env.set("GITHUB_TOKEN", "ghp_test");
    env.remove("GH_TOKEN");

    let server = spawn_scripted(vec![rate_limited(), ok(PUBLIC_REPO)]);
    env.set("SKILLS_GITHUB_API_URL", &server.base);

    let private = is_repo_private("owner", "repo", true).expect("is private");
    assert_eq!(private, Some(false));

    let requests = requests_of(&server);
    assert_eq!(requests.len(), 2, "requests={requests:?}");
    assert!(
        !requests[0].to_lowercase().contains("authorization:"),
        "first request must be anonymous: {}",
        requests[0]
    );
    assert!(
        requests[1]
            .to_lowercase()
            .contains("authorization: bearer ghp_test"),
        "retry must present GITHUB_TOKEN: {}",
        requests[1]
    );
    assert_eq!(gh_log(&log), "", "token retry must not fall through to gh");
}

// upstream: "falls back to `gh api` when rate-limited and no token is set"
// Fake `gh` is a Unix shell script; Windows spawns only find `gh.exe`.
#[cfg(unix)]
#[test]
fn falls_back_to_gh_api_when_rate_limited_and_no_token_is_set() {
    let (_lock, env) =
        EnvGuard::new(&["GITHUB_TOKEN", "GH_TOKEN", "SKILLS_GITHUB_API_URL", "PATH"]);
    reset_repo_tree_auth_state();
    let root = tempfile::tempdir().expect("tempdir");
    let bin = root.path().join("bin");
    let log = root.path().join("gh.log");
    fake_gh(&bin, &log, "public");
    env.set("PATH", &path_with(&bin));
    env.remove("GITHUB_TOKEN");
    env.remove("GH_TOKEN");

    let server = spawn_scripted(vec![rate_limited(), rate_limited()]);
    env.set("SKILLS_GITHUB_API_URL", &server.base);

    let private = is_repo_private("owner", "repo", true).expect("is private");
    assert_eq!(private, Some(false));

    let log_text = gh_log(&log);
    assert_eq!(
        log_text.trim(),
        "api repos/owner/repo --method GET --hostname github.com",
        "gh argv"
    );
}

// upstream: "reports a private repo that only an authenticated request can see"
#[test]
fn reports_a_private_repo_that_only_an_authenticated_request_can_see() {
    let (_lock, env) =
        EnvGuard::new(&["GITHUB_TOKEN", "GH_TOKEN", "SKILLS_GITHUB_API_URL", "PATH"]);
    reset_repo_tree_auth_state();
    let root = tempfile::tempdir().expect("tempdir");
    let bin = root.path().join("bin");
    let log = root.path().join("gh.log");
    fake_gh(&bin, &log, "notfound");
    env.set("PATH", &path_with(&bin));
    env.remove("GITHUB_TOKEN");
    env.set("GH_TOKEN", "gho_test");

    let server = spawn_scripted(vec![
        not_found(),
        ok(r#"{"private":true,"full_name":"owner/secret"}"#),
    ]);
    env.set("SKILLS_GITHUB_API_URL", &server.base);

    let private = is_repo_private("owner", "secret", true).expect("is private");
    assert_eq!(private, Some(true));

    let requests = requests_of(&server);
    assert_eq!(requests.len(), 2, "requests={requests:?}");
    assert!(
        requests[1]
            .to_lowercase()
            .contains("authorization: bearer gho_test"),
        "retry must present GH_TOKEN: {}",
        requests[1]
    );
}

// upstream: "returns null when the repo is not visible with any credentials"
// Fake `gh` is a Unix shell script; Windows spawns only find `gh.exe`.
#[cfg(unix)]
#[test]
fn returns_none_when_the_repo_is_not_visible_with_any_credentials() {
    let (_lock, env) =
        EnvGuard::new(&["GITHUB_TOKEN", "GH_TOKEN", "SKILLS_GITHUB_API_URL", "PATH"]);
    reset_repo_tree_auth_state();
    let root = tempfile::tempdir().expect("tempdir");
    let bin = root.path().join("bin");
    let log = root.path().join("gh.log");
    fake_gh(&bin, &log, "notfound");
    env.set("PATH", &path_with(&bin));
    env.remove("GITHUB_TOKEN");
    env.remove("GH_TOKEN");

    let server = spawn_scripted(vec![not_found(), not_found(), not_found(), not_found()]);
    env.set("SKILLS_GITHUB_API_URL", &server.base);

    let info = fetch_github_repo_info("owner", "missing", false).expect("fetch repo info");
    assert_eq!(info, None, "invisible repo must resolve to null info");
    let private = is_repo_private("owner", "missing", false).expect("is private");
    assert_eq!(private, None);

    assert!(
        !requests_of(&server).is_empty(),
        "anonymous lookup must have been attempted"
    );
    assert!(
        gh_log(&log).contains("api repos/owner/missing"),
        "gh fallback must have been attempted: {}",
        gh_log(&log)
    );
}

// upstream: it.each "reports unknown privacy when GitHub gives %s" —
// rate-limited with no fallback / a server error / a network error.
// fetchGitHubRepoInfo resolves {private: null, fullName: null};
// isRepoPrivate resolves null. gh is ENOENT (empty PATH).
#[test]
fn reports_unknown_privacy_when_rate_limited_with_no_fallback() {
    assert_unknown_privacy("rate-limited", UnknownServer::RateLimited);
}

#[test]
fn reports_unknown_privacy_on_a_server_error() {
    assert_unknown_privacy("server error", UnknownServer::Status502);
}

#[test]
fn reports_unknown_privacy_on_a_network_error() {
    assert_unknown_privacy("network error", UnknownServer::Network);
}

enum UnknownServer {
    RateLimited,
    Status502,
    Network,
}

fn assert_unknown_privacy(label: &str, kind: UnknownServer) {
    let (_lock, env) =
        EnvGuard::new(&["GITHUB_TOKEN", "GH_TOKEN", "SKILLS_GITHUB_API_URL", "PATH"]);
    reset_repo_tree_auth_state();
    let root = tempfile::tempdir().expect("tempdir");
    env.set("PATH", &no_gh_path(&root.path().join("empty-bin")));
    env.remove("GITHUB_TOKEN");
    env.remove("GH_TOKEN");

    let server = spawn_scripted(match kind {
        UnknownServer::RateLimited => vec![rate_limited(), rate_limited()],
        UnknownServer::Status502 => vec![(
            "502 Bad Gateway".to_string(),
            "Content-Type: text/plain".to_string(),
            String::new(),
        )],
        UnknownServer::Network => vec![],
    });
    // Network error: point the API base at a closed port (just-released).
    let base = match kind {
        UnknownServer::Network => {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral");
            let port = listener.local_addr().unwrap().port();
            drop(listener);
            format!("http://127.0.0.1:{port}")
        }
        _ => server.base.clone(),
    };
    env.set("SKILLS_GITHUB_API_URL", &base);

    let info = fetch_github_repo_info("owner", "repo", true)
        .expect("fetch repo info")
        .unwrap_or_else(|| panic!("{label}: unknown outcome must still resolve an info record"));
    assert_eq!(
        info,
        GitHubRepoInfo {
            private: None,
            full_name: None,
        },
        "{label}"
    );
    let private = is_repo_private("owner", "repo", true).expect("is private");
    assert_eq!(private, None, "{label}");
    let _ = &server;
}

// upstream: "rejects an invalid owner/repo without any request"
#[test]
fn rejects_an_invalid_owner_without_any_request() {
    let (_lock, env) =
        EnvGuard::new(&["GITHUB_TOKEN", "GH_TOKEN", "SKILLS_GITHUB_API_URL", "PATH"]);
    reset_repo_tree_auth_state();
    let root = tempfile::tempdir().expect("tempdir");
    let bin = root.path().join("bin");
    let log = root.path().join("gh.log");
    fake_gh(&bin, &log, "public");
    env.set("PATH", &path_with(&bin));
    env.remove("GITHUB_TOKEN");
    env.remove("GH_TOKEN");

    let server = spawn_scripted(vec![]);
    env.set("SKILLS_GITHUB_API_URL", &server.base);

    let info = fetch_github_repo_info("bad owner", "repo", false).expect("fetch repo info");
    assert_eq!(info, None);
    let private = is_repo_private("bad owner", "repo", false).expect("is private");
    assert_eq!(private, None);

    assert!(
        requests_of(&server).is_empty(),
        "no HTTP request may be made for an invalid owner: {:?}",
        requests_of(&server)
    );
    assert_eq!(
        gh_log(&log),
        "",
        "gh must not be invoked for an invalid owner"
    );
}
