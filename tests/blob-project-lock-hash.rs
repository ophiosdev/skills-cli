mod common;
use common::*;
use skills::lock::local::{compute_skill_file_hash, compute_skill_folder_hash, read_local_lock};
use skills::skills::pipeline::{
    fetch_source, install_from_source, project_placement, SourceRequest,
};
use skills::sources::parser::{parse_source, ParseSourceOptions};
use skills::types::{AgentType, InstallMode};
use std::collections::HashMap;
use std::path::{Path, PathBuf, MAIN_SEPARATOR};
use std::process::Command;
use std::sync::{Arc, Mutex};

// upstream mocks `cloneRepo` (returns the local repo dir), stubs global fetch for
// the GitHub trees/commits/raw/download endpoints, and calls runAdd /
// fetchSource+installFromSource / updateProjectSkills in-process.
// Rust seams: a local git repo fixture (committed; the "changed" edit is
// committed too, where upstream's mocked clone returned the working tree) cloned
// through a git insteadOf redirect, plus a TcpListener behind
// SKILLS_GITHUB_API_URL (trees/commits/repo-info, computed live from
// `git ls-tree HEAD`) and SKILLS_DOWNLOAD_URL (same listener, /api/download).
// Raw SKILL.md fetches are served on the same base under
// /<owner>/<repo>/<branch>/<path> (and SKILLS_RAW_URL is set to the same
// base): the blob path only stays a blob install if raw content is served
// locally. Update counts ({0,0,1} / {1,0,1}) map to the CLI update output
// "All project skills are up to date" / "Updated <name>" (see
// update-locked-path.rs precedent).
//
// Rows (upstream it.each): root add, root add --rename, root restore,
// nested add, nested restore.

const SKILL_MD: &str = "---\nname: example\ndescription: Example skill\n---\n# Example\n";
const GUIDE: &str = "# Guide\n";

static ENV_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy, PartialEq)]
enum Command2 {
    Add,
    Restore,
}

struct Row {
    label: &'static str,
    command: Command2,
    skill_path: &'static str,
    rename: Option<&'static str>,
}

struct Fixture {
    _root: tempfile::TempDir,
    repo: PathBuf,
    project: PathBuf,
    supporting_path: String,
    root_skill: bool,
}

fn make_fixture(skill_path: &str) -> Fixture {
    let root = tempfile::tempdir().expect("tempdir");
    let repo = root.path().join("repo");
    let project = root.path().join("project");
    std::fs::create_dir_all(&project).expect("mkdir project");
    let root_skill = skill_path == "SKILL.md";
    let supporting_path = if root_skill {
        "docs/guide.md".to_string()
    } else {
        "skills/example/references/guide.md".to_string()
    };
    write_file(&repo.join(skill_path), SKILL_MD);
    write_file(&repo.join(&supporting_path), GUIDE);
    // Keep Git checkouts byte-identical to the HTTP fixture contents.
    write_file(&repo.join(".gitattributes"), "*.md text eol=lf\n");
    git(&repo, &["init", "-q"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "fixture"]);
    Fixture {
        _root: root,
        repo,
        project,
        supporting_path,
        root_skill,
    }
}

struct ServerState {
    repo: PathBuf,
    skill_path: String,
    supporting_path: String,
    root_skill: bool,
}

