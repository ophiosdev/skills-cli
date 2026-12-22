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
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf, MAIN_SEPARATOR};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, Clone)]
struct Recorded {
    path: String,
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
    fn text(status: u16, body: &str) -> Self {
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
                    let req = Recorded { path };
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

    fn paths(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|r| r.path.clone())
            .collect()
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

fn git_blob_sha(contents: &str) -> String {
    let mut child = Command::new("git")
        .args(["hash-object", "--stdin"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("git hash-object");
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(contents.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "git hash-object failed");
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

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
    PathBuf::from(format!(
        "{MAIN_SEPARATOR}usr{MAIN_SEPARATOR}bin{MAIN_SEPARATOR}git"
    ))
}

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
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let fixture = clone_fixture(root.path());
    let (git_log, gh_log) = fake_bin(root.path(), &fixture);
    let server = fallback_server(Resp::not_found());
    let env = cli_env(
        &server.base,
        &root.path().join("bin"),
        &git_log,
        &gh_log,
        &fixture,
        &[],
    );

    let result = run_cli(
        &["add", "remotion-dev/skills", "-y", "-a", "codex", "--copy"],
        Some(&project),
        Some(&env),
        None,
        None,
    );

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    let combined = format!("{}{}", result.stdout, result.stderr);
    assert!(
        !combined.contains("Falling back to clone"),
        "output={combined}"
    );
    assert!(combined.contains("Cloning repository"), "output={combined}");
    assert!(combined.contains("Repository cloned"), "output={combined}");
    assert!(!combined.contains("rate limit"), "output={combined}");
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
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("project");
        std::fs::create_dir_all(&project).unwrap();
        let fixture = clone_fixture(root.path());
        let (git_log, gh_log) = fake_bin(root.path(), &fixture);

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

        let result = run_cli(
            &[
                "add",
                "remotion-dev/skills@fallback-*",
                "-y",
                "-a",
                "universal",
                "--copy",
            ],
            Some(&project),
            Some(&env),
            None,
            None,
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
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let fixture = clone_fixture(root.path());
    let (git_log, gh_log) = fake_bin(root.path(), &fixture);
    let server = fallback_server(Resp::rate_limited());
    let env = cli_env(
        &server.base,
        &root.path().join("bin"),
        &git_log,
        &gh_log,
        &fixture,
        &[],
    );

    let result = run_cli(
        &["add", "remotion-dev/skills", "-y", "-a", "codex", "--copy"],
        Some(&project),
        Some(&env),
        None,
        None,
    );

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    let combined = format!("{}{}", result.stdout, result.stderr);
    assert!(
        combined.contains("GitHub API rate limit reached, falling back to git clone (slower)"),
        "output={combined}"
    );
    assert!(
        combined.contains("Tip: run `gh auth login` or set GITHUB_TOKEN to use the fast path."),
        "output={combined}"
    );
    assert!(combined.contains("Cloning repository"), "output={combined}");
    assert!(combined.contains("Repository cloned"), "output={combined}");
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
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let fixture = clone_fixture(root.path());
    let (git_log, gh_log) = fake_bin(root.path(), &fixture);
    let server = fallback_server(Resp::rate_limited());
    let env = cli_env(
        &server.base,
        &root.path().join("bin"),
        &git_log,
        &gh_log,
        &fixture,
        &[("GITHUB_TOKEN", "ghp_test")],
    );

    let result = run_cli(
        &[
            "add",
            "remotion-dev/skills",
            "-y",
            "-a",
            "codex",
            "--copy",
            "--quiet",
        ],
        Some(&project),
        Some(&env),
        None,
        None,
    );

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(
        result.stderr.contains("GitHub API rate limit reached"),
        "stderr={}",
        result.stderr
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
fn skips_the_auth_tip_when_a_github_token_is_already_set() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let fixture = clone_fixture(root.path());
    let (git_log, gh_log) = fake_bin(root.path(), &fixture);
    let server = fallback_server(Resp::rate_limited());
    let env = cli_env(
        &server.base,
        &root.path().join("bin"),
        &git_log,
        &gh_log,
        &fixture,
        &[("GITHUB_TOKEN", "ghp_test")],
    );

    let result = run_cli(
        &["add", "remotion-dev/skills", "-y", "-a", "codex", "--copy"],
        Some(&project),
        Some(&env),
        None,
        None,
    );

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    let combined = format!("{}{}", result.stdout, result.stderr);
    assert!(combined.contains("rate limit"), "output={combined}");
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
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let fixture = clone_fixture(root.path());
    let (git_log, gh_log) = fake_bin(root.path(), &fixture);
    let server = fallback_server(Resp::not_found());
    let env = cli_env(
        &server.base,
        &root.path().join("bin"),
        &git_log,
        &gh_log,
        &fixture,
        &[],
    );

    let result = run_cli(
        &["add", "remotion-dev/skills", "-y", "-a", "codex", "--copy"],
        Some(&project),
        Some(&env),
        None,
        None,
    );

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    let combined = format!("{}{}", result.stdout, result.stderr);
    assert!(!combined.contains("rate limit"), "output={combined}");
    assert!(!combined.contains("GITHUB_TOKEN"), "output={combined}");
    assert!(combined.contains("Cloning repository"), "output={combined}");
    assert_eq!(
        clone_lines(&git_log).len(),
        1,
        "git log: {:?}",
        log_lines(&git_log)
    );
}

fn parse_json_entries(stdout: &str) -> serde_json::Value {
    let trimmed = stdout.trim();
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) {
        return value;
    }
    let start = stdout.find('[').expect("json array in stdout");
    let end = stdout.rfind(']').expect("json array in stdout");
    serde_json::from_str(&stdout[start..=end]).expect("parse json entries")
}

#[cfg(unix)]
#[test]
fn json_records_the_fallback_on_the_installed_entry() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let fixture = clone_fixture(root.path());
    let (git_log, gh_log) = fake_bin(root.path(), &fixture);
    let server = fallback_server(Resp::rate_limited());
    let env = cli_env(
        &server.base,
        &root.path().join("bin"),
        &git_log,
        &gh_log,
        &fixture,
        &[],
    );

    let result = run_cli(
        &[
            "add",
            "remotion-dev/skills",
            "-y",
            "-a",
            "codex",
            "--copy",
            "--json",
        ],
        Some(&project),
        Some(&env),
        None,
        None,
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
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let fixture = clone_fixture(root.path());
    let (git_log, gh_log) = fake_bin(root.path(), &fixture);
    let server = fallback_server(Resp::not_found());
    let env = cli_env(
        &server.base,
        &root.path().join("bin"),
        &git_log,
        &gh_log,
        &fixture,
        &[],
    );

    let result = run_cli(
        &[
            "add",
            "remotion-dev/skills",
            "-y",
            "-a",
            "codex",
            "--copy",
            "--json",
        ],
        Some(&project),
        Some(&env),
        None,
        None,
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
