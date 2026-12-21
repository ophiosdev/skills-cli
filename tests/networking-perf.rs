//!
//! upstream stubs global `fetch` (well-known probe, blob tree/raw) and uses a real
//! local git repo for `getRemoteHeadCommit` / `fetchSources`. Rust mapping:
//! - Well-known parallel probe: in-process `WELL_KNOWN_PROVIDER.fetch_index`
//!   against a localhost delay `TcpListener` server that records peak
//!   in-flight requests. GAP: the Rust stub returns
//!   `Vec<NormalizedWellKnownEntry>` with no `resolvedWellKnownPath` field,
//!   so upstream's `index.resolvedWellKnownPath === ".well-known/agent-skills"`
//!   maps to the winning entry (`root-skill`) plus its `source_url`
//!   containing `/.well-known/agent-skills/`.
//! - `getRemoteHeadCommit`: real local git repo (`git ls-remote` semantics).
//!   GAP/mapping: upstream `null` maps to `Err` for the missing-ref, `ext::` and
//!   `--upload-pack=` cases (the existing stub-test convention in this repo:
//!   rejected/unresolvable remotes are `Err`, `Ok(Some(sha))` when resolved).
//! - `fetchSources` shared clone: in-process `fetch_sources` /
//!   `release_source` over a real local git repo, exactly as upstream.
//! - Private-repo blob case: in-process `try_blob_install` behind
//!   `SKILLS_GITHUB_API_URL` / `SKILLS_DOWNLOAD_URL` / `SKILLS_RAW_URL`
//!   localhost seams. GAP: upstream passes a `getToken` callback; the Rust stub
//!   signature has no token parameter, so the token comes from the
//!   `GITHUB_TOKEN` env var (repo-wide convention, see
//!   tests/blob-fetch-tree-auth.rs). upstream `null` maps to `Ok(None)` here.
//!   Env mutation is serialised on `ENV_LOCK` and restored on drop.
use skills::commands::add::pipeline::{fetch_sources, release_source, SourceRequest};
use skills::sources::blob::{reset_repo_tree_auth_state, try_blob_install, TryBlobInstallOptions};
use skills::sources::git::get_remote_head_commit;
use skills::sources::wellknown::WELL_KNOWN_PROVIDER;
use skills::types::{ParsedSource, SourceKind};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

// --- env guard (in-process seams) --------------------------------------------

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
        for (key, value) in self.saved.drain(..) {
            match value {
                Some(v) => std::env::set_var(key, v),
                None => std::env::remove_var(key),
            }
        }
    }
}

// --- scripted delay server ----------------------------------------------------

#[derive(Debug, Clone)]
struct Recorded {
    path: String,
    authorization: Option<String>,
}

type Handler = Arc<dyn Fn(&Recorded) -> (u16, Vec<u8>) + Send + Sync>;

