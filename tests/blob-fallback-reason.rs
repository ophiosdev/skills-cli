//!
//! upstream mocks `fetch` (queued responses) and `execFile` (`gh` always errors),
//! then asserts `tryBlobInstall` calls `onFallback` exactly once with
//! `{ reason: 'rate-limited' | 'tree-unavailable' }` -- or stays silent.
//! The Rust stub has no callback: `TryBlobInstallOptions` only carries
//! `subpath`/`skill_filter`, and `try_blob_install` returns
//! `Result<Option<BlobInstallResult>>`. Adaptations below:
//! - `onFallback` reason -> observable session effect: after a rate-limit
//!   response the next `fetch_repo_tree` skips the anonymous request and
//!   sends `Authorization` first; after a plain 404 it does not. The exact
//!   reason value is not observable until an `on_fallback` field (and a
//!   `RateLimited` variant; the current enum only has `TreeUnavailable`
//!   plus unrelated variants) is added to the stub.
//! - token/credential state -> `GITHUB_TOKEN`/`GH_TOKEN` env vars.
//! - `gh api` failures -> a fake `gh` script failing on PATH (unix).
//! - the explicit-`ref` case has no Rust option field (`ref` is missing);
//!   the malformed-owner early return on the same upstream guard line is asserted
//!   instead (null result, zero requests).
//!   upstream `null` maps to `Ok(None)`.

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
            headers: Vec::new(),
            body: body.to_string(),
        }
    }
    fn rate_limited() -> Self {
        Self {
            status: 403,
            headers: vec![
                ("content-type".to_string(), "application/json".to_string()),
                ("x-ratelimit-remaining".to_string(), "0".to_string()),
            ],
            body: "{\"message\":\"API rate limit exceeded\"}".to_string(),
        }
    }
    fn not_found() -> Self {
        Self::json(404, serde_json::json!({ "message": "Not Found" }))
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
                    // Accepted sockets inherit nonblocking mode on macOS.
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
                    out.push_str(&format!(
                        "Content-Type: application/json\r\n\r\n{}",
                        resp.body
                    ));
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
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

#[test]
fn server_waits_for_complete_request_headers() {
    let server = Server::queue(
        vec![Resp::json(200, serde_json::json!({ "ok": true }))],
        Resp::not_found(),
    );
    let mut stream =
        std::net::TcpStream::connect(server.base.strip_prefix("http://").unwrap()).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();

    std::thread::sleep(Duration::from_millis(50));
    assert!(server.recorded().is_empty());
    stream.write_all(b"GET /delayed HTTP/1.1\r\n").unwrap();
    std::thread::sleep(Duration::from_millis(50));
    assert!(server.recorded().is_empty());
    stream
        .write_all(b"Host: localhost\r\nConnection: close\r\n\r\n")
        .unwrap();

    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    let recorded = server.recorded();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].path, "/delayed");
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
        ("GITHUB_TOKEN", None),
        ("GH_TOKEN", None),
        ("GH_HOST", None),
    ];
    pairs.extend(extra.iter().cloned());
    pairs
}

