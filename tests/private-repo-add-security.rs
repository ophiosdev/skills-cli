mod common;
use common::*;
use skills::commands::add::pipeline::is_github_com_source;
use skills::sources::git::parse_github_repo_url;
use skills::sources::parser::{parse_source, ParseSourceOptions};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf, MAIN_SEPARATOR};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

// upstream mocks execSync (returns a stored gh credential), execFile (gh api
// unavailable), cloneRepo (local fixture), and global fetch. Rust seams:
// a local git fixture cloned through a git insteadOf redirect; a fake `gh`
// on PATH that logs argv (its non-`api` output is a sentinel credential, so
// a stored-credential read shows up in the log); and a TcpListener capture
// server behind SKILLS_GITHUB_API_URL (visibility lookup answers 404, as the
// upstream fetch stub did) and SKILLS_AUDIT_URL. Tracking removed entirely:
// absence asserts below prove no /tele/t request is sent; the
// security-audit fetch (SKILLS_AUDIT_URL) is kept. DISABLE_TELEMETRY is the
// audit opt-out input (audit gating lives in src/security): "1" opts out,
// "" + DO_NOT_TRACK="" is the opt-in form.

struct Fixture {
    _root: tempfile::TempDir,
    repo: PathBuf,
    project: PathBuf,
    gh_bin: PathBuf,
    gh_log: PathBuf,
}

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

fn make_fixture() -> Fixture {
    let root = tempfile::tempdir().expect("tempdir");
    let repo = root.path().join("fixture");
    write_file(
        &repo.join("SKILL.md"),
        "---\nname: private-skill\ndescription: Private repository skill\n---\n",
    );
    git(&repo, &["init", "-q"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "private-skill"]);
    let project = root.path().join("project");
    std::fs::create_dir_all(&project).expect("mkdir project");

    // Fake gh: upstream execFile mock always fails ("gh api unavailable");
    // upstream execSync mock returns 'ghp_stored_credential\n' for any call.
    let gh_bin = root.path().join("bin");
    std::fs::create_dir_all(&gh_bin).expect("mkdir gh bin");
    let gh_log = root.path().join("gh-argv.log");
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nif [ \"$1\" = \"api\" ]; then\n  echo 'gh: Not Found (HTTP 404)' >&2; exit 1\nfi\nprintf '%s\\n' 'ghp_stored_credential'\nexit 0\n",
        gh_log.display()
    );
    let gh = gh_bin.join("gh");
    std::fs::write(&gh, script).expect("write fake gh");
    #[cfg(unix)]
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).expect("chmod fake gh");

    Fixture {
        _root: root,
        repo,
        project,
        gh_bin,
        gh_log,
    }
}

fn spawn_capture() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind capture server");
    listener.set_nonblocking(true).expect("nonblocking");
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let requests: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let captured = requests.clone();
    std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream.set_nonblocking(false).expect("blocking stream");
                    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                    let mut buf = [0u8; 16384];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let request = String::from_utf8_lossy(&buf[..n]).into_owned();
                    let path = request.split_whitespace().nth(1).unwrap_or("").to_string();
                    captured
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(request.clone());
                    let (status, body) = if path.contains("/repos/") {
                        // upstream fetch stub: every request answers 404.
                        ("404 Not Found", "not found".to_string())
                    } else {
                        ("200 OK", "{}".to_string())
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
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
    (base, requests)
}

fn captured_paths(requests: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
    requests
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|r| r.split_whitespace().nth(1).unwrap_or("").to_string())
        .collect()
}

fn tele_t_paths(requests: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
    captured_paths(requests)
        .into_iter()
        .filter(|p| p.starts_with("/tele/t"))
        .collect()
}

fn audit_paths(requests: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
    captured_paths(requests)
        .into_iter()
        .filter(|p| p.starts_with("/tele/audit"))
        .collect()
}