fn git_output(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(repo)
        .output()
        .expect("run git (server)");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn tree_json(state: &ServerState) -> String {
    let tree_sha = git_output(&state.repo, &["rev-parse", "HEAD^{tree}"])
        .trim()
        .to_string();
    let listing = git_output(&state.repo, &["ls-tree", "-r", "HEAD"]);
    let entries: Vec<serde_json::Value> = listing
        .lines()
        .filter_map(|line| {
            let (meta, path) = line.split_once('\t')?;
            let mut parts = meta.split_whitespace();
            let _mode = parts.next()?;
            let ty = parts.next()?;
            let sha = parts.next()?;
            Some(serde_json::json!({"path": path, "type": ty, "sha": sha}))
        })
        .collect();
    serde_json::json!({"sha": tree_sha, "tree": entries, "truncated": false}).to_string()
}

fn download_json(state: &ServerState) -> String {
    // upstream fetch stub: /api/download/ -> {hash:'server-hash', files} where files
    // are [SKILL.md, supporting] at repo-relative paths. Root snapshots are
    // filtered to SKILL.md inside tryBlobInstall.
    let skill_contents =
        std::fs::read_to_string(state.repo.join(&state.skill_path)).unwrap_or_default();
    let guide_contents =
        std::fs::read_to_string(state.repo.join(&state.supporting_path)).unwrap_or_default();
    let files = if state.root_skill {
        serde_json::json!([
            {"path": "SKILL.md", "contents": skill_contents},
            {"path": state.supporting_path, "contents": guide_contents},
        ])
    } else {
        serde_json::json!([
            {"path": "SKILL.md", "contents": skill_contents},
            {"path": "references/guide.md", "contents": guide_contents},
        ])
    };
    serde_json::json!({"hash": "server-hash", "files": files}).to_string()
}

fn raw_file(state: &ServerState, path: &str) -> Option<String> {
    let bare = path.split('?').next().unwrap_or(path);
    let segments: Vec<&str> = bare.split('/').filter(|s| !s.is_empty()).collect();
    let rel: Vec<&str> =
        if segments.len() > 3 && segments[0] == "vercel-labs" && segments[1] == "hash-fixture" {
            segments[3..].to_vec()
        } else if (segments.len() > 4
            && segments[0] == "raw"
            && segments[1] == "vercel-labs"
            && segments[2] == "hash-fixture")
            || (segments.len() > 4
                && segments[0] == "repos"
                && segments[1] == "vercel-labs"
                && segments[2] == "hash-fixture"
                && segments[3] == "contents")
        {
            segments[4..].to_vec()
        } else {
            return None;
        };
    let rel_path = rel.join("/");
    let full = state.repo.join(&rel_path);
    if full.is_file() {
        std::fs::read_to_string(&full).ok()
    } else {
        None
    }
}

fn spawn_server(state: Arc<ServerState>) -> (String, Arc<Mutex<Vec<String>>>) {
    capture_server(move |req| {
        let (status, content_type, body) = respond(&state, &req.path);
        let code: u16 = status
            .split_whitespace()
            .next()
            .unwrap_or("200")
            .parse()
            .unwrap_or(200);
        Resp::text(code, &body).with_header("content-type", content_type)
    })
}

fn respond(state: &ServerState, path: &str) -> (&'static str, &'static str, String) {
    if path.contains("/git/trees/") {
        ("200 OK", "application/json", tree_json(state))
    } else if path.contains("/commits") {
        // upstream stub: /commits? -> []
        ("200 OK", "application/json", "[]".to_string())
    } else if path.contains("/api/download/") {
        ("200 OK", "application/json", download_json(state))
    } else if path.starts_with("/repos/vercel-labs/hash-fixture") {
        (
            "200 OK",
            "application/json",
            r#"{"private":false,"full_name":"vercel-labs/hash-fixture"}"#.to_string(),
        )
    } else if let Some(contents) = raw_file(state, path) {
        ("200 OK", "text/plain", contents)
    } else {
        ("404 Not Found", "text/plain", "not found".to_string())
    }
}

fn cli_env(fx: &Fixture, base: &str) -> HashMap<String, String> {
    let file_url = format!("file://{}", fx.repo.display());
    let mut pairs: Vec<(String, String)> = vec![
        ("SKILLS_GITHUB_API_URL".to_string(), base.to_string()),
        ("SKILLS_DOWNLOAD_URL".to_string(), base.to_string()),
        ("SKILLS_RAW_URL".to_string(), base.to_string()),
        ("GIT_CONFIG_COUNT".to_string(), "2".to_string()),
        (
            "GIT_CONFIG_KEY_0".to_string(),
            format!("url.{file_url}.insteadOf"),
        ),
        (
            "GIT_CONFIG_VALUE_0".to_string(),
            "https://github.com/vercel-labs/hash-fixture.git".to_string(),
        ),
        (
            "GIT_CONFIG_KEY_1".to_string(),
            format!("url.{file_url}.insteadOf"),
        ),
        (
            "GIT_CONFIG_VALUE_1".to_string(),
            "https://github.com/vercel-labs/hash-fixture".to_string(),
        ),
    ];
    pairs.push((
        "XDG_STATE_HOME".to_string(),
        fx.project
            .parent()
            .map(|p| p.join("state").to_string_lossy().into_owned())
            .unwrap_or_default(),
    ));
    pairs.into_iter().collect()
}

fn read_lock_json(project: &Path) -> serde_json::Value {
    serde_json::from_str(
        &std::fs::read_to_string(project.join("skills-lock.json")).expect("skills-lock.json"),
    )
    .expect("parse lock")
}

fn run_cli_ok(args: &[&str], fx: &Fixture, env: &HashMap<String, String>) -> CliResult {
    let result = run_cli(args, Some(&fx.project), Some(env), None, None);
    assert_eq!(
        result.exit_code, 0,
        "args={args:?} stdout={} stderr={}",
        result.stdout, result.stderr
    );
    result
}

fn run_row(row: Row) {
    let fx = make_fixture(row.skill_path);
    let state = Arc::new(ServerState {
        repo: fx.repo.clone(),
        skill_path: row.skill_path.to_string(),
        supporting_path: fx.supporting_path.clone(),
        root_skill: fx.root_skill,
    });
    let (base, requests) = spawn_server(state);
    let env = cli_env(&fx, &base);
    let installed_name = row.rename.unwrap_or("example");

    // --- initial install (upstream runAdd, or fetchSource+installFromSource) ---
    if row.command == Command2::Add {
        let mut args: Vec<&str> = vec![
            "add",
            "vercel-labs/hash-fixture",
            "-y",
            "-a",
            "codex",
            "--bypass-audit",
        ];
        if let Some(rename) = row.rename {
            args.push("--rename");
            args.push(rename);
        }
        run_cli_ok(&args, &fx, &env);
    } else {
        // upstream restore branch: fetchSource + installFromSource in-process.
        // Env must be set on this process; serialize with ENV_LOCK.
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let saved: Vec<(&str, Option<std::ffi::OsString>)> = [
            "SKILLS_GITHUB_API_URL",
            "SKILLS_DOWNLOAD_URL",
            "SKILLS_RAW_URL",
            "GIT_CONFIG_COUNT",
            "GIT_CONFIG_KEY_0",
            "GIT_CONFIG_VALUE_0",
            "GIT_CONFIG_KEY_1",
            "GIT_CONFIG_VALUE_1",
        ]
        .iter()
        .map(|k| (*k, std::env::var_os(k)))
        .collect();
        for (k, v) in &env {
            std::env::set_var(k, v);
        }
        let outcome = (|| -> Result<_, skills::diagnostics::Diagnostic> {
            let parsed = parse_source("vercel-labs/hash-fixture", &ParseSourceOptions::default())?;
            let fetched = fetch_source(&SourceRequest {
                parsed,
                skills: vec!["example".to_string()],
                ..SourceRequest::default()
            })?;
            let mut placement = project_placement(&[AgentType::Codex], InstallMode::Symlink, None);
            placement.cwd = Some(fx.project.clone());
            install_from_source(&fetched, &["example".to_string()], &placement)
        })();
        for (k, old) in &saved {
            match old {
                Some(v) => std::env::set_var(k, v),
                None => std::env::remove_var(k),
            }
        }
        drop(_guard);
        let outcome = outcome.expect("restore install");
        // upstream: expect(result).toEqual({installed: ['example'], failed: []})
        let installed: Vec<String> = outcome
            .installed
            .iter()
            .map(|s| s.skill.name.clone())
            .collect();
        assert_eq!(installed, vec!["example".to_string()], "restore outcome");
        assert!(
            outcome.failed.is_empty(),
            "restore failed={:?}",
            outcome.failed
        );
        assert_eq!(outcome.error, None);
    }

    // upstream: expect(cloneRepo).not.toHaveBeenCalled() — the blob snapshot must
    // have been downloaded for every row.
    let saw_download = requests
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|r| r.contains("/api/download/"));
    assert!(
        saw_download,
        "{}: blob snapshot download must be requested (no clone fallback); requests={:?}",
        row.label,
        requests.lock().unwrap_or_else(|e| e.into_inner())
    );

    // --- lock assertions (upstream entry checks) ---
    let lock = read_lock_json(&fx.project);
    let entry = &lock["skills"][installed_name];
    assert_eq!(
        entry["skillPath"].as_str(),
        Some(row.skill_path),
        "{} lock entry={entry}",
        row.label
    );
    if fx.root_skill {
        assert_eq!(
            entry["computedHashScope"].as_str(),
            Some("skill-file"),
            "{} root blob lock must scope the hash to the skill file; entry={entry}",
            row.label
        );
    } else {
        assert!(
            entry.get("computedHashScope").is_none() || entry["computedHashScope"].is_null(),
            "{} nested lock must have no computedHashScope; entry={entry}",
            row.label
        );
    }
    if row.rename.is_none() {
        let expected = if fx.root_skill {
            compute_skill_file_hash(&fx.repo, "SKILL.md").expect("repo file hash")
        } else {
            compute_skill_folder_hash(&fx.repo.join(format!("skills{MAIN_SEPARATOR}example")))
                .expect("repo folder hash")
        };
        assert_eq!(
            entry["computedHash"].as_str(),
            Some(expected.as_str()),
            "{} computedHash must match the repo hash",
            row.label
        );
    }
    let installed_dir = fx
        .project
        .join(format!(".agents{MAIN_SEPARATOR}skills"))
        .join(installed_name);
    let installed_hash = compute_skill_folder_hash(&installed_dir).expect("installed hash");
    assert_eq!(
        entry["computedHash"].as_str(),
        Some(installed_hash.as_str()),
        "{} computedHash must match the installed folder hash",
        row.label
    );

    // Library lock read agrees with the JSON on disk.
    let locked = read_local_lock(Some(&fx.project), false).expect("read local lock");
    let locked_entry = locked
        .skills
        .get(installed_name)
        .unwrap_or_else(|| panic!("{}: lock key {installed_name}", row.label));
    assert_eq!(locked_entry.skill_path.as_deref(), Some(row.skill_path));
    assert_eq!(locked_entry.computed_hash, installed_hash);

    // --- restore from the lock: same content, same lock ---
    for flag in ["--frozen-lockfile", "--no-frozen-lockfile"] {
        std::fs::remove_dir_all(&installed_dir).expect("remove install");
        run_cli_ok(&["install", flag, "-a", "codex"], &fx, &env);
        assert_eq!(
            compute_skill_folder_hash(&installed_dir).expect("restored hash"),
            installed_hash,
            "{} {flag}",
            row.label
        );
        let mut restored = read_lock_json(&fx.project);
        if flag == "--no-frozen-lockfile" && entry["commit"].is_null() {
            // A plain install also pins the commit the lock did not record yet.
            let restored_entry = restored["skills"][installed_name].as_object_mut().unwrap();
            let commit = restored_entry.remove("commit").expect("pinned commit");
            assert_eq!(
                commit.as_str(),
                Some(git_output(&fx.repo, &["rev-parse", "HEAD"]).trim())
            );
        }
        assert_eq!(restored, lock, "{} {flag}", row.label);
    }

    // --- update: no-op ---
    // upstream: updateProjectSkills -> {successCount:0, failCount:0, foundCount:1}
    let up_to_date = run_cli_ok(&["update", "-y", "--bypass-audit"], &fx, &env);
    assert!(
        up_to_date
            .stdout
            .contains("All project skills are up to date"),
        "{} first update must be a no-op; stdout={}",
        row.label,
        up_to_date.stdout
    );

    // --- change upstream, commit (upstream wrote the working tree; the mocked
    // clone returned it directly, a real clone needs the commit) ---
    let (changed_path, changed_contents) = if fx.root_skill {
        (row.skill_path.to_string(), format!("{SKILL_MD}\nChanged\n"))
    } else {
        (fx.supporting_path.clone(), "# Changed\n".to_string())
    };
    write_file(&fx.repo.join(&changed_path), &changed_contents);
    git(&fx.repo, &["add", "."]);
    git(&fx.repo, &["commit", "-q", "-m", "changed"]);

    // upstream: update -> {successCount:1, failCount:0, foundCount:1}
    let updated = run_cli_ok(&["update", "-y", "--bypass-audit"], &fx, &env);
    assert!(
        updated
            .stdout
            .contains(&format!("Updated {installed_name}")),
        "{} changed update must reinstall; stdout={} stderr={}",
        row.label,
        updated.stdout,
        updated.stderr
    );
    let installed_changed = if fx.root_skill {
        "SKILL.md".to_string()
    } else {
        "references/guide.md".to_string()
    };
    let installed_content = std::fs::read_to_string(installed_dir.join(&installed_changed))
        .unwrap_or_else(|e| panic!("read installed {installed_changed}: {e}"));
    if fx.root_skill {
        assert!(
            installed_content.contains("Changed"),
            "installed SKILL.md must contain the change: {installed_content}"
        );
    } else {
        assert_eq!(installed_content, changed_contents);
    }

    // The reinstall copied the cloned folder: scope dropped, next update no-op.
    let after = read_lock_json(&fx.project);
    let after_entry = &after["skills"][installed_name];
    assert!(
        after_entry.get("computedHashScope").is_none()
            || after_entry["computedHashScope"].is_null(),
        "{} reinstall must drop computedHashScope; entry={after_entry}",
        row.label
    );
    let up_to_date2 = run_cli_ok(&["update", "-y", "--bypass-audit"], &fx, &env);
    assert!(
        up_to_date2
            .stdout
            .contains("All project skills are up to date"),
        "{} post-reinstall update must be a no-op; stdout={}",
        row.label,
        up_to_date2.stdout
    );
}

