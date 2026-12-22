//!
//! `discoverSkills` cases use real temp trees (as in upstream) via the Rust
//! `discover_skills` library function. `tryBlobInstall` cases use a
//! localhost TcpListener server routed by path, standing in for the upstream
//! fetch mock: GitHub trees API behind `SKILLS_GITHUB_API_URL`, raw file
//! fetches behind `SKILLS_RAW_URL`/`SKILLS_GITHUB_RAW_URL`, and the
//! skills.sh download API behind `SKILLS_DOWNLOAD_URL` (all pointing at
//! the same listener, suffix-routed).
//!
//! Gap: upstream `TryBlobInstallOptions` also carries `ref`, `getToken`,
//! `selectSkills`, `includeInternal`, and `onFallback`. The Rust
//! `TryBlobInstallOptions` struct has only `subpath` + `skill_filter`;
//! the upstream tests ported here pass no options, so they map to
//! `TryBlobInstallOptions::default()` unchanged. Git blob SHAs for the
//! tree fixture are computed with `git hash-object` (the upstream test's
//! `createHash('sha1')` equivalent), as in other blob test ports.

use skills::skills::discovery::{discover_skills, DiscoverSkillsOptions};
use skills::sources::blob::{
    find_skill_md_paths, reset_repo_tree_auth_state, try_blob_install, RepoTree, TreeEntry,
    TryBlobInstallOptions,
};
use skills::sources::skills_sh::parse_skills_sh_paths;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, MAIN_SEPARATOR};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

// ---------------------------------------------------------------------------
// Helpers mirroring the upstream test file
// ---------------------------------------------------------------------------

fn skill_md(name: &str) -> String {
    format!("---\nname: {name}\ndescription: {name} description\n---\n\n# {name}\n")
}

fn write_skill(dir: &Path, name: &str) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("SKILL.md"), skill_md(name)).unwrap();
}

fn write_config(dir: &Path, config: &str) {
    std::fs::write(dir.join("skills.sh.json"), config).unwrap();
}

fn make_tree(paths: &[&str]) -> RepoTree {
    RepoTree {
        sha: "root-sha".to_string(),
        branch: "main".to_string(),
        tree: paths
            .iter()
            .map(|path| TreeEntry {
                path: (*path).to_string(),
                ty: if path.contains('.') {
                    "blob".to_string()
                } else {
                    "tree".to_string()
                },
                sha: format!("sha-{path}"),
                ..TreeEntry::default()
            })
            .collect(),
    }
}

fn discovered_names(base: &Path) -> Vec<String> {
    discover_skills(base, None, &DiscoverSkillsOptions::default())
        .unwrap()
        .iter()
        .map(|s| s.name.clone())
        .collect()
}

// ---------------------------------------------------------------------------
// parseSkillsShPaths (3)
// ---------------------------------------------------------------------------

