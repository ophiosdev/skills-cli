//!
//! upstream stubs `fetch` and asserts on the mock's recorded calls. Rust has no
//! fetch injection in `fetch_gitea_repo_tree(origin, owner_repo, ref)`, so
//! each case runs against a localhost `TcpListener` server (the `origin`
//! argument points at it) and assertions read the recorded request paths and
//! headers. upstream returns `null` on failure; the Rust signature returns
//! `Result<RepoTree>`, so `null` maps to `Err` (paired with exact request
//! assertions in every case). The upstream token-resolver callback
//! (`() => 'test-token'`) has no Rust parameter: the credential is passed via
//! the `GITEA_TOKEN` env var, which `get_gitea_token()` reads.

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
    body: String,
}

impl Resp {
    fn json(status: u16, body: serde_json::Value) -> Self {
        Self {
            status,
            body: body.to_string(),
        }
    }
    fn text(status: u16, body: &str) -> Self {
        Self {
            status,
            body: body.to_string(),
        }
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
                    let out = format!(
                        "HTTP/1.1 {} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        resp.status,
                        resp.body.len(),
                        resp.body
                    );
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

fn env_guard(pairs: &[(&str, Option<&str>)]) -> EnvGuard {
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

#[test]
fn falls_back_from_head_to_main_and_filters_submodule_entries() {
    let _guard = env_guard(&[("GITEA_TOKEN", None)]);
    let server = Server::queue(
        vec![
            Resp::text(404, "not found"),
            Resp::json(
                200,
                serde_json::json!({
                    "sha": "a".repeat(40),
                    "tree": [
                        { "path": "skills", "type": "tree", "sha": "b".repeat(40) },
                        { "path": "skills/review/SKILL.md", "type": "blob", "sha": "c".repeat(40) },
                        { "path": "vendor/lib", "type": "commit", "sha": "d".repeat(40) },
                    ],
                }),
            ),
        ],
        Resp::text(404, "not found"),
    );

    let tree = skills::sources::blob::fetch_gitea_repo_tree(&server.base, "acme/skills", None)
        .expect("main tree");

    assert_eq!(tree.branch, "main");
    assert_eq!(tree.sha, "a".repeat(40));
    let paths: Vec<&str> = tree.tree.iter().map(|entry| entry.path.as_str()).collect();
    assert_eq!(paths, ["skills", "skills/review/SKILL.md"]);
    assert_eq!(
        server.paths(),
        [
            "/api/v1/repos/acme/skills/git/trees/HEAD?recursive=true",
            "/api/v1/repos/acme/skills/git/trees/main?recursive=true",
        ]
    );
}

#[test]
fn sends_gitea_token_credentials_and_uses_the_requested_ref_only() {
    let _guard = env_guard(&[("GITEA_TOKEN", Some("test-token"))]);
    let server = Server::queue(vec![], Resp::text(404, "not found"));

    let result = skills::sources::blob::fetch_gitea_repo_tree(
        &server.base,
        "acme/skills",
        Some("release-1"),
    );

    assert!(result.is_err());
    let recorded = server.recorded();
    assert_eq!(recorded.len(), 1);
    assert_eq!(
        recorded[0].path,
        "/api/v1/repos/acme/skills/git/trees/release-1?recursive=true"
    );
    // Basic base64("test-token:") -- the upstream token resolver callback is
    // represented by the GITEA_TOKEN env var (no callback parameter exists).
    assert_eq!(
        recorded[0].authorization.as_deref(),
        Some("Basic dGVzdC10b2tlbjo=")
    );
}

#[test]
fn returns_error_for_a_malformed_tree_payload() {
    let _guard = env_guard(&[("GITEA_TOKEN", None)]);
    let server = Server::queue(
        vec![Resp::json(200, serde_json::json!({ "nope": true }))],
        Resp::json(200, serde_json::json!({ "nope": true })),
    );

    let result =
        skills::sources::blob::fetch_gitea_repo_tree(&server.base, "acme/skills", Some("main"));

    assert!(result.is_err());
    assert_eq!(
        server.paths(),
        ["/api/v1/repos/acme/skills/git/trees/main?recursive=true"]
    );
}
