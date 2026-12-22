//!
//! upstream mocks `cloneRepo` (20ms delay + in-flight counter), the well-known
//! provider's `fetchAllSkills`, and `@clack/prompts`, then drives
//! `runInstallFromLock` in-process. Rust has no clone/provider mock seam, so:
//! - Overlap case: in-process `fetch_sources` against a `TcpListener` delay
//!   server. The server records per-request start/end `Instant`s and a peak
//!   in-flight count; two well-known sources (alpha-skill/beta-skill) are
//!   fetched in one batch. This replaces the upstream clone delay with the HTTP
//!   fetch path that `fetch_sources` also parallelises (documented seam
//!   substitution; the asserted property - peak 2, overlapping intervals,
//!   every skill resolved - is the upstream property).
//! - Remaining cases: real CLI `install` from a crafted lock over local git
//!   fixture repos (`file://`) plus the same delay server serving the
//!   well-known gamma skill. The upstream clone-call-count assertion (alpha cloned
//!   exactly once) has no Rust seam and is not asserted; its outcome twin
//!   (nested skill restored, root skill not installed under its name) is.
//! - `--frozen-lockfile` is passed explicitly; the harness strips `CI`, so
//!   the upstream `isCI -> false` mock is reproduced by the harness env allowlist.
mod common;
use common::*;
use skills::commands::add::pipeline::{fetch_sources, release_source, SourceRequest};
use skills::types::{ParsedSource, SourceKind};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf, MAIN_SEPARATOR};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const ALPHA_SKILL_MD: &str = "---\nname: alpha\ndescription: alpha skill\n---\n";
const BETA_SKILL_MD: &str = "---\nname: beta\ndescription: beta skill\n---\n";
const GAMMA_SKILL_MD: &str = "---\nname: gamma\ndescription: gamma skill\n---\n";
const ROOT_SKILL_MD: &str = "---\nname: root-skill\ndescription: Root\n---\n";

fn out(result: &CliResult) -> String {
    format!("{}{}", result.stdout, result.stderr)
}

fn is_hex64(s: &str) -> bool {
    s.len() == 64 && s.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'))
}

// --- delay HTTP server recording intervals + peak in-flight ------------------

#[derive(Debug, Clone)]
struct Interval {
    path: String,
    start: Instant,
    end: Instant,
}

struct DelayServer {
    base: String,
    routes: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    intervals: Arc<Mutex<Vec<Interval>>>,
    peak: Arc<AtomicUsize>,
    shutdown: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl DelayServer {
    fn start(delay: Duration) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind server");
        listener.set_nonblocking(true).expect("nonblocking");
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let routes: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::new(Mutex::new(HashMap::new()));
        let intervals: Arc<Mutex<Vec<Interval>>> = Arc::new(Mutex::new(Vec::new()));
        let in_flight = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let shutdown = Arc::new(AtomicBool::new(false));
        let thread_routes = routes.clone();
        let thread_intervals = intervals.clone();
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
                    let routes = thread_routes.clone();
                    let intervals = thread_intervals.clone();
                    let in_flight = thread_in_flight.clone();
                    let peak = thread_peak.clone();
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
                        let now = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                        peak.fetch_max(now, Ordering::SeqCst);
                        let start = Instant::now();
                        std::thread::sleep(delay);
                        let (status, body) =
                            match routes.lock().unwrap_or_else(|e| e.into_inner()).get(&path) {
                                Some(body) => (200, body.clone()),
                                None => (404, b"not found".to_vec()),
                            };
                        let end = Instant::now();
                        in_flight.fetch_sub(1, Ordering::SeqCst);
                        intervals
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push(Interval {
                                path: path.clone(),
                                start,
                                end,
                            });
                        let resp = format!(
                            "HTTP/1.1 {} X\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            status,
                            if path.ends_with(".json") { "application/json" } else { "text/plain" },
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
            routes,
            intervals,
            peak,
            shutdown,
            handle: Some(handle),
        }
    }

    fn set(&self, path: &str, body: &str) {
        self.routes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(path.to_string(), body.as_bytes().to_vec());
    }

    fn peak(&self) -> usize {
        self.peak.load(Ordering::SeqCst)
    }