// upstream it.each rows (5).
#[test]
fn add_at_skill_md_keeps_blob_install_unchanged_on_update() {
    run_row(Row {
        label: "add at SKILL.md",
        command: Command2::Add,
        skill_path: "SKILL.md",
        rename: None,
    });
}

#[test]
fn add_rename_at_skill_md_keeps_blob_install_unchanged_on_update() {
    run_row(Row {
        label: "add --rename at SKILL.md",
        command: Command2::Add,
        skill_path: "SKILL.md",
        rename: Some("renamed-example"),
    });
}

#[test]
fn restore_at_skill_md_keeps_blob_install_unchanged_on_update() {
    run_row(Row {
        label: "restore at SKILL.md",
        command: Command2::Restore,
        skill_path: "SKILL.md",
        rename: None,
    });
}

#[test]
fn add_at_skills_example_skill_md_keeps_blob_install_unchanged_on_update() {
    run_row(Row {
        label: "add at skills/example/SKILL.md",
        command: Command2::Add,
        skill_path: "skills/example/SKILL.md",
        rename: None,
    });
}

#[test]
fn restore_at_skills_example_skill_md_keeps_blob_install_unchanged_on_update() {
    run_row(Row {
        label: "restore at skills/example/SKILL.md",
        command: Command2::Restore,
        skill_path: "skills/example/SKILL.md",
        rename: None,
    });
}