/// Fake `gh` that always fails like upstream `ghNotAuthenticated`. Returns the log
/// path; the fake bin dir is prepended to PATH by the caller.
#[cfg(unix)]
fn fake_gh_error(dir: &std::path::Path) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let log = dir.join("gh.log");
    let script = bin.join("gh");
    std::fs::write(
        &script,
        "#!/bin/sh\necho \"$@\" >> \"$GH_FAKE_LOG\"\necho 'gh is not authenticated' >&2\nexit 1\n",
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

const SAMPLE_TREE: &str = r#"{"sha":"deadbeef","tree":[{"path":"README.md","type":"blob","sha":"aaaa"},{"path":"skills","type":"tree","sha":"bbbb"}]}"#;

#[cfg(unix)]
#[test]
fn reports_rate_limited_when_the_rate_limit_stops_the_tree_read() {
    let dir = tempfile::tempdir().unwrap();
    let gh_log = fake_gh_error(dir.path());
    let bin = dir.path().join("bin");
    let server = Server::queue(
        vec![
            Resp::rate_limited(),
            Resp::json(200, serde_json::from_str(SAMPLE_TREE).unwrap()),
        ],
        Resp::rate_limited(),
    );
    let _guard = env_guard(&api_env(
        &server.base,
        &[
            ("PATH", Some(path_with(&bin))),
            ("GH_FAKE_LOG", Some(gh_log.to_string_lossy().into_owned())),
        ],
    ));
    skills::sources::blob::reset_repo_tree_auth_state();

    let result = skills::sources::blob::try_blob_install(
        "vercel/skills",
        &skills::sources::blob::TryBlobInstallOptions::default(),
    )
    .expect("try blob install");

    assert_eq!(result, None);
    let recorded = server.recorded();
    assert_eq!(recorded.len(), 1);
    assert_eq!(
        recorded[0].path,
        "/repos/vercel/skills/git/trees/HEAD?recursive=1"
    );
    assert_eq!(recorded[0].authorization, None);
    // upstream: `gh api` asked once per candidate branch (HEAD, main, master).
    let gh_lines = gh_log_lines(&gh_log);
    assert_eq!(gh_lines.len(), 3, "gh log: {gh_lines:?}");
    for line in &gh_lines {
        assert!(
            line.contains("repos/vercel/skills/git/trees/"),
            "gh args: {line}"
        );
    }

    // Rate-limited reason is observable through session state: the next
    // tree read skips the anonymous request and authenticates first.
    std::env::set_var("GITHUB_TOKEN", "ghp_fake_token");
    let tree = skills::sources::blob::fetch_repo_tree("vercel/skills", Some("main"))
        .expect("authenticated retry");
    assert_eq!(tree.sha, "deadbeef");
    assert_eq!(tree.branch, "main");
    let recorded = server.recorded();
    assert_eq!(recorded.len(), 2);
    assert_eq!(
        recorded[1].path,
        "/repos/vercel/skills/git/trees/main?recursive=1"
    );
    assert_eq!(
        recorded[1].authorization.as_deref(),
        Some("Bearer ghp_fake_token")
    );
}

#[cfg(unix)]
#[test]
fn reports_tree_unavailable_not_rate_limited_for_other_tree_failures() {
    let dir = tempfile::tempdir().unwrap();
    let gh_log = fake_gh_error(dir.path());
    let bin = dir.path().join("bin");
    let server = Server::queue(
        vec![
            Resp::not_found(),
            Resp::not_found(),
            Resp::json(200, serde_json::from_str(SAMPLE_TREE).unwrap()),
        ],
        Resp::not_found(),
    );
    let _guard = env_guard(&api_env(
        &server.base,
        &[
            ("PATH", Some(path_with(&bin))),
            ("GH_FAKE_LOG", Some(gh_log.to_string_lossy().into_owned())),
        ],
    ));
    skills::sources::blob::reset_repo_tree_auth_state();

    let result = skills::sources::blob::try_blob_install(
        "vercel/skills",
        &skills::sources::blob::TryBlobInstallOptions::default(),
    )
    .expect("try blob install");

    assert_eq!(result, None);
    let recorded = server.recorded();
    assert_eq!(recorded.len(), 1);
    assert_eq!(
        recorded[0].path,
        "/repos/vercel/skills/git/trees/HEAD?recursive=1"
    );
    let gh_lines = gh_log_lines(&gh_log);
    assert_eq!(gh_lines.len(), 3, "gh log: {gh_lines:?}");

    // A 404 must NOT set the session rate-limit flag: the next read still
    // tries anonymously first, then retries with the token.
    std::env::set_var("GITHUB_TOKEN", "ghp_fake_token");
    let tree = skills::sources::blob::fetch_repo_tree("vercel/skills", Some("main"))
        .expect("authenticated retry");
    assert_eq!(tree.sha, "deadbeef");
    let recorded = server.recorded();
    assert_eq!(recorded.len(), 3);
    assert_eq!(
        recorded[1].path,
        "/repos/vercel/skills/git/trees/main?recursive=1"
    );
    assert_eq!(recorded[1].authorization, None);
    assert_eq!(
        recorded[2].authorization.as_deref(),
        Some("Bearer ghp_fake_token")
    );
}

#[cfg(unix)]
#[test]
fn stays_silent_for_an_explicit_ref_which_skips_the_fast_path() {
    // upstream passes `{ ref: 'v1.0.0', onFallback }` and expects no fetch and no
    // callback. Rust `TryBlobInstallOptions` has no `ref` (or `on_fallback`)
    // field yet, so the same early-return line is exercised through its
    // other guard: a malformed owner/repo also returns `None` silently.
    let dir = tempfile::tempdir().unwrap();
    let gh_log = fake_gh_error(dir.path());
    let bin = dir.path().join("bin");
    let server = Server::queue(vec![], Resp::not_found());
    let _guard = env_guard(&api_env(
        &server.base,
        &[
            ("PATH", Some(path_with(&bin))),
            ("GH_FAKE_LOG", Some(gh_log.to_string_lossy().into_owned())),
        ],
    ));
    skills::sources::blob::reset_repo_tree_auth_state();

    let result = skills::sources::blob::try_blob_install(
        "vercel",
        &skills::sources::blob::TryBlobInstallOptions {
            subpath: None,
            skill_filter: None,
            ..Default::default()
        },
    )
    .expect("try blob install");

    assert_eq!(result, None);
    assert_eq!(server.recorded().len(), 0);
    assert_eq!(gh_log_lines(&gh_log).len(), 0);
}

#[test]
fn stays_silent_when_the_repository_has_no_skills() {
    let server = Server::queue(
        vec![Resp::json(
            200,
            serde_json::json!({
                "sha": "deadbeef",
                "tree": [{ "path": "README.md", "type": "blob", "sha": "aaaa" }],
            }),
        )],
        Resp::not_found(),
    );
    let _guard = env_guard(&api_env(&server.base, &[]));
    skills::sources::blob::reset_repo_tree_auth_state();

    let result = skills::sources::blob::try_blob_install(
        "vercel/skills",
        &skills::sources::blob::TryBlobInstallOptions::default(),
    )
    .expect("try blob install");

    assert_eq!(result, None);
    let recorded = server.recorded();
    assert_eq!(recorded.len(), 1);
    assert_eq!(
        recorded[0].path,
        "/repos/vercel/skills/git/trees/HEAD?recursive=1"
    );
    assert_eq!(
        recorded
            .iter()
            .filter(|r| r.path.contains("/api/download/"))
            .count(),
        0
    );
}

#[cfg(unix)]
#[test]
fn works_without_a_callback() {
    // Rust has no callback parameter at all; this still pins the upstream outcome:
    // a rate-limited tree read resolves to `None` instead of erroring.
    let dir = tempfile::tempdir().unwrap();
    let gh_log = fake_gh_error(dir.path());
    let bin = dir.path().join("bin");
    let server = Server::queue(vec![Resp::rate_limited()], Resp::rate_limited());
    let _guard = env_guard(&api_env(
        &server.base,
        &[
            ("PATH", Some(path_with(&bin))),
            ("GH_FAKE_LOG", Some(gh_log.to_string_lossy().into_owned())),
        ],
    ));
    skills::sources::blob::reset_repo_tree_auth_state();

    let result = skills::sources::blob::try_blob_install(
        "vercel/skills",
        &skills::sources::blob::TryBlobInstallOptions::default(),
    )
    .expect("try blob install without callback");

    assert_eq!(result, None);
    let recorded = server.recorded();
    assert_eq!(recorded.len(), 1);
    assert_eq!(
        recorded[0].path,
        "/repos/vercel/skills/git/trees/HEAD?recursive=1"
    );
}