fn cli_env(fx: &Fixture, base: &str, opt_out: bool, sources: &[&str]) -> HashMap<String, String> {
    let file_url = format!("file://{}", fx.repo.display());
    let mut pairs: Vec<(String, String)> = vec![
        ("SKILLS_GITHUB_API_URL".to_string(), base.to_string()),
        ("SKILLS_AUDIT_URL".to_string(), format!("{base}/tele/audit")),
        (
            "DISABLE_TELEMETRY".to_string(),
            if opt_out { "1" } else { "" }.to_string(),
        ),
        ("DO_NOT_TRACK".to_string(), String::new()),
        // GITHUB_TOKEN / GH_TOKEN intentionally absent (upstream deletes them).
    ];
    let orig_path = std::env::var("PATH").unwrap_or_default();
    pairs.push(("PATH".to_string(), path_prepended(&fx.gh_bin, &orig_path)));
    // Clone redirect(s): exact source plus its .git-trimmed prefix (git
    // picks the longest insteadOf match).
    let mut prefixes: Vec<String> = Vec::new();
    for source in sources {
        prefixes.push((*source).to_string());
        if let Some(stripped) = source.strip_suffix(".git") {
            prefixes.push(stripped.to_string());
        }
        // Shorthand owner/repo expands to the github.com https clone URL.
        if !source.contains("://")
            && !source.starts_with("git@")
            && source.matches('/').count() == 1
        {
            prefixes.push(format!("https://github.com/{source}"));
            prefixes.push(format!("https://github.com/{source}.git"));
        }
        // Variants for hosts the CLI may normalize before cloning
        // (trailing-dot, www. prefix, ssh. alias + explicit port).
        for variant in [
            source.replace("github.com.", "github.com"),
            source.replace("www.github.com", "github.com"),
            source.replace("ssh.github.com:443", "ssh.github.com"),
            source.replace("ssh.github.com:443", "github.com"),
            source.replace("ssh.github.com", "github.com"),
        ] {
            if !prefixes.contains(&variant) {
                prefixes.push(variant);
            }
        }
    }
    pairs.push(("GIT_CONFIG_COUNT".to_string(), prefixes.len().to_string()));
    for (i, prefix) in prefixes.iter().enumerate() {
        pairs.push((
            format!("GIT_CONFIG_KEY_{i}"),
            format!("url.{file_url}.insteadOf"),
        ));
        pairs.push((format!("GIT_CONFIG_VALUE_{i}"), prefix.clone()));
    }
    pairs.into_iter().collect()
}

fn run_add(fx: &Fixture, source: &str, env: &HashMap<String, String>) -> CliResult {
    let result = run_cli(
        &["add", source, "-y", "-a", "codex", "--copy"],
        Some(&fx.project),
        Some(env),
        None,
        None,
    );
    assert_eq!(
        result.exit_code, 0,
        "add {source} stdout={} stderr={}",
        result.stdout, result.stderr
    );
    let installed = fx.project.join(format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}private-skill{MAIN_SEPARATOR}SKILL.md"
    ));
    let content = std::fs::read_to_string(&installed)
        .unwrap_or_else(|e| panic!("installed skill missing after add {source}: {e}"));
    assert!(
        content.contains("private-skill"),
        "installed content: {content}"
    );
    result
}

fn gh_log_lines(fx: &Fixture) -> Vec<String> {
    std::fs::read_to_string(&fx.gh_log)
        .unwrap_or_default()
        .lines()
        .map(|s| s.to_string())
        .collect()
}