#[test]
fn restores_a_root_blob_install_with_a_frozen_sync() {
    let fx = make_fixture("SKILL.md");
    let state = Arc::new(ServerState {
        repo: fx.repo.clone(),
        skill_path: "SKILL.md".to_string(),
        supporting_path: fx.supporting_path.clone(),
        root_skill: true,
    });
    let (base, _requests) = spawn_server(state);
    let env = cli_env(&fx, &base);
    let computed_hash = compute_skill_file_hash(&fx.repo, "SKILL.md").unwrap();
    let commit = git_output(&fx.repo, &["rev-parse", "HEAD"]);
    write_file(
        &fx.project.join("skills-lock.json"),
        &serde_json::json!({"version": 2, "skills": {"example": {
            "source": "vercel-labs/hash-fixture",
            "sourceType": "github",
            "commit": commit.trim(),
            "skillPath": "SKILL.md",
            "via": ".",
            "computedHash": computed_hash,
            "computedHashScope": "skill-file",
        }}})
        .to_string(),
    );
    write_file(
        &fx.project.join("package.json"),
        r#"{"skills":["vercel-labs/hash-fixture"]}"#,
    );
    run_cli_ok(
        &["sync", "-y", "-a", "codex", "--frozen-lockfile"],
        &fx,
        &env,
    );
    let installed = fx.project.join(".agents").join("skills").join("example");
    assert_eq!(
        compute_skill_folder_hash(&installed).unwrap(),
        computed_hash
    );
}

#[test]
fn pins_commits_for_unpinned_root_blob_installs_with_skill_file_hash_scope() {
    let fx = make_fixture("SKILL.md");
    let state = Arc::new(ServerState {
        repo: fx.repo.clone(),
        skill_path: "SKILL.md".to_string(),
        supporting_path: fx.supporting_path.clone(),
        root_skill: true,
    });
    let (base, _requests) = spawn_server(state);
    let env = cli_env(&fx, &base);
    run_cli_ok(
        &["add", "vercel-labs/hash-fixture", "-a", "codex", "-y"],
        &fx,
        &env,
    );
    let mut lock = read_lock_json(&fx.project);
    assert_eq!(lock["skills"]["example"]["computedHashScope"], "skill-file");
    lock["skills"]["example"]
        .as_object_mut()
        .unwrap()
        .remove("commit");
    write_file(&fx.project.join("skills-lock.json"), &lock.to_string());

    run_cli_ok(&["install", "-a", "codex"], &fx, &env);
    let after = read_lock_json(&fx.project)["skills"]["example"].clone();
    let commit = git_output(&fx.repo, &["rev-parse", "HEAD"]);
    assert_eq!(after["commit"], commit.trim());
    assert_eq!(after["computedHashScope"], "skill-file");
}
