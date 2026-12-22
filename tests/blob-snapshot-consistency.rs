//!
//! upstream mocks `fetch` by URL prefix (GitHub trees, raw SKILL.md, skills.sh
//! download by slug), `cloneRepo` (fixture dirs), prompts, audit and
//! agent detection; the installer/locks/discovery/blob/update
//! code stays real. Rust equivalent: one localhost server routes by path
//! and serves the same canned payloads (blob SHAs come from
//! `git hash-object`, like upstream), the CLI runs as a subprocess with
//! `SKILLS_GITHUB_API_URL`/`SKILLS_DOWNLOAD_URL`/`SKILLS_RAW_URL` pointing
//! at it, `cloneRepo` is a fake `git` whose `clone` copies the upstream fixture,
//! and fake `gh` fails on PATH. Direct `try_blob_install` cases use the
//! current stub signature (`subpath`/`skill_filter` only): the upstream
//! `selectSkills`/`exclude` selection happens in the CLI cases, exactly
//! where upstream also exercises it through `runAdd`.

mod common;
use common::*;
use skills::sources::blob::{SkillSnapshotFile, TryBlobInstallOptions};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf, MAIN_SEPARATOR};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

const SKILL_MD: &str =
    "---\nname: snapshot-test\ndescription: Snapshot consistency fixture\n---\n# Current\n";
const OLD_SKILL_MD: &str =
    "---\nname: snapshot-test\ndescription: Snapshot consistency fixture\n---\n# Older\n";
const PREFIX: &str = "skills/snapshot-test/";
const SOURCE: &str = "vercel-labs/snapshot-test";
const REFERENCE: &str = "# Current reference\n";

#[derive(Debug, Clone)]
struct Recorded {
    path: String,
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
                    let req = Recorded { path };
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