struct Server {
    base: String,
    recorded: Arc<Mutex<Vec<Recorded>>>,
    peak: Arc<AtomicUsize>,
    shutdown: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Server {
    fn start<F>(delay: Duration, handler: F) -> Self
    where
        F: Fn(&Recorded) -> (u16, Vec<u8>) + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind server");
        listener.set_nonblocking(true).expect("nonblocking");
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let handler: Handler = Arc::new(handler);
        let recorded: Arc<Mutex<Vec<Recorded>>> = Arc::new(Mutex::new(Vec::new()));
        let in_flight = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let shutdown = Arc::new(AtomicBool::new(false));
        let thread_recorded = recorded.clone();
        let thread_in_flight = in_flight.clone();
        let thread_peak = peak.clone();
        let thread_shutdown = shutdown.clone();
        let handle = std::thread::spawn(move || loop {
            if thread_shutdown.load(Ordering::Relaxed) {
                break;
            }
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream.set_nonblocking(false).expect("blocking stream");
                    let recorded = thread_recorded.clone();
                    let in_flight = thread_in_flight.clone();
                    let peak = thread_peak.clone();
                    let handler = handler.clone();
                    std::thread::spawn(move || {
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                        let mut buf: Vec<u8> = Vec::new();
                        let mut chunk = [0u8; 4096];
                        loop {
                            match stream.read(&mut chunk) {
                                Ok(0) | Err(_) => break,
                                Ok(n) => {
                                    buf.extend_from_slice(&chunk[..n]);
                                    if buf.windows(4).any(|w| w == b"\r\n\r\n") || buf.len() > 65536
                                    {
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
                            path: path.clone(),
                            authorization,
                        };
                        recorded
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push(req.clone());
                        let now = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                        peak.fetch_max(now, Ordering::SeqCst);
                        if !delay.is_zero() {
                            std::thread::sleep(delay);
                        }
                        let (status, body) = handler(&req);
                        in_flight.fetch_sub(1, Ordering::SeqCst);
                        let resp = format!(
                            "HTTP/1.1 {} X\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            status,
                            if path.ends_with(".json") {
                                "application/json"
                            } else {
                                "text/plain"
                            },
                            body.len()
                        );
                        let _ = stream.write_all(resp.as_bytes());
                        let _ = stream.write_all(&body);
                    });
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(_) => std::thread::sleep(Duration::from_millis(5)),
            }
        });
        Self {
            base,
            recorded,
            peak,
            shutdown,
            handle: Some(handle),
        }
    }

    fn peak(&self) -> usize {
        self.peak.load(Ordering::SeqCst)
    }

    fn recorded(&self) -> Vec<Recorded> {
        self.recorded
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn paths(&self) -> Vec<String> {
        self.recorded().into_iter().map(|r| r.path).collect()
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

// --- upstream: probes all well-known index candidates in parallel -------------------

#[test]
fn probes_all_well_known_index_candidates_in_parallel_preserving_priority() {
    // Keep ambient seams out of the in-process call (direct localhost base).
    let _guard = env_guard(&[
        ("SKILLS_DOWNLOAD_URL", None),
        ("SKILLS_GITHUB_API_URL", None),
        ("SKILLS_RAW_URL", None),
    ]);
    let server = Server::start(Duration::from_millis(25), |req: &Recorded| {
        let json = |value: serde_json::Value| (200, value.to_string().into_bytes());
        match req.path.as_str() {
            "/docs/.well-known/skills/index.json" => json(serde_json::json!({
                "skills": [{ "name": "scoped-skill", "description": "Scoped", "files": ["SKILL.md"] }]
            })),
            "/.well-known/agent-skills/index.json" => json(serde_json::json!({
                "skills": [{ "name": "root-skill", "description": "Root", "files": ["SKILL.md"] }]
            })),
            _ => (404, b"Not Found".to_vec()),
        }
    });

    let entries = WELL_KNOWN_PROVIDER
        .fetch_index(&format!("{}/docs", server.base))
        .expect("fetch_index over localhost probe server");

    // upstream: maxInFlight === 4 (all four candidates probed concurrently).
    assert_eq!(server.peak(), 4, "recorded: {:?}", server.paths());
    // upstream: resolvedWellKnownPath === ".well-known/agent-skills" (root beats
    // scoped ".well-known/skills" per WELL_KNOWN_PATHS order). The Rust stub
    // has no resolved-path field; the winning entry + its source_url carry
    // the same fact (see header gap).
    assert_eq!(entries.len(), 1, "entries: {entries:?}");
    assert_eq!(entries[0].name, "root-skill");
    assert_eq!(entries[0].description, "Root");
    assert!(
        entries[0].source_url.contains("/.well-known/agent-skills/"),
        "source_url={}",
        entries[0].source_url
    );
}

// --- git helpers --------------------------------------------------------------

fn git_out(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .current_dir(repo)
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn git_ok(repo: &Path, args: &[&str]) {
    let _ = git_out(repo, args);
}

fn file_url(path: &Path) -> String {
    format!("file://{}", path.display())
}

// --- upstream: resolves HEAD, branches, lightweight + annotated tags ----------------

#[test]
fn resolves_head_branches_and_tags_via_get_remote_head_commit() {
    let root = tempfile::tempdir().expect("tempdir");
    let repo = root.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git_ok(&repo, &["init", "-q", "-b", "main"]);
    common_write(&repo.join("README.md"), "# test\n");
    git_ok(&repo, &["add", "."]);
    git_ok(&repo, &["commit", "-q", "-m", "initial"]);
    let sha1 = git_out(&repo, &["rev-parse", "HEAD"]);
    git_ok(&repo, &["tag", "v1.0.0"]);
    git_ok(&repo, &["tag", "-a", "v1.0.0-ann", "-m", "annotated"]);

    git_ok(&repo, &["checkout", "-q", "-b", "feature"]);
    common_write(&repo.join("README.md"), "# feature\n");
    git_ok(&repo, &["add", "."]);
    git_ok(&repo, &["commit", "-q", "-m", "feature"]);
    let sha2 = git_out(&repo, &["rev-parse", "HEAD"]);

    let repo_url = file_url(&repo);
    assert_eq!(
        get_remote_head_commit(&repo_url, None).expect("HEAD"),
        Some(sha2.clone())
    );
    assert_eq!(
        get_remote_head_commit(&repo_url, Some("main")).expect("main"),
        Some(sha1.clone())
    );
    assert_eq!(
        get_remote_head_commit(&repo_url, Some("feature")).expect("feature"),
        Some(sha2.clone())
    );
    assert_eq!(
        get_remote_head_commit(&repo_url, Some("v1.0.0")).expect("lightweight tag"),
        Some(sha1.clone())
    );
    assert_eq!(
        get_remote_head_commit(&repo_url, Some("v1.0.0-ann")).expect("annotated tag"),
        Some(sha1.clone())
    );
    // upstream null -> Err (see header mapping).
    assert!(get_remote_head_commit(&repo_url, Some("nonexistent-ref")).is_err());
    assert!(get_remote_head_commit("ext::sh -c echo", None).is_err());
    assert!(get_remote_head_commit("--upload-pack=evil", None).is_err());
}

fn common_write(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, content).unwrap();
}

// --- upstream: shares one clone across fetchSources requests -------------------------

#[test]
fn shares_one_clone_across_fetch_sources_requests_and_refcounts_cleanup() {
    let root = tempfile::tempdir().expect("tempdir");
    let repo = root.path().join("repo");
    for name in ["alpha", "beta"] {
        common_write(
            &repo.join("skills").join(name).join("SKILL.md"),
            &format!("---\nname: {name}\ndescription: {name}\n---\n"),
        );
    }
    git_ok(&repo, &["init", "-q", "-b", "main"]);
    git_ok(&repo, &["add", "."]);
    git_ok(&repo, &["commit", "-q", "-m", "skills"]);

    let url = file_url(&repo);
    let request = |subpath: &str, skill: &str| SourceRequest {
        parsed: ParsedSource {
            kind: SourceKind::Git,
            url: url.clone(),
            subpath: Some(subpath.to_string()),
            local_path: None,
            r#ref: None,
            skill_filter: None,
        },
        skills: vec![skill.to_string()],
        ..Default::default()
    };
    let fetched = fetch_sources(&[
        request("skills/alpha", "alpha"),
        request("skills/beta", "beta"),
    ]);

    assert_eq!(fetched.len(), 2);
    for (source, expected) in fetched.iter().zip(["alpha", "beta"]) {
        assert_eq!(source.error, None, "error: {:?}", source.error);
        let resolved = source.resolved.as_ref().expect("resolved source");
        let names: Vec<&str> = resolved.skills.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, [expected]);
    }
    let shared_dir = fetched[0]
        .resolved
        .as_ref()
        .expect("first resolved")
        .temp_dir
        .clone()
        .expect("shared tempDir must be set");
    assert_eq!(
        fetched[1]
            .resolved
            .as_ref()
            .expect("second resolved")
            .temp_dir,
        Some(shared_dir.clone())
    );
    assert!(shared_dir.exists());

    // Releasing the first consumer must keep the shared tempDir alive.
    release_source(&fetched[0]);
    assert!(shared_dir.exists(), "shared tempDir removed early");

    // Releasing the last consumer removes the tempDir.
    release_source(&fetched[1]);
    assert!(!shared_dir.exists(), "shared tempDir leaked");
}

// --- upstream: never contacts skills.sh when an authenticated tree resolves ----------

#[test]
fn never_contacts_skills_sh_when_an_authenticated_tree_resolves_a_private_repo() {
    reset_repo_tree_auth_state();
    let a40 = "a".repeat(40);
    let b40 = "b".repeat(40);
    let server = Server::start(Duration::ZERO, move |req: &Recorded| {
        if req
            .path
            .starts_with("/repos/heygen-com/secret-repo/git/trees/")
        {
            if req.authorization.is_none() {
                return (404, b"Not Found".to_vec());
            }
            let body = serde_json::json!({
                "sha": a40.clone(),
                "tree": [{ "path": "skills/secret-skill/SKILL.md", "type": "blob", "sha": b40.clone() }],
            });
            return (200, body.to_string().into_bytes());
        }
        if req.path.starts_with("/heygen-com/secret-repo/") {
            // Raw-content fetch for the authenticated tree: upstream answers 404.
            return (404, b"Not Found".to_vec());
        }
        (404, b"not found".to_vec())
    });

    let _guard = env_guard(&[
        ("GITHUB_TOKEN", Some("ghp_test_token")),
        ("GH_TOKEN", None),
        ("SKILLS_GITHUB_API_URL", Some(server.base.as_str())),
        ("SKILLS_DOWNLOAD_URL", Some(server.base.as_str())),
        ("SKILLS_RAW_URL", Some(server.base.as_str())),
        ("SKILLS_GITHUB_RAW_URL", Some(server.base.as_str())),
    ]);
    reset_repo_tree_auth_state();

    let options = TryBlobInstallOptions {
        subpath: None,
        skill_filter: Some("secret-skill".to_string()),
        ..Default::default()
    };
    let result = try_blob_install("heygen-com/secret-repo", &options);
    assert!(matches!(result, Ok(None)), "result: {result:?}");

    let recorded = server.recorded();
    assert!(
        recorded.iter().any(|r| r
            .authorization
            .as_deref()
            .is_some_and(|a| a.to_lowercase().contains("ghp_test_token"))),
        "authenticated tree request missing: {recorded:?}"
    );
    assert!(
        !server.paths().iter().any(|p| p.contains("skills.sh")),
        "skills.sh must never be contacted: {:?}",
        server.paths()
    );
}
