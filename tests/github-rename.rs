mod common;
use common::*;
use skills::sources::git::parse_github_repo_url;
use skills::sources::parser::{
    lookup_github_repo, parse_source, with_canonical_github_repo, ParseSourceOptions,
};
use skills::types::{ParsedSource, SourceKind};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const RENAMED_FULL_NAME: &str = "new-owner/new-repo";

// upstream mocks `cloneRepo` (local repo dir) and `lookupGitHubRepo`. Rust seams:
// parse/withCanonical are pure library calls; the lookup and the CLI lock
// source are driven by a local git repo (via a git insteadOf redirect for the
// old https clone URL) plus a TcpListener behind SKILLS_GITHUB_API_URL that
// answers the repo-info lookup with the renamed full_name. Tracking removed
// entirely: the capture server asserts no /tele/t request arrives.

fn parse(input: &str) -> ParsedSource {
    parse_source(input, &ParseSourceOptions::default()).expect("parse source")
}

fn parse_with_host(input: &str, host: &str) -> ParsedSource {
    parse_source(
        input,
        &ParseSourceOptions {
            github_host: Some(host.to_string()),
            ..ParseSourceOptions::default()
        },
    )
    .expect("parse source")
}

// upstream: withCanonicalGitHubRepo "rewrites a renamed repo and keeps ref, subpath,
// and skill filter"
#[test]
fn rewrites_a_renamed_repo_and_keeps_ref_subpath_and_skill_filter() {
    let parsed = parse("https://github.com/old-owner/old-repo/tree/v1/skills/a");
    assert_eq!(
        with_canonical_github_repo(&parsed, Some(RENAMED_FULL_NAME)),
        ParsedSource {
            kind: SourceKind::Github,
            url: "https://github.com/new-owner/new-repo.git".to_string(),
            subpath: Some("skills/a".to_string()),
            local_path: None,
            r#ref: Some("v1".to_string()),
            skill_filter: None,
        }
    );

    let filtered = parse("old-owner/old-repo@my-skill");
    let rewritten = with_canonical_github_repo(&filtered, Some(RENAMED_FULL_NAME));
    assert_eq!(rewritten.url, "https://github.com/new-owner/new-repo.git");
    assert_eq!(rewritten.skill_filter.as_deref(), Some("my-skill"));
    assert_eq!(rewritten.kind, SourceKind::Github);
}

// upstream: withCanonicalGitHubRepo "keeps the source when the name is current or
// unknown" (upstream asserts object identity `toBe`; Rust values compare by value).
#[test]
fn keeps_the_source_when_the_name_is_current_or_unknown() {
    let parsed = parse("new-owner/new-repo");
    assert_eq!(
        with_canonical_github_repo(&parsed, Some(RENAMED_FULL_NAME)),
        parsed,
        "current name must be kept"
    );
    assert_eq!(
        with_canonical_github_repo(&parsed, None),
        parsed,
        "unknown (null) full_name must be kept"
    );
    assert_eq!(
        with_canonical_github_repo(&parsed, Some("")),
        parsed,
        "empty full_name must be kept"
    );
}

// upstream: withCanonicalGitHubRepo "never rewrites non-GitHub.com sources"
#[test]
fn never_rewrites_non_github_com_sources() {
    let gitlab = parse("https://gitlab.com/old-owner/old-repo");
    assert_eq!(
        with_canonical_github_repo(&gitlab, Some(RENAMED_FULL_NAME)),
        gitlab
    );

    let enterprise = parse_with_host("old-owner/old-repo", "ghe.example.com");
    assert_eq!(
        with_canonical_github_repo(&enterprise, Some(RENAMED_FULL_NAME)),
        enterprise,
        "enterprise-hosted source must not be rewritten to github.com"
    );
}

// Central stub seam (upstream parseGitHubRepoUrl): owner/repo/slug/ssh_url for
// github.com clone URLs, None for other hosts.
#[test]
fn parse_github_repo_url_extracts_owner_repo_slug_and_ssh_url() {
    let https = parse_github_repo_url("https://github.com/old-owner/old-repo.git")
        .expect("https github url");
    assert_eq!(https.owner, "old-owner");
    assert_eq!(https.repo, "old-repo");
    assert_eq!(https.slug, "old-owner/old-repo");
    assert_eq!(https.ssh_url, "git@github.com:old-owner/old-repo.git");

    let ssh =
        parse_github_repo_url("git@github.com:old-owner/old-repo.git").expect("ssh github url");
    assert_eq!(ssh.slug, "old-owner/old-repo");
    assert_eq!(ssh.ssh_url, "git@github.com:old-owner/old-repo.git");

    assert_eq!(
        parse_github_repo_url("https://gitlab.com/old-owner/old-repo"),
        None
    );
    assert_eq!(
        parse_github_repo_url("git@git.corp.example.com:team/app.git"),
        None
    );
}