    fn paths(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|r| r.path.clone())
            .collect()
    }

    fn downloads(&self) -> Vec<String> {
        self.paths()
            .into_iter()
            .filter_map(|p| {
                let bare = p.split('?').next().unwrap_or(&p).to_string();
                bare.split("/api/download/")
                    .nth(1)
                    .map(|rest| rest.rsplit('/').next().unwrap_or(rest).to_string())
            })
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

fn api_env(base: &str) -> Vec<(&str, Option<String>)> {
    vec![
        ("SKILLS_GITHUB_API_URL", Some(base.to_string())),
        ("SKILLS_DOWNLOAD_URL", Some(base.to_string())),
        ("SKILLS_RAW_URL", Some(base.to_string())),
        ("SKILLS_GITHUB_RAW_URL", Some(base.to_string())),
        ("GITHUB_TOKEN", None),
        ("GH_TOKEN", None),
        ("GH_HOST", None),
    ]
}

fn git_blob_sha(contents: &str) -> String {
    let mut child = Command::new("git")
        .args(["hash-object", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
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

fn blob(path: &str, contents: &str) -> serde_json::Value {
    serde_json::json!({ "path": path, "type": "blob", "sha": git_blob_sha(contents) })
}

fn blob_mode(path: &str, contents: &str, mode: &str) -> serde_json::Value {
    let mut value = blob(path, contents);
    value["mode"] = serde_json::Value::String(mode.to_string());
    value
}

fn pair_files(files: &[(String, String)]) -> Vec<SkillSnapshotFile> {
    files
        .iter()
        .map(|(p, c)| SkillSnapshotFile {
            path: p.clone(),
            contents: c.clone(),
        })
        .collect()
}

/// Direct-case server (upstream `mockSnapshot`): trees by body, raw SKILL.md for
/// any `.../<path>` suffix in `raw`, downloads keyed by slug.
fn snapshot_server(
    tree_body: serde_json::Value,
    raw: HashMap<String, String>,
    download_files: Vec<(String, String)>,
) -> Server {
    let download_body = serde_json::json!({ "files": pair_files(&download_files).iter().map(|f| serde_json::json!({ "path": f.path, "contents": f.contents })).collect::<Vec<_>>(), "hash": "snapshot-content-hash" });
    Server::start(move |req| {
        let bare = req.path.split('?').next().unwrap_or(&req.path);
        if bare.contains("/git/trees/") {
            Resp::json(200, tree_body.clone())
        } else if bare.contains("/commits") {
            Resp::json(200, serde_json::json!([]))
        } else if bare.contains("/api/download/") {
            Resp::json(200, download_body.clone())
        } else if let Some((_, contents)) = raw
            .iter()
            .find(|(suffix, _)| bare.ends_with(suffix.as_str()))
        {
            Resp::text(200, contents)
        } else {
            Resp::text(404, "not found")
        }
    })
}

fn try_install() -> Option<skills::sources::blob::BlobInstallResult> {
    skills::sources::blob::try_blob_install(SOURCE, &TryBlobInstallOptions::default())
        .expect("try blob install")
}

#[test]
fn rejects_stale_supporting_content_when_skill_md_is_unchanged() {
    let server = snapshot_server(
        serde_json::json!({
            "sha": "a".repeat(40),
            "tree": [blob(&format!("{PREFIX}SKILL.md"), SKILL_MD), blob(&format!("{PREFIX}reference.md"), REFERENCE)],
        }),
        HashMap::from([(format!("{PREFIX}SKILL.md"), SKILL_MD.to_string())]),
        vec![
            ("SKILL.md".to_string(), SKILL_MD.to_string()),
            (
                "reference.md".to_string(),
                "# Older reference\n".to_string(),
            ),
        ],
    );
    let _guard = env_guard(&api_env(&server.base));
    skills::sources::blob::reset_repo_tree_auth_state();

    assert_eq!(try_install(), None);
}

#[test]
fn rejects_files_retained_by_a_snapshot_after_deletion_upstream() {
    let server = snapshot_server(
        serde_json::json!({
            "sha": "a".repeat(40),
            "tree": [blob(&format!("{PREFIX}SKILL.md"), SKILL_MD)],
        }),
        HashMap::from([(format!("{PREFIX}SKILL.md"), SKILL_MD.to_string())]),
        vec![
            ("SKILL.md".to_string(), SKILL_MD.to_string()),
            (
                "removed-reference.md".to_string(),
                "# Deleted upstream\n".to_string(),
            ),
        ],
    );
    let _guard = env_guard(&api_env(&server.base));
    skills::sources::blob::reset_repo_tree_auth_state();

    assert_eq!(try_install(), None);
}

#[test]
fn accepts_matching_utf8_and_empty_supporting_files() {
    let unicode = "中文说明 🧩\n";
    let server = snapshot_server(
        serde_json::json!({
            "sha": "a".repeat(40),
            "tree": [
                blob(&format!("{PREFIX}SKILL.md"), SKILL_MD),
                blob(&format!("{PREFIX}reference.md"), unicode),
                blob(&format!("{PREFIX}empty.txt"), ""),
            ],
        }),
        HashMap::from([(format!("{PREFIX}SKILL.md"), SKILL_MD.to_string())]),
        vec![
            ("SKILL.md".to_string(), SKILL_MD.to_string()),
            ("reference.md".to_string(), unicode.to_string()),
            ("empty.txt".to_string(), String::new()),
        ],
    );
    let _guard = env_guard(&api_env(&server.base));
    skills::sources::blob::reset_repo_tree_auth_state();

    let result = try_install().expect("matching snapshot");
    assert_eq!(result.skills.len(), 1);
    assert_eq!(result.skills[0].files.len(), 3);
    assert_eq!(
        result.skills[0].files,
        pair_files(&[
            ("SKILL.md".to_string(), SKILL_MD.to_string()),
            ("reference.md".to_string(), unicode.to_string()),
            ("empty.txt".to_string(), String::new()),
        ])
    );
}

#[test]
fn marks_files_with_git_mode_100755_as_executable() {
    let server = snapshot_server(
        serde_json::json!({
            "sha": "a".repeat(40),
            "tree": [
                blob(&format!("{PREFIX}SKILL.md"), SKILL_MD),
                blob_mode(&format!("{PREFIX}scripts/run.sh"), "#!/bin/sh\n", "100755"),
                blob_mode(&format!("{PREFIX}reference.md"), REFERENCE, "100644"),
                blob_mode("other/run.sh", "#!/bin/sh\n", "100755"),
            ],
        }),
        HashMap::from([(format!("{PREFIX}SKILL.md"), SKILL_MD.to_string())]),
        vec![
            ("SKILL.md".to_string(), SKILL_MD.to_string()),
            ("scripts/run.sh".to_string(), "#!/bin/sh\n".to_string()),
            ("reference.md".to_string(), REFERENCE.to_string()),
        ],
    );
    let _guard = env_guard(&api_env(&server.base));
    skills::sources::blob::reset_repo_tree_auth_state();

    let result = try_install().expect("matching snapshot");
    assert_eq!(
        result.skills[0].executables,
        HashSet::from(["scripts/run.sh".to_string()])
    );
}

#[test]
fn rejects_a_stale_root_skill_md() {
    let server = snapshot_server(
        serde_json::json!({
            "sha": "a".repeat(40),
            "tree": [blob("SKILL.md", SKILL_MD), blob("package.json", "{}")],
        }),
        HashMap::from([("SKILL.md".to_string(), SKILL_MD.to_string())]),
        vec![
            ("SKILL.md".to_string(), OLD_SKILL_MD.to_string()),
            ("package.json".to_string(), "{}".to_string()),
        ],
    );
    let _guard = env_guard(&api_env(&server.base));
    skills::sources::blob::reset_repo_tree_auth_state();

    assert_eq!(try_install(), None);
}

#[test]
fn root_skill_validates_only_the_installed_skill_md() {
    let server = snapshot_server(
        serde_json::json!({
            "sha": "a".repeat(40),
            "tree": [blob("SKILL.md", SKILL_MD), blob("package.json", "{\"version\":\"new\"}")],
        }),
        HashMap::from([("SKILL.md".to_string(), SKILL_MD.to_string())]),
        vec![
            ("SKILL.md".to_string(), SKILL_MD.to_string()),
            (
                "package.json".to_string(),
                "{\"version\":\"old\"}".to_string(),
            ),
            (
                "removed-source.txt".to_string(),
                "unrelated old source".to_string(),
            ),
        ],
    );
    let _guard = env_guard(&api_env(&server.base));
    skills::sources::blob::reset_repo_tree_auth_state();

    let result = try_install().expect("root skill result");
    assert_eq!(
        result.skills[0].files,
        [SkillSnapshotFile {
            path: "SKILL.md".to_string(),
            contents: SKILL_MD.to_string()
        }]
    );
}

#[test]
fn root_snapshot_without_skill_md_falls_back() {
    let server = snapshot_server(
        serde_json::json!({
            "sha": "a".repeat(40),
            "tree": [blob("SKILL.md", SKILL_MD)],
        }),
        HashMap::from([("SKILL.md".to_string(), SKILL_MD.to_string())]),
        vec![("README.md".to_string(), "# README".to_string())],
    );
    let _guard = env_guard(&api_env(&server.base));
    skills::sources::blob::reset_repo_tree_auth_state();

    assert_eq!(try_install(), None);
}

#[test]
fn excluded_files_the_clone_installer_omits_are_not_required() {
    let server = snapshot_server(
        serde_json::json!({
            "sha": "a".repeat(40),
            "tree": [
                blob(&format!("{PREFIX}SKILL.md"), SKILL_MD),
                blob(&format!("{PREFIX}metadata.json"), "{}"),
                blob(&format!("{PREFIX}__pycache__/cache.pyc"), "excluded"),
            ],
        }),
        HashMap::from([(format!("{PREFIX}SKILL.md"), SKILL_MD.to_string())]),
        vec![("SKILL.md".to_string(), SKILL_MD.to_string())],
    );
    let _guard = env_guard(&api_env(&server.base));
    skills::sources::blob::reset_repo_tree_auth_state();

    let result = try_install().expect("snapshot result");
    assert_eq!(result.skills.len(), 1);
    assert_eq!(
        result.skills[0].files,
        [SkillSnapshotFile {
            path: "SKILL.md".to_string(),
            contents: SKILL_MD.to_string()
        }]
    );
}

// ---------------------------------------------------------------- CLI cases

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

#[cfg(unix)]
fn fake_bin(root: &Path) -> (PathBuf, PathBuf) {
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
    std::fs::write(&git, script).unwrap();
    std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
    (git_log, gh_log)
}

#[cfg(unix)]
fn collection_env(
    root: &Path,
    server_base: &str,
    fixture: &Path,
    extra: &[(&str, &str)],
) -> HashMap<String, String> {
    let orig_path = std::env::var("PATH").unwrap_or_default();
    let path = format!("{}:{orig_path}", root.join("bin").display());
    let git_log = root.join("git-fake.log");
    let gh_log = root.join("gh-fake.log");
    let git_log_s = git_log.to_str().unwrap();
    let gh_log_s = gh_log.to_str().unwrap();
    let mut pairs: Vec<(&str, &str)> = vec![
        ("SKILLS_GITHUB_API_URL", server_base),
        ("SKILLS_DOWNLOAD_URL", server_base),
        ("SKILLS_RAW_URL", server_base),
        ("SKILLS_GITHUB_RAW_URL", server_base),
        ("PATH", &path),
        ("FAKE_GIT_LOG", git_log_s),
        ("GH_FAKE_LOG", gh_log_s),
        ("FAKE_GIT_FIXTURE", fixture.to_str().unwrap()),
        ("GITHUB_TOKEN", ""),
        ("GH_TOKEN", ""),
    ];
    pairs.extend_from_slice(extra);
    env_of(&pairs)
}

fn clone_lines(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .map(|s| {
            s.lines()
                .filter(|line| line.split_whitespace().any(|t| t == "clone"))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

const COLLECTION_SLUGS: [&str; 5] = ["alpha", "beta", "gamma", "corea", "coreapi"];

fn collection_md(slug: &str) -> String {
    let name = if slug == "coreapi" {
        "'core[api]'"
    } else {
        slug
    };
    SKILL_MD.replace("name: snapshot-test", &format!("name: {name}"))
}

fn collection_reference(slug: &str) -> String {
    format!("# Snapshot reference for {slug}\n")
}

/// upstream `mockCollection`: trees for all five slugs, raw SKILL.md per slug
/// (with the coreapi literal-metadata variants), downloads per slug with
/// one slug optionally unavailable (404).
fn collection_server(
    unavailable: Option<&'static str>,
    literal_metadata: Option<&'static str>,
) -> Server {
    let tree_entries: Vec<serde_json::Value> = COLLECTION_SLUGS
        .iter()
        .flat_map(|slug| {
            [
                blob(&format!("skills/{slug}/SKILL.md"), &collection_md(slug)),
                blob(
                    &format!("skills/{slug}/reference.md"),
                    &collection_reference(slug),
                ),
            ]
        })
        .collect();
    let tree_body = serde_json::json!({
        "sha": "a".repeat(40), "tree": tree_entries,
        "private": false, "full_name": SOURCE,
    });
    Server::start(move |req| {
        let bare = req.path.split('?').next().unwrap_or(&req.path);
        if bare.contains("/git/trees/") {
            Resp::json(200, tree_body.clone())
        } else if bare.contains("/commits") {
            Resp::json(200, serde_json::json!([]))
        } else if bare.starts_with("/repos/") {
            Resp::json(
                200,
                serde_json::json!({ "private": false, "full_name": SOURCE }),
            )
        } else if let Some(slug) = bare.split("/api/download/").nth(1) {
            let slug = slug.rsplit('/').next().unwrap_or(slug);
            if unavailable.is_some_and(|u| u == slug) {
                Resp::text(404, "")
            } else if COLLECTION_SLUGS.contains(&slug) {
                Resp::json(
                    200,
                    serde_json::json!({
                        "hash": "snapshot-content-hash",
                        "files": [
                            { "path": "SKILL.md", "contents": collection_md(slug) },
                            { "path": "reference.md", "contents": collection_reference(slug) },
                        ],
                    }),
                )
            } else {
                Resp::text(404, "")
            }
        } else if let Some(slug) = COLLECTION_SLUGS
            .iter()
            .find(|slug| bare.ends_with(&format!("/skills/{slug}/SKILL.md")))
        {
            if *slug == "coreapi" {
                match literal_metadata {
                    Some("missing") => Resp::text(503, ""),
                    Some("stale") => Resp::text(200, SKILL_MD),
                    _ => Resp::text(200, &collection_md(slug)),
                }
            } else {
                Resp::text(200, &collection_md(slug))
            }
        } else {
            Resp::text(404, "not found")
        }
    })
}

/// upstream clone fixture: alpha (with `# Clone reference`) plus the corea /
/// `core[api]` SKILL.md files the metadata cases add.
fn clone_fixture(root: &Path) -> PathBuf {
    let fixture = root.join("clone");
    write_file(
        &fixture.join("skills").join("alpha").join("SKILL.md"),
        &SKILL_MD.replace("name: snapshot-test", "name: alpha"),
    );
    write_file(
        &fixture.join("skills").join("alpha").join("reference.md"),
        "# Clone reference\n",
    );
    write_file(
        &fixture.join("skills").join("corea").join("SKILL.md"),
        &SKILL_MD.replace("name: snapshot-test", "name: 'corea'"),
    );
    write_file(
        &fixture.join("skills").join("core[api]").join("SKILL.md"),
        &SKILL_MD.replace("name: snapshot-test", "name: 'core[api]'"),
    );
    fixture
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
fn downloads_the_selected_snapshots_for_source_skill_and_exclude() {
    let rows: [(&str, Option<&str>, &str, &[&str]); 5] = [
        ("vercel-labs/snapshot-test@alpha", None, "beta", &["alpha"]),
        (
            "vercel-labs/snapshot-test",
            Some("alpha"),
            "beta",
            &["alpha"],
        ),
        ("vercel-labs/snapshot-test@a*", None, "beta", &["alpha"]),
        (
            "vercel-labs/snapshot-test@corea",
            None,
            "core[api]",
            &["corea"],
        ),
        (
            "vercel-labs/snapshot-test",
            None,
            "{beta,core*}",
            &["alpha", "gamma"],
        ),
    ];
    for (source, skill, exclude, installed) in rows {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("project");
        std::fs::create_dir_all(&project).unwrap();
        let fixture = clone_fixture(root.path());
        let (git_log, _gh_log) = fake_bin(root.path());
        let server = collection_server(Some("beta"), None);
        let env = collection_env(root.path(), &server.base, &fixture, &[]);
        let mut args: Vec<String> = vec![
            "add".into(),
            source.into(),
            "-y".into(),
            "-a".into(),
            "universal".into(),
            "--copy".into(),
        ];
        if let Some(skill) = skill {
            args.push("--skill".into());
            args.push(skill.into());
        }
        args.push("--exclude".into());
        args.push(exclude.into());
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();

        let result = run_cli(&arg_refs, Some(&project), Some(&env), None, None);

        assert_eq!(
            result.exit_code, 0,
            "source={source} skill={skill:?} exclude={exclude} stdout={} stderr={}",
            result.stdout, result.stderr
        );
        let mut downloads = server.downloads();
        downloads.sort();
        assert_eq!(
            downloads, installed,
            "source={source} skill={skill:?} exclude={exclude}"
        );
        for slug in installed {
            let content = std::fs::read_to_string(
                project
                    .join(".agents")
                    .join("skills")
                    .join(slug)
                    .join("reference.md"),
            )
            .unwrap_or_else(|e| panic!("{slug} reference installed: {e}"));
            assert_eq!(content, format!("# Snapshot reference for {slug}\n"));
        }
        assert!(
            !project.join(".agents").join("skills").join("beta").exists(),
            "beta must not install for exclude={exclude}"
        );
        if exclude != "{beta,core*}" {
            assert!(
                !project
                    .join(".agents")
                    .join("skills")
                    .join("gamma")
                    .exists(),
                "gamma must not install for source={source}"
            );
        }
        assert_eq!(
            clone_lines(&git_log).len(),
            0,
            "git log: {:?}",
            clone_lines(&git_log)
        );
    }
}

#[cfg(unix)]
#[test]
fn clone_is_used_when_coreapi_metadata_could_change_a_literal_exclusion() {
    for mode in ["missing", "stale"] {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("project");
        std::fs::create_dir_all(&project).unwrap();
        let fixture = clone_fixture(root.path());
        let (_git_log, _gh_log) = fake_bin(root.path());
        let server = collection_server(None, Some(mode));
        let env = collection_env(root.path(), &server.base, &fixture, &[]);

        let result = run_cli(
            &[
                "add",
                SOURCE,
                "--skill",
                "alpha",
                "--skill",
                "corea",
                "--exclude",
                "core[api]",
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
            "mode={mode} stdout={} stderr={}",
            result.stdout, result.stderr
        );
        assert_eq!(server.downloads(), Vec::<String>::new(), "mode={mode}");
        let content = std::fs::read_to_string(
            project
                .join(".agents")
                .join("skills")
                .join("corea")
                .join("SKILL.md"),
        )
        .expect("corea installed from clone");
        assert!(
            content.contains("name: 'corea'"),
            "mode={mode} content: {content}"
        );
    }
}

#[cfg(unix)]
#[test]
fn clones_when_the_selected_snapshot_is_unavailable() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let fixture = clone_fixture(root.path());
    let (git_log, _gh_log) = fake_bin(root.path());
    let server = collection_server(Some("alpha"), None);
    let env = collection_env(root.path(), &server.base, &fixture, &[]);

    let result = run_cli(
        &[
            "add",
            &format!("{SOURCE}@alpha"),
            "--exclude",
            "beta",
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
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert_eq!(server.downloads(), ["alpha"]);
    assert_eq!(
        clone_lines(&git_log).len(),
        1,
        "git log: {:?}",
        clone_lines(&git_log)
    );
    let content = std::fs::read_to_string(
        project
            .join(".agents")
            .join("skills")
            .join("alpha")
            .join("reference.md"),
    )
    .unwrap();
    assert_eq!(content, "# Clone reference\n");
}

#[cfg(unix)]
#[test]
fn reports_the_result_for_a_selector_without_downloading_snapshots() {
    let rows: [(&str, i32, &str); 2] = [
        ("alpha", 0, "Excluded by --exclude"),
        ("absent", 1, "No matching skill found in source"),
    ];
    for (selector, status, reason) in rows {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("project");
        std::fs::create_dir_all(&project).unwrap();
        let fixture = clone_fixture(root.path());
        let (git_log, _gh_log) = fake_bin(root.path());
        let server = collection_server(None, None);
        let env = collection_env(root.path(), &server.base, &fixture, &[]);
        let source = format!("{SOURCE}@{selector}");

        let result = run_cli(
            &[
                "add",
                &source,
                "--exclude",
                selector,
                "--json",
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
            result.exit_code, status,
            "selector={selector} stdout={} stderr={}",
            result.stdout, result.stderr
        );
        let entries = parse_json_entries(&result.stdout);
        assert_eq!(
            entries,
            serde_json::json!([{ "name": selector, "status": "skipped", "reason": reason }])
        );
        assert_eq!(
            server.downloads(),
            Vec::<String>::new(),
            "selector={selector}"
        );
        assert_eq!(
            clone_lines(&git_log).len(),
            status as usize,
            "selector={selector} git log: {:?}",
            clone_lines(&git_log)
        );
    }
}

#[cfg(unix)]
#[test]
fn global_add_and_update_with_a_lagging_snapshot_installs_clone_bytes() {
    let root = tempfile::tempdir().unwrap();
    let fixture = root.path().join("cloned-repo");
    let test_home = root.path().join("home");
    let base = root.path().join("base");
    write_file(&fixture.join(PREFIX).join("SKILL.md"), SKILL_MD);
    write_file(&fixture.join(PREFIX).join("reference.md"), REFERENCE);
    std::fs::create_dir_all(&test_home).unwrap();
    std::fs::create_dir_all(&base).unwrap();
    let run_git = |args: &[&str], dir: &Path| {
        let out = Command::new("git")
            .args(["-C", dir.to_str().unwrap()])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    };
    let out = Command::new("git")
        .args(["init", "--quiet", fixture.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(out.status.success(), "git init failed");
    run_git(&["add", "."], &fixture);
    run_git(
        &[
            "-c",
            "user.name=Test Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "--quiet",
            "-m",
            "Current skill fixture",
        ],
        &fixture,
    );
    let root_hash = run_git(&["rev-parse", "HEAD^{tree}"], &fixture);
    let folder_hash = run_git(&["rev-parse", "HEAD:skills/snapshot-test"], &fixture);

    let (git_log, _gh_log) = fake_bin(root.path());
    let tree_body = serde_json::json!({
        "sha": root_hash.clone(),
        "tree": [
            { "path": "skills/snapshot-test", "type": "tree", "sha": folder_hash.clone() },
            blob(&format!("{PREFIX}SKILL.md"), SKILL_MD),
            blob(&format!("{PREFIX}reference.md"), REFERENCE),
        ],
    });
    let server = Server::start(move |req| {
        let bare = req.path.split('?').next().unwrap_or(&req.path);
        if bare.contains("/git/trees/") {
            Resp::json(200, tree_body.clone())
        } else if bare.contains("/commits") {
            Resp::json(200, serde_json::json!([]))
        } else if bare.starts_with("/repos/") {
            Resp::json(
                200,
                serde_json::json!({ "private": false, "full_name": SOURCE }),
            )
        } else if bare.contains("/api/download/") {
            Resp::json(
                200,
                serde_json::json!({
                    "hash": "snapshot-content-hash",
                    "files": [
                        { "path": "SKILL.md", "contents": OLD_SKILL_MD },
                        { "path": "reference.md", "contents": "# Older reference\n" },
                    ],
                }),
            )
        } else if bare.ends_with(&format!("/{PREFIX}SKILL.md")) {
            Resp::text(200, SKILL_MD)
        } else {
            Resp::text(404, "not found")
        }
    });
    let home_str = test_home.to_str().unwrap().to_string();
    let env = collection_env(
        root.path(),
        &server.base,
        &fixture,
        &[
            ("HOME", &home_str),
            ("USERPROFILE", &home_str),
            // upstream stubs XDG_STATE_HOME='' so the global lock is ~/.agents/...
            ("XDG_STATE_HOME", ""),
        ],
    );

    let added = run_cli(
        &["add", SOURCE, "--global", "-y", "-a", "universal"],
        Some(&base),
        Some(&env),
        None,
        None,
    );
    assert_eq!(
        added.exit_code, 0,
        "stdout={} stderr={}",
        added.stdout, added.stderr
    );

    let lock: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(test_home.join(".agents").join(".skill-lock.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        lock["skills"]["snapshot-test"]["skillFolderHash"].as_str(),
        Some(folder_hash.as_str())
    );
    let expected_skill_path = format!("{PREFIX}SKILL.md");
    assert_eq!(
        lock["skills"]["snapshot-test"]["skillPath"].as_str(),
        Some(expected_skill_path.as_str())
    );

    let updated = run_cli(
        &["update", "--global", "--yes"],
        Some(&base),
        Some(&env),
        None,
        None,
    );
    assert_eq!(
        updated.exit_code, 0,
        "stdout={} stderr={}",
        updated.stdout, updated.stderr
    );
    assert!(
        updated.stdout.contains("All global skills are up to date"),
        "stdout={}",
        updated.stdout
    );

    let installed = test_home
        .join(".agents")
        .join("skills")
        .join("snapshot-test");
    assert_eq!(
        std::fs::read_to_string(installed.join("SKILL.md")).unwrap(),
        SKILL_MD
    );
    assert_eq!(
        std::fs::read_to_string(installed.join("reference.md")).unwrap(),
        REFERENCE
    );
    assert_eq!(
        clone_lines(&git_log).len(),
        1,
        "git log: {:?}",
        clone_lines(&git_log)
    );
}