#[test]
fn parse_normalizes_valid_entries() {
    assert_eq!(
        parse_skills_sh_paths(r#"{"paths":["./tools/skills","./a/./b/","./tools/skills/"]}"#),
        ["tools/skills", "a/b"]
    );
}

#[test]
fn parse_rejects_non_dot_slash_escaping_and_root_entries() {
    assert_eq!(
        parse_skills_sh_paths(
            r#"{"paths":["tools/skills","/etc","../outside","./a/../../outside","./",".","./a\\..\\..",42]}"#
        ),
        Vec::<String>::new()
    );
}

#[test]
fn parse_returns_empty_for_invalid_json_or_missing_invalid_paths_field() {
    assert_eq!(parse_skills_sh_paths("{not json"), Vec::<String>::new());
    assert_eq!(
        parse_skills_sh_paths(r#"{"groupings":[]}"#),
        Vec::<String>::new()
    );
    assert_eq!(
        parse_skills_sh_paths(r#"{"paths":"./tools/skills"}"#),
        Vec::<String>::new()
    );
    assert_eq!(
        parse_skills_sh_paths(r#"["./tools/skills"]"#),
        Vec::<String>::new()
    );
}

// ---------------------------------------------------------------------------
// discoverSkills — skills.sh.json paths (7)
// ---------------------------------------------------------------------------

#[test]
fn discover_finds_skills_in_declared_paths_alongside_standard_locations() {
    let dir = tempfile::tempdir().unwrap();
    write_skill(
        &dir.path().join(format!("skills{MAIN_SEPARATOR}standard")),
        "standard",
    );
    write_skill(
        &dir.path()
            .join(format!("tools{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}opt-in")),
        "opt-in",
    );
    write_config(dir.path(), r#"{"paths":["./tools/skills"],"groupings":[]}"#);

    let mut names = discovered_names(dir.path());
    names.sort();
    assert_eq!(names, ["opt-in", "standard"]);
}

#[test]
fn discover_skips_skills_outside_standard_locations_without_the_config() {
    let dir = tempfile::tempdir().unwrap();
    write_skill(
        &dir.path().join(format!("skills{MAIN_SEPARATOR}standard")),
        "standard",
    );
    write_skill(
        &dir.path()
            .join(format!("tools{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}opt-in")),
        "opt-in",
    );

    assert_eq!(discovered_names(dir.path()), ["standard"]);
}

#[test]
fn discover_walks_declared_paths_with_container_depth() {
    let dir = tempfile::tempdir().unwrap();
    write_skill(
        &dir.path().join(format!(
            "tools{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}category{MAIN_SEPARATOR}nested"
        )),
        "nested",
    );
    write_skill(
        &dir.path().join(format!("skills{MAIN_SEPARATOR}standard")),
        "standard",
    );
    write_config(dir.path(), r#"{"paths":["./tools/skills"]}"#);

    let mut names = discovered_names(dir.path());
    names.sort();
    assert_eq!(names, ["nested", "standard"]);
}

#[test]
fn discover_deduplicates_skills_by_name_across_standard_and_declared_paths() {
    let dir = tempfile::tempdir().unwrap();
    write_skill(
        &dir.path().join(format!("skills{MAIN_SEPARATOR}shared")),
        "shared",
    );
    write_skill(
        &dir.path()
            .join(format!("tools{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}shared")),
        "shared",
    );
    write_config(dir.path(), r#"{"paths":["./tools/skills"]}"#);

    let skills = discover_skills(dir.path(), None, &DiscoverSkillsOptions::default()).unwrap();
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].name, "shared");
    assert_eq!(
        skills[0].path,
        dir.path()
            .join("skills")
            .join("shared")
            .to_string_lossy()
            .into_owned()
    );
}

#[test]
fn discover_does_not_treat_skill_md_directly_inside_a_declared_container_as_a_skill() {
    let dir = tempfile::tempdir().unwrap();
    write_skill(
        &dir.path().join(format!("skills{MAIN_SEPARATOR}standard")),
        "standard",
    );
    write_skill(
        &dir.path().join(format!("tools{MAIN_SEPARATOR}skills")),
        "container-root",
    );
    write_config(dir.path(), r#"{"paths":["./tools/skills"]}"#);

    assert_eq!(discovered_names(dir.path()), ["standard"]);
}

#[test]
fn discover_ignores_declared_paths_that_escape_the_repo() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    write_skill(
        &repo.join(format!("skills{MAIN_SEPARATOR}standard")),
        "standard",
    );
    write_skill(
        &dir.path().join(format!("outside{MAIN_SEPARATOR}escaped")),
        "escaped",
    );
    write_config(&repo, r#"{"paths":["./../outside","../outside"]}"#);

    assert_eq!(discovered_names(&repo), ["standard"]);
}

#[test]
fn discover_keeps_default_behavior_when_the_config_is_invalid() {
    let dir = tempfile::tempdir().unwrap();
    write_skill(
        &dir.path().join(format!("skills{MAIN_SEPARATOR}standard")),
        "standard",
    );
    write_skill(
        &dir.path()
            .join(format!("tools{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}opt-in")),
        "opt-in",
    );
    write_config(dir.path(), r#"{ "paths": ["#);

    assert_eq!(discovered_names(dir.path()), ["standard"]);
}

// ---------------------------------------------------------------------------
// findSkillMdPaths — extra containers (4)
// ---------------------------------------------------------------------------

#[test]
fn find_paths_ignores_skills_outside_priority_dirs_by_default() {
    let tree = make_tree(&[
        "skills/standard/SKILL.md",
        "tools/skills/opt-in/SKILL.md",
        "tools/skills/category/nested/SKILL.md",
    ]);
    assert_eq!(
        find_skill_md_paths(&tree, None, &[]),
        ["skills/standard/SKILL.md"]
    );
}

#[test]
fn find_paths_only_searches_children_of_extra_containers() {
    let tree = make_tree(&["skills/standard/SKILL.md", "tools/skills/SKILL.md"]);
    assert_eq!(
        find_skill_md_paths(&tree, None, &["tools/skills".to_string()]),
        ["skills/standard/SKILL.md"]
    );
}

#[test]
fn find_paths_keeps_builtin_prefix_behavior_when_an_extra_container_duplicates_it() {
    let tree = make_tree(&["skills/SKILL.md"]);
    assert_eq!(
        find_skill_md_paths(&tree, None, &["skills".to_string()]),
        ["skills/SKILL.md"]
    );
}

#[test]
fn find_paths_includes_skills_in_extra_containers_with_container_depth() {
    let tree = make_tree(&[
        "skills/standard/SKILL.md",
        "tools/skills/opt-in/SKILL.md",
        "tools/skills/category/nested/SKILL.md",
    ]);
    let mut found = find_skill_md_paths(&tree, None, &["tools/skills".to_string()]);
    found.sort();
    assert_eq!(
        found,
        [
            "skills/standard/SKILL.md",
            "tools/skills/category/nested/SKILL.md",
            "tools/skills/opt-in/SKILL.md",
        ]
    );
}

// ---------------------------------------------------------------------------
// tryBlobInstall — skills.sh.json paths (2): localhost server + env guard
// ---------------------------------------------------------------------------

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
    requests: Arc<Mutex<Vec<String>>>,
    shutdown: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Server {
    fn start<F: Fn(&str) -> Resp + Send + 'static>(handler: F) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind server");
        listener.set_nonblocking(true).expect("nonblocking");
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let requests: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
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
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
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
                    recorded
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(path.clone());
                    let resp = handler(&path);
                    let out = format!(
                        "HTTP/1.1 {} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        resp.status,
                        resp.body.len(),
                        resp.body
                    );
                    let _ = stream.write_all(out.as_bytes());
                    let _ = stream.flush();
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

    fn recorded(&self) -> Vec<String> {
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

fn blob_env(base: &str) -> Vec<(&str, Option<String>)> {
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

/// `git hash-object` — the upstream test's sha1(`blob <len>\0<contents>`).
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

fn tree_json(tree: &RepoTree) -> serde_json::Value {
    serde_json::json!({
        "sha": tree.sha,
        "branch": tree.branch,
        "truncated": false,
        "tree": tree.tree.iter().map(|e| serde_json::json!({
            "path": e.path, "type": e.ty, "sha": e.sha,
        })).collect::<Vec<_>>(),
    })
}

/// Parent directory name of a `.../<name>/SKILL.md` request path.
fn skill_name_from_path(path: &str) -> &str {
    let bare = path.split('?').next().unwrap_or(path);
    let segments: Vec<&str> = bare.split('/').filter(|s| !s.is_empty()).collect();
    if segments.len() >= 2 {
        segments[segments.len() - 2]
    } else {
        ""
    }
}

#[test]
fn try_blob_install_reads_skills_sh_json_from_the_tree_and_discovers_declared_paths() {
    let mut tree = make_tree(&[
        "skills.sh.json",
        "skills/standard/SKILL.md",
        "tools/skills/opt-in/SKILL.md",
    ]);
    // Snapshots must match the tree's Git blob SHAs to stay on the fast path.
    for entry in &mut tree.tree {
        if entry.path.ends_with("/SKILL.md") {
            let name = entry.path.rsplit('/').nth(1).unwrap().to_string();
            entry.sha = git_blob_sha(&skill_md(&name));
        }
    }
    let tree_body = tree_json(&tree);
    let server = Server::start(move |path| {
        let bare = path.split('?').next().unwrap_or(path);
        if bare.contains("/git/trees/") {
            Resp::json(200, tree_body.clone())
        } else if bare.contains("/commits") {
            Resp::json(200, serde_json::json!([]))
        } else if bare.ends_with("/skills.sh.json") {
            Resp::json(200, serde_json::json!({ "paths": ["./tools/skills"] }))
        } else if let Some(rest) = bare.split("/api/download/").nth(1) {
            let slug = rest.rsplit('/').next().unwrap_or(rest);
            Resp::json(
                200,
                serde_json::json!({
                    "hash": format!("hash-{slug}"),
                    "files": [{ "path": "SKILL.md", "contents": skill_md(slug) }],
                }),
            )
        } else if bare.ends_with("/SKILL.md") {
            Resp::text(200, &skill_md(skill_name_from_path(bare)))
        } else {
            Resp::text(404, "not found")
        }
    });
    let _guard = env_guard(&blob_env(&server.base));
    reset_repo_tree_auth_state();

    let result = try_blob_install("sveltejs/ai-tools", &TryBlobInstallOptions::default())
        .expect("try blob install")
        .expect("blob install result");
    let mut repo_paths: Vec<String> = result.skills.iter().map(|s| s.repo_path.clone()).collect();
    repo_paths.sort();
    let recorded = server.recorded();
    drop(_guard);
    drop(server);

    assert_eq!(
        repo_paths,
        ["skills/standard/SKILL.md", "tools/skills/opt-in/SKILL.md"]
    );
    assert!(
        recorded.iter().any(|p| p
            .split('?')
            .next()
            .unwrap_or(p)
            .ends_with("/skills.sh.json")),
        "expected a skills.sh.json fetch, recorded: {recorded:?}"
    );
    // Snapshot files carry the fetched SKILL.md contents for both skills.
    let mut by_path: Vec<(&str, &str)> = result
        .skills
        .iter()
        .map(|s| {
            (
                s.repo_path.as_str(),
                s.files
                    .iter()
                    .find(|f| f.path == "SKILL.md")
                    .unwrap()
                    .contents
                    .as_str(),
            )
        })
        .collect();
    by_path.sort();
    assert_eq!(
        by_path[0],
        ("skills/standard/SKILL.md", skill_md("standard").as_str())
    );
    assert_eq!(
        by_path[1],
        ("tools/skills/opt-in/SKILL.md", skill_md("opt-in").as_str())
    );
}

#[test]
fn try_blob_install_does_not_fetch_skills_sh_json_when_the_tree_does_not_contain_it() {
    let tree = make_tree(&["skills/standard/SKILL.md"]);
    let tree_body = tree_json(&tree);
    let server = Server::start(move |path| {
        let bare = path.split('?').next().unwrap_or(path);
        if bare.contains("/git/trees/") {
            Resp::json(200, tree_body.clone())
        } else if bare.contains("/commits") {
            Resp::json(200, serde_json::json!([]))
        } else if bare.split('/').any(|seg| seg == "api") && bare.contains("/api/download/") {
            Resp::json(
                200,
                serde_json::json!({
                    "hash": "hash",
                    "files": [{ "path": "SKILL.md", "contents": skill_md("standard") }],
                }),
            )
        } else if bare.ends_with("/SKILL.md") {
            Resp::text(200, &skill_md("standard"))
        } else {
            Resp::json(
                200,
                serde_json::json!({
                    "hash": "hash",
                    "files": [{ "path": "SKILL.md", "contents": skill_md("standard") }],
                }),
            )
        }
    });
    let _guard = env_guard(&blob_env(&server.base));
    reset_repo_tree_auth_state();

    // upstream only asserts the config is never fetched; the call itself must
    // not error (Result may be Some or None depending on snapshot checks).
    let _result = try_blob_install(
        "vercel-labs/agent-skills",
        &TryBlobInstallOptions::default(),
    )
    .expect("try blob install");
    let recorded = server.recorded();
    drop(_guard);
    drop(server);

    assert!(
        !recorded
            .iter()
            .any(|p| p.split('?').next().unwrap_or(p).ends_with("skills.sh.json")),
        "skills.sh.json must not be fetched, recorded: {recorded:?}"
    );
    assert!(
        recorded.iter().any(|p| p.contains("/git/trees/")),
        "expected a tree fetch, recorded: {recorded:?}"
    );
}