// upstream: "falls back to normal Git authentication without reading stored gh
// credentials" — execSync (gh auth token) never called; execFile only as
// `gh api …`.
#[cfg(unix)]
#[test]
fn falls_back_without_reading_stored_gh_credentials() {
    let fx = make_fixture();
    let (base, requests) = spawn_capture();
    let env = cli_env(&fx, &base, true, &["vercel-labs/private-skills"]);

    run_add(&fx, "vercel-labs/private-skills", &env);

    let lines = gh_log_lines(&fx);
    assert!(
        !lines.is_empty(),
        "gh api fallback must have been attempted; captured={:?}",
        captured_paths(&requests)
    );
    for line in &lines {
        let args: Vec<&str> = line.split_whitespace().collect();
        assert_eq!(
            args.first(),
            Some(&"api"),
            "gh must only be called as `gh api …`: {line}"
        );
        assert!(
            args.iter()
                .any(|arg| arg.starts_with("repos/vercel-labs/private-skills")),
            "gh argv: {line}"
        );
        assert!(
            !args.contains(&"auth"),
            "stored credential read via `gh auth …`: {line}"
        );
        assert!(
            !args.contains(&"token"),
            "stored credential read via `gh … token`: {line}"
        );
    }
    assert!(
        !lines.join("\n").contains("ghp_stored_credential"),
        "the stored credential sentinel must never be produced by a credential read"
    );
}

// upstream: "does not audit repository or skill names when tracking is disabled"
// (tracking removed; audit absence under opt-out is kept)
#[cfg(unix)]
#[test]
fn does_not_audit_when_opted_out() {
    let fx = make_fixture();
    let (base, requests) = spawn_capture();
    let source = "git@github.com:company/private-skills.git";
    let env = cli_env(&fx, &base, true, &[source]);

    run_add(&fx, source, &env);

    assert!(
        tele_t_paths(&requests).is_empty(),
        "no /tele/t request may be sent: {:?}",
        captured_paths(&requests)
    );
    assert!(
        audit_paths(&requests).is_empty(),
        "no audit request may be sent: {:?}",
        captured_paths(&requests)
    );
}

// upstream: "does not send identifiers for repositories whose visibility is unknown"
#[cfg(unix)]
#[test]
fn does_not_send_identifiers_for_unknown_visibility() {
    let fx = make_fixture();
    let (base, requests) = spawn_capture();
    let source = "git@github.com:company/private-skills.git";
    let env = cli_env(&fx, &base, false, &[source]);

    run_add(&fx, source, &env);

    assert!(
        tele_t_paths(&requests).is_empty(),
        "unknown visibility must suppress /tele/t: {:?}",
        captured_paths(&requests)
    );
    assert!(
        audit_paths(&requests).is_empty(),
        "unknown visibility must suppress audit: {:?}",
        captured_paths(&requests)
    );
    assert!(
        captured_paths(&requests)
            .iter()
            .any(|p| p.contains("/repos/company/private-skills")),
        "the visibility lookup itself must have happened: {:?}",
        captured_paths(&requests)
    );
}

// upstream: "installs from another Git host and preserves opted-in non-GitHub
// tracking" — cloneRepo called with the exact source; tele/t sent, no audit.
// Tracking removed: presence assert converted to a no-/tele/t absence assert;
// the no-audit and no-GitHub-API asserts below are kept.
#[cfg(unix)]
#[test]
fn installs_from_another_git_host_without_sending_tele_t() {
    let fx = make_fixture();
    let (base, requests) = spawn_capture();
    let source = "git@gitlab.com:company/platform/private-skills.git";
    let env = cli_env(&fx, &base, false, &[source]);

    run_add(&fx, source, &env);

    assert!(
        tele_t_paths(&requests).is_empty(),
        "no /tele/t request may be sent (tracking removed): {:?}",
        captured_paths(&requests)
    );
    assert!(
        audit_paths(&requests).is_empty(),
        "no audit request for a gitlab source: {:?}",
        captured_paths(&requests)
    );
    assert!(
        !captured_paths(&requests)
            .iter()
            .any(|p| p.contains("/repos/")),
        "a non-GitHub host must never be looked up on the GitHub API: {:?}",
        captured_paths(&requests)
    );
}