    fn intervals(&self) -> Vec<Interval> {
        self.intervals
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn first_interval_containing(&self, needle: &str) -> Interval {
        self.intervals()
            .into_iter()
            .find(|i| i.path.contains(needle))
            .unwrap_or_else(|| panic!("no recorded request containing {needle}"))
    }
}

impl Drop for DelayServer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn wk_index_json(name: &str, description: &str) -> String {
    serde_json::json!({
        "skills": [{ "name": name, "description": description, "files": ["SKILL.md"] }]
    })
    .to_string()
}

fn well_known_request(base: &str, prefix: &str, skill: &str) -> SourceRequest {
    SourceRequest {
        parsed: ParsedSource {
            kind: SourceKind::WellKnown,
            url: format!("{base}{prefix}"),
            subpath: None,
            local_path: None,
            r#ref: None,
            skill_filter: None,
        },
        skills: vec![skill.to_string()],
        ..Default::default()
    }
}

// --- upstream: overlaps clones and still installs every skill ----------------------
// (adapted to the fetch_sources well-known seam; see header)

#[test]
fn fetches_sources_in_parallel_with_overlapping_requests() {
    let server = DelayServer::start(Duration::from_millis(30));
    server.set(
        "/one/.well-known/agent-skills/index.json",
        &wk_index_json("alpha-skill", "alpha"),
    );
    server.set(
        "/one/.well-known/agent-skills/alpha-skill/SKILL.md",
        "---\nname: alpha-skill\ndescription: alpha\n---\n",
    );
    server.set(
        "/two/.well-known/agent-skills/index.json",
        &wk_index_json("beta-skill", "beta"),
    );
    server.set(
        "/two/.well-known/agent-skills/beta-skill/SKILL.md",
        "---\nname: beta-skill\ndescription: beta\n---\n",
    );

    let requests = [
        well_known_request(&server.base, "/one", "alpha-skill"),
        well_known_request(&server.base, "/two", "beta-skill"),
    ];
    let fetched = fetch_sources(&requests);

    assert_eq!(fetched.len(), 2);
    for (fetched_source, expected) in fetched.iter().zip(["alpha-skill", "beta-skill"]) {
        assert_eq!(
            fetched_source.error, None,
            "error: {:?}",
            fetched_source.error
        );
        let resolved = fetched_source.resolved.as_ref().expect("resolved source");
        let names: Vec<&str> = resolved.skills.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, [expected]);
    }

    // upstream: peak in-flight clone count is exactly 2 for a 2-source batch; the
    // port asserts the bound (<= 2) plus interval overlap below, which
    // together pin the same property at this seam.
    assert!(
        server.peak() <= 2,
        "peak={} intervals: {:?}",
        server.peak(),
        server.intervals()
    );
    let one = server.first_interval_containing("/one/");
    let two = server.first_interval_containing("/two/");
    assert!(
        two.start < one.end && one.start < two.end,
        "requests did not overlap: one={one:?} two={two:?}"
    );

    for source in &fetched {
        release_source(source);
    }
}

// --- CLI install-from-lock fixtures -------------------------------------------

fn git(repo: &Path, args: &[&str]) {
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
}

struct CliFx {
    _root: tempfile::TempDir,
    home: PathBuf,
    project: PathBuf,
    alpha_repo: PathBuf,
    beta_repo: PathBuf,
    wk: DelayServer,
}

impl CliFx {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("tempdir");
        let home = root.path().join("home");
        let project = root.path().join("project");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&home).unwrap();

        let alpha_repo = root.path().join("alpha-repo");
        write_file(
            &alpha_repo.join(format!(
                "skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
            )),
            ALPHA_SKILL_MD,
        );
        git(&alpha_repo, &["init", "-q", "-b", "main"]);
        git(&alpha_repo, &["add", "."]);
        git(&alpha_repo, &["commit", "-q", "-m", "alpha"]);

        let beta_repo = root.path().join("beta-repo");
        write_file(
            &beta_repo.join(format!(
                "skills{MAIN_SEPARATOR}beta{MAIN_SEPARATOR}SKILL.md"
            )),
            BETA_SKILL_MD,
        );
        git(&beta_repo, &["init", "-q", "-b", "main"]);
        git(&beta_repo, &["add", "."]);
        git(&beta_repo, &["commit", "-q", "-m", "beta"]);

        let wk = DelayServer::start(Duration::from_millis(1));
        wk.set(
            "/.well-known/agent-skills/index.json",
            &wk_index_json("gamma", "gamma skill"),
        );
        wk.set("/.well-known/agent-skills/gamma/SKILL.md", GAMMA_SKILL_MD);

        Self {
            _root: root,
            home,
            project,
            alpha_repo,
            beta_repo,
            wk,
        }
    }

    fn file_url(path: &Path) -> String {
        format!("file://{}", path.display())
    }

    /// upstream beforeEach lock: alpha/beta git (`computedHash: "x"`), gamma
    /// well-known with `wellKnownDigest: "stale"`. The gamma `source` keeps
    /// the upstream literal; `sourceUrl` is the localhost server base.
    fn write_lock(&self, alpha_url: &str) {
        let lock = serde_json::json!({
            "version": 2,
            "skills": {
                "alpha": {
                    "source": "acme/alpha",
                    "sourceUrl": alpha_url,
                    "sourceType": "git",
                    "computedHash": "x",
                },
                "beta": {
                    "source": "acme/beta",
                    "sourceUrl": Self::file_url(&self.beta_repo),
                    "sourceType": "git",
                    "computedHash": "x",
                },
                "gamma": {
                    "source": "skills.example.com",
                    "sourceUrl": self.wk.base,
                    "sourceType": "well-known",
                    "computedHash": "x",
                    "wellKnownDigest": "stale",
                },
            },
        });
        write_file(&self.project.join("skills-lock.json"), &lock.to_string());
    }

    fn env(&self) -> HashMap<String, String> {
        env_of(&[
            ("HOME", self.home.to_str().unwrap()),
            ("USERPROFILE", self.home.to_str().unwrap()),
        ])
    }

    fn install(&self, extra: &[&str]) -> CliResult {
        let mut args: Vec<&str> = vec!["install"];
        args.extend_from_slice(extra);
        run_cli(&args, Some(&self.project), Some(&self.env()), None, None)
    }

    fn lock_raw(&self) -> String {
        std::fs::read_to_string(self.project.join("skills-lock.json")).unwrap()
    }

    fn lock(&self) -> serde_json::Value {
        serde_json::from_str(&self.lock_raw()).unwrap()
    }

    fn installed(&self, name: &str) -> String {
        std::fs::read_to_string(
            self.project
                .join(format!(".agents{MAIN_SEPARATOR}skills"))
                .join(name)
                .join("SKILL.md"),
        )
        .unwrap_or_else(|e| panic!("installed {name}: {e}"))
    }
}