// --- CLI / lookup-level cases (upstream describe "following a renamed GitHub repo") ---

fn spawn_server() -> (String, Arc<Mutex<Vec<String>>>) {
    capture_server(|req| {
        if req.path.contains("/repos/old-owner/old-repo") && !req.path.contains("/git/trees/") {
            Resp::text(200, r#"{"private":false,"full_name":"new-owner/new-repo"}"#)
                .with_header("content-type", "application/json")
        } else {
            Resp::text(404, "not found").with_header("content-type", "application/json")
        }
    })
}

struct Fixture {
    _root: tempfile::TempDir,
    project: PathBuf,
    repo: PathBuf,
}

fn make_fixture() -> Fixture {
    let root = tempfile::tempdir().expect("tempdir");
    let repo = root.path().join("repo");
    write_file(
        &repo.join("SKILL.md"),
        "---\nname: renamed-skill\ndescription: test\n---\n",
    );
    git(&repo, &["init", "-q"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "renamed-skill"]);
    let project = root.path().join("project");
    std::fs::create_dir_all(&project).expect("mkdir project");
    Fixture {
        _root: root,
        project,
        repo,
    }
}

fn instead_of_env(repo: &Path) -> Vec<(String, String)> {
    let file_url = format!("file://{}", repo.display());
    vec![
        ("GIT_CONFIG_COUNT".to_string(), "1".to_string()),
        (
            "GIT_CONFIG_KEY_0".to_string(),
            format!("url.{file_url}.insteadOf"),
        ),
        (
            "GIT_CONFIG_VALUE_0".to_string(),
            "https://github.com/old-owner/old-repo.git".to_string(),
        ),
    ]
}

// upstream: "locks and reports the canonical owner/repo" (runAdd with mocked
// cloneRepo + lookupGitHubRepo; track asserted with canonical source).
// Tracking removed: canonical-source tracking assert deleted; lock source
// assert kept below, plus a no-/tele/t absence assert.
#[test]
fn locks_and_reports_the_canonical_owner_repo() {
    let fx = make_fixture();
    let (base, requests) = spawn_server();

    let mut pairs: Vec<(String, String)> = instead_of_env(&fx.repo);
    pairs.extend([("SKILLS_GITHUB_API_URL".to_string(), base.clone())]);
    let env_map: HashMap<String, String> = pairs.into_iter().collect();

    let result = run_cli(
        &[
            "add",
            "old-owner/old-repo",
            "-y",
            "-a",
            "codex",
            "--copy",
            "--bypass-audit",
        ],
        Some(&fx.project),
        Some(&env_map),
        None,
        None,
    );
    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );

    let lock: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(fx.project.join("skills-lock.json")).expect("lock file"),
    )
    .expect("parse lock");
    assert_eq!(
        lock["skills"]["renamed-skill"]["source"].as_str(),
        Some(RENAMED_FULL_NAME),
        "lock={lock}"
    );

    let captured = requests.lock().unwrap_or_else(|e| e.into_inner()).clone();
    assert!(
        !captured.iter().any(|r| r.contains("/tele/t")),
        "no /tele/t request may be sent (tracking removed): {captured:?}"
    );
}

// upstream: "reports the canonical source from the API" (resolveSource — API
// surface dropped in the Rust port; composed here from the same library
// calls resolveSource used: parse_source + lookup_github_repo +
// with_canonical_github_repo).
#[test]
fn reports_the_canonical_source_from_the_api() {
    let (base, requests) = spawn_server();
    let previous = std::env::var_os("SKILLS_GITHUB_API_URL");
    std::env::set_var("SKILLS_GITHUB_API_URL", &base);

    let parsed = parse("old-owner/old-repo");
    let info = lookup_github_repo(&parsed);
    match &previous {
        Some(v) => std::env::set_var("SKILLS_GITHUB_API_URL", v),
        None => std::env::remove_var("SKILLS_GITHUB_API_URL"),
    }

    let info = info.expect("lookup repo info").expect("repo info present");
    assert_eq!(info.private, Some(false));
    assert_eq!(info.full_name.as_deref(), Some(RENAMED_FULL_NAME));

    let canonical = with_canonical_github_repo(&parsed, info.full_name.as_deref());
    assert_eq!(canonical.url, "https://github.com/new-owner/new-repo.git");
    assert_eq!(canonical.kind, SourceKind::Github);

    assert!(
        requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .any(|r| r.contains("/repos/old-owner/old-repo")),
        "API lookup must have hit the old slug"
    );
}