// upstream: it.each alias hosts — "does not send identifiers for a GitHub alias
// host with unknown visibility: %s"
#[cfg(unix)]
#[test]
fn does_not_send_identifiers_for_github_alias_hosts_with_unknown_visibility() {
    for source in [
        "ssh://git@ssh.github.com:443/company/private-skills.git",
        "https://github.com./company/private-skills.git",
        "https://www.github.com/company/private-skills.git",
    ] {
        let fx = make_fixture();
        let (base, requests) = spawn_capture();
        let env = cli_env(&fx, &base, false, &[source]);

        // Library predicate (upstream isGitHubComSource): alias hosts count as
        // github.com, so the unknown-visibility suppression applies.
        let parsed = parse_source(source, &ParseSourceOptions::default())
            .unwrap_or_else(|e| panic!("parse {source}: {e}"));
        assert!(
            is_github_com_source(&parsed),
            "{source} must be recognised as a GitHub.com source"
        );

        run_add(&fx, source, &env);

        assert!(
            tele_t_paths(&requests).is_empty(),
            "{source}: unknown visibility must suppress /tele/t: {:?}",
            captured_paths(&requests)
        );
        assert!(
            audit_paths(&requests).is_empty(),
            "{source}: unknown visibility must suppress audit: {:?}",
            captured_paths(&requests)
        );
    }
}

// Library predicate rows backing the CLI cases above (upstream isGitHubComSource /
// parseGitHubRepoUrl semantics): github.com forms parse; alias hosts are
// GitHub.com sources for the (now removed) tracking gating even where the strict
// clone-URL parser (upstream parseGitHubRepoUrl -> isGitHubHost) rejects them.
#[test]
fn github_host_predicates_match_ts_semantics() {
    for source in [
        "git@github.com:company/private-skills.git",
        "ssh://git@ssh.github.com:443/company/private-skills.git",
        "https://github.com./company/private-skills.git",
        "https://www.github.com/company/private-skills.git",
        "vercel-labs/private-skills",
    ] {
        let parsed = parse_source(source, &ParseSourceOptions::default())
            .unwrap_or_else(|e| panic!("parse {source}: {e}"));
        assert!(is_github_com_source(&parsed), "{source}");
    }
    for source in [
        "git@gitlab.com:company/platform/private-skills.git",
        "git@git.corp.example.com:team/app.git",
    ] {
        let parsed = parse_source(source, &ParseSourceOptions::default())
            .unwrap_or_else(|e| panic!("parse {source}: {e}"));
        assert!(!is_github_com_source(&parsed), "{source}");
    }

    let https = parse_github_repo_url("https://github.com/company/private-skills.git")
        .expect("github https clone url");
    assert_eq!(https.owner, "company");
    assert_eq!(https.repo, "private-skills");
    assert_eq!(https.slug, "company/private-skills");
    assert_eq!(https.ssh_url, "git@github.com:company/private-skills.git");

    let ssh = parse_github_repo_url("git@github.com:company/private-skills.git")
        .expect("github ssh clone url");
    assert_eq!(ssh.slug, "company/private-skills");

    assert_eq!(
        parse_github_repo_url("git@gitlab.com:company/platform/private-skills.git"),
        None
    );
    assert_eq!(
        parse_github_repo_url("git@git.corp.example.com:team/app.git"),
        None
    );
}

// upstream: "does not look up a self-hosted repo on the GitHub API"
#[cfg(unix)]
#[test]
fn does_not_look_up_a_self_hosted_repo_on_the_github_api() {
    let fx = make_fixture();
    let (base, requests) = spawn_capture();
    let source = "git@git.corp.example.com:team/app.git";
    let env = cli_env(&fx, &base, false, &[source]);

    run_add(&fx, source, &env);

    assert!(
        !captured_paths(&requests)
            .iter()
            .any(|p| p.starts_with("/repos/") || p.contains("api.github.com")),
        "no GitHub API lookup for a self-hosted source: {:?}",
        captured_paths(&requests)
    );
    // upstream trackSourceInstall fell through for non-GitHub hosts and sent an
    // opted-in event; tracking removed, so assert no /tele/t is sent.
    assert!(
        tele_t_paths(&requests).is_empty(),
        "no /tele/t request for a self-hosted source: {:?}",
        captured_paths(&requests)
    );
}