// --- upstream: records the well-known digest so `update` can track the skill -------

#[test]
fn install_records_the_well_known_digest_in_the_lock() {
    let fx = CliFx::new();
    fx.write_lock(&CliFx::file_url(&fx.alpha_repo));

    let result = fx.install(&[]);
    assert_eq!(result.exit_code, 0, "{}", out(&result));

    for (name, expected) in [
        ("alpha", ALPHA_SKILL_MD),
        ("beta", BETA_SKILL_MD),
        ("gamma", GAMMA_SKILL_MD),
    ] {
        assert_eq!(fx.installed(name), expected);
    }

    let gamma = fx.lock()["skills"]["gamma"].clone();
    assert_eq!(gamma["source"], "skills.example.com", "{gamma}");
    assert_eq!(gamma["sourceUrl"], fx.wk.base, "{gamma}");
    assert_eq!(gamma["sourceType"], "well-known", "{gamma}");
    let digest = gamma["wellKnownDigest"].as_str().expect("wellKnownDigest");
    assert!(digest.starts_with("sha256:"), "digest={digest}");
    assert_ne!(digest, "stale");
    assert!(
        is_hex64(digest.strip_prefix("sha256:").expect("sha256: prefix")),
        "digest={digest}"
    );
    assert_ne!(gamma["computedHash"], "x", "{gamma}");
    assert!(is_hex64(gamma["computedHash"].as_str().unwrap()), "{gamma}");
}

// --- upstream: restores a named nested skill even when its repository has a root skill

#[test]
fn restores_a_named_nested_skill_even_when_its_repository_has_a_root_skill() {
    let fx = CliFx::new();
    // Add the root skill to the alpha repo (upstream writes it after the fixture
    // clone source already exists) and recommit so the clone carries it.
    write_file(&fx.alpha_repo.join("SKILL.md"), ROOT_SKILL_MD);
    git(&fx.alpha_repo, &["add", "."]);
    git(&fx.alpha_repo, &["commit", "-q", "-m", "root skill"]);
    fx.write_lock(&CliFx::file_url(&fx.alpha_repo));

    let result = fx.install(&[]);
    assert_eq!(result.exit_code, 0, "{}", out(&result));

    assert_eq!(fx.installed("alpha"), ALPHA_SKILL_MD);
    assert!(
        std::fs::symlink_metadata(fx.project.join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}root-skill"
        )))
        .is_err(),
        "root skill must not be installed under its own name"
    );
}

// --- upstream: installs the sources that succeeded when another clone fails --------

#[test]
fn installs_the_sources_that_succeeded_when_another_clone_fails() {
    let fx = CliFx::new();
    let missing_alpha = fx.project.join("missing-alpha-repo");
    fx.write_lock(&CliFx::file_url(&missing_alpha));

    let result = fx.install(&[]);
    assert_eq!(result.exit_code, 1, "{}", out(&result));

    assert_eq!(fx.installed("beta"), BETA_SKILL_MD);
    assert_eq!(fx.installed("gamma"), GAMMA_SKILL_MD);
    assert!(std::fs::symlink_metadata(fx.project.join(format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    )))
    .is_err());
}

// --- upstream: verifies a well-known skill against the lock under --frozen-lockfile -

#[test]
fn frozen_lockfile_fails_when_the_well_known_digest_has_changed() {
    let fx = CliFx::new();
    fx.write_lock(&CliFx::file_url(&fx.alpha_repo));
    let before = fx.lock_raw();

    let result = fx.install(&["--frozen-lockfile"]);
    assert_eq!(result.exit_code, 1, "{}", out(&result));
    assert!(
        out(&result).contains("gamma has changed"),
        "{}",
        out(&result)
    );
    assert_eq!(fx.lock_raw(), before);
}
