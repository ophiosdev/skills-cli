//! Ported from referenences/vendor/skills/tests/rename-telemetry.test.ts
mod common;
use common::*;
use skills::commands::add::pipeline::{locked_source_name, rename_skill, source_skill_name};
use skills::security::audit::{
    build_json_security, build_security_lines, confirm_flagged_skill, fetch_audit_data,
    has_flagged_audits, is_audit_enabled, is_flagged_audit, AuditFinding, AuditResponse,
    FlaggedSkillAudit, PartnerAudit, SkillAuditData,
};
use skills::sources::parser::lookup_github_repo;
use skills::types::{ParsedSource, Skill, SourceKind};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

// TS mocks `cloneRepo` (local repo for a github shorthand), `track`,
// `fetchAuditData`, `lookupGitHubRepo`/`isRepoPrivate` and clack prompts.
// Offline Rust equivalents below use the pure pipeline/audit helpers that
// those mocks were asserting on (source-name slugging, security lines, JSON
// security info, flagged-confirm default), a local-repo CLI add/remove for
// the lock effects, and a capture HTTP server behind
// `SKILLS_GITHUB_API_URL` for the visibility lookup.

fn alpha_skill() -> Skill {
    Skill {
        name: "alpha".to_string(),
        description: "alpha".to_string(),
        path: "skills/alpha/SKILL.md".to_string(),
        ..Default::default()
    }
}

fn audit_response(partner: PartnerAudit) -> AuditResponse {
    AuditResponse {
        skills: HashMap::from([(
            "alpha".to_string(),
            SkillAuditData {
                audit: Some(partner),
                findings: Vec::new(),
            },
        )]),
    }
}

fn spawn_routes_server(routes: Vec<(String, String)>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let requests: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let captured = requests.clone();
    std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                    let mut buf = [0u8; 8192];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let request = String::from_utf8_lossy(&buf[..n]).into_owned();
                    let path = request.split_whitespace().nth(1).unwrap_or("").to_string();
                    captured
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(request.clone());
                    let (status, body) = match routes
                        .iter()
                        .find(|(prefix, _)| path.starts_with(prefix.as_str()))
                    {
                        Some((_, body)) => ("200 OK", body.clone()),
                        None => ("404 Not Found", "not found".to_string()),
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

struct RepoFixture {
    _root: tempfile::TempDir,
    repo: PathBuf,
    project: PathBuf,
    home: PathBuf,
}

fn repo_fixture() -> RepoFixture {
    let root = tempfile::tempdir().unwrap();
    let repo = root.path().join("repo");
    for name in ["alpha", "gamma"] {
        write_file(
            &repo.join("skills").join(name).join("SKILL.md"),
            &format!("---\nname: {name}\ndescription: {name}\n---\n"),
        );
    }
    let project = root.path().join("project");
    let home = root.path().join("home");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    RepoFixture {
        _root: root,
        repo,
        project,
        home,
    }
}

fn home_env(home: &Path) -> HashMap<String, String> {
    env_of(&[("HOME", home.to_str().unwrap())])
}

fn read_lock(project: &Path) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(project.join("skills-lock.json")).unwrap())
        .unwrap()
}

#[test]
fn sends_the_source_name_on_add_and_remove() {
    // The slugs add.ts captures pre-rename for audit + telemetry.
    let renamed = rename_skill(&alpha_skill(), "secret-alias");
    assert_eq!(renamed.name, "secret-alias");
    assert_eq!(renamed.renamed_from.as_deref(), Some("alpha"));
    assert_eq!(source_skill_name(&renamed), "alpha");
    assert_eq!(locked_source_name(&renamed), "alpha");

    let f = repo_fixture();
    let added = run_cli(
        &[
            "add",
            f.repo.to_str().unwrap(),
            "--skill",
            "alpha",
            "--rename",
            "secret-alias",
            "-a",
            "codex",
            "-y",
        ],
        Some(&f.project),
        Some(&home_env(&f.home)),
        None,
        None,
    );
    assert_eq!(
        added.exit_code, 0,
        "stdout={} stderr={}",
        added.stdout, added.stderr
    );
    assert_eq!(
        read_lock(&f.project)["skills"]["secret-alias"]["skillName"],
        "alpha"
    );

    let removed = run_cli(
        &["remove", "secret-alias", "-y"],
        Some(&f.project),
        Some(&home_env(&f.home)),
        None,
        None,
    );
    assert_eq!(
        removed.exit_code, 0,
        "stdout={} stderr={}",
        removed.stdout, removed.stderr
    );
    assert_eq!(
        read_lock(&f.project)["skills"].as_object().unwrap().len(),
        0
    );
}

#[test]
fn keeps_security_audit_results_visible_in_quiet_mode() {
    let partner = PartnerAudit {
        risk: "high".to_string(),
        analyzed_at: "2026-11-30".to_string(),
        provider: Some("ath".to_string()),
        ..Default::default()
    };
    let data = audit_response(partner);

    assert!(is_flagged_audit(data.skills["alpha"].audit.as_ref()));
    let lines = build_security_lines(
        Some(&data),
        &[("alpha".to_string(), "alpha".to_string())],
        "owner/repo",
    );
    assert!(lines.join("\n").contains("High Risk"), "lines={lines:?}");
}

#[test]
fn defaults_interactive_confirmation_to_no_when_any_skill_is_flagged() {
    let partner = PartnerAudit {
        risk: "high".to_string(),
        analyzed_at: "2026-11-30".to_string(),
        provider: Some("Snyk".to_string()),
        status: Some("fail".to_string()),
        summary: Some("Dangerous shell invocation.".to_string()),
        risk_level: Some("HIGH".to_string()),
        ..Default::default()
    };
    let data = audit_response(partner.clone());
    assert!(is_flagged_audit(Some(&partner)));
    assert!(has_flagged_audits(Some(&data), &["alpha".to_string()]));

    let flagged = FlaggedSkillAudit {
        skill: Some(alpha_skill()),
        source: "owner/repo".to_string(),
        slug: "alpha".to_string(),
        url: "https://skills.sh/owner/repo/alpha".to_string(),
        findings: vec![AuditFinding {
            provider: "Snyk".to_string(),
            status: "fail".to_string(),
            severity: "high".to_string(),
            summary: "Dangerous shell invocation.".to_string(),
            review_url: "https://skills.sh/owner/repo/alpha/security/snyk".to_string(),
            ..Default::default()
        }],
        diagnostic: None,
    };

    // TS asserted clack `confirm` was called with `initialValue: false`;
    // `confirm_flagged_skill` owns that prompt, so its non-interactive
    // default must be `false`.
    let confirmed = confirm_flagged_skill(Some(&flagged));
    assert_eq!(confirmed.unwrap(), false);
}

#[test]
fn skips_security_audit_requests_when_bypass_audit_is_set() {
    let f = repo_fixture();
    let (base, requests) = spawn_routes_server(vec![]);
    let audit_url = format!("{base}/tele/audit");
    let env = env_of(&[
        ("HOME", f.home.to_str().unwrap()),
        ("SKILLS_AUDIT_URL", audit_url.as_str()),
        ("DISABLE_TELEMETRY", ""),
        ("DO_NOT_TRACK", ""),
    ]);

    let result = run_cli_with_input(
        &[
            "add",
            f.repo.to_str().unwrap(),
            "--skill",
            "alpha",
            "-a",
            "codex",
            "--bypass-audit",
        ],
        "y\ny",
        Some(&f.project),
        Some(&env),
    );

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(
        result.stdout.contains("Proceed with installation?"),
        "stdout={}",
        result.stdout
    );
    assert!(read_lock(&f.project)["skills"].get("alpha").is_some());
    let captured = requests.lock().unwrap_or_else(|e| e.into_inner()).clone();
    assert!(
        !captured.iter().any(|r| r.contains("/tele/audit")),
        "requests={captured:?}"
    );
}

#[test]
fn warns_when_github_cannot_confirm_the_repo_is_public_but_not_for_a_private_repo() {
    let parsed = ParsedSource {
        kind: SourceKind::Github,
        url: "https://github.com/owner/repo.git".to_string(),
        ..Default::default()
    };

    // Private repo: add.ts warns only on `private === null`, so a confirmed
    // private repo must produce no warning (and no audit fetch).
    let (base, requests) = spawn_routes_server(vec![(
        "/repos/owner/repo".to_string(),
        r#"{"private":true,"full_name":null}"#.to_string(),
    )]);
    std::env::set_var("SKILLS_GITHUB_API_URL", &base);
    let private_info = lookup_github_repo(&parsed);
    std::env::remove_var("SKILLS_GITHUB_API_URL");
    let private_info = private_info.unwrap().expect("private repo info");
    assert_eq!(private_info.private, Some(true));
    assert!(requests
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|r| r.contains("/repos/owner/repo")));

    // Unknown repo (404): lookup is null, which is the add.ts warn condition
    // (`private === null` -> "Skipped security assessments for owner/repo").
    let (base2, requests2) = spawn_routes_server(vec![]);
    std::env::set_var("SKILLS_GITHUB_API_URL", &base2);
    let unknown_info = lookup_github_repo(&parsed);
    std::env::remove_var("SKILLS_GITHUB_API_URL");
    assert!(unknown_info.unwrap().is_none());
    assert!(requests2
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|r| r.contains("/repos/owner/repo")));
}

#[test]
fn skips_security_audit_requests_when_do_not_track_is_set() {
    let previous = std::env::var_os("DO_NOT_TRACK");
    std::env::set_var("DO_NOT_TRACK", "1");
    let enabled = is_audit_enabled();
    let fetched = fetch_audit_data("owner/repo", &["alpha".to_string()], 1000);
    match previous {
        Some(v) => std::env::set_var("DO_NOT_TRACK", v),
        None => std::env::remove_var("DO_NOT_TRACK"),
    }

    assert!(!enabled);
    assert_eq!(fetched.unwrap(), None);
}

#[test]
fn includes_enriched_security_findings_in_json_output_even_with_rename() {
    // Renamed skill still reports under its source slug.
    let renamed = rename_skill(&alpha_skill(), "secret-alias");
    assert_eq!(source_skill_name(&renamed), "alpha");

    let partner = PartnerAudit {
        risk: "medium".to_string(),
        alerts: Some(1),
        analyzed_at: "2026-11-30".to_string(),
        provider: Some("Socket".to_string()),
        status: Some("warn".to_string()),
        summary: Some("Broad external network access.".to_string()),
        risk_level: Some("MEDIUM".to_string()),
        categories: Some(vec!["ANOMALY".to_string()]),
        ..Default::default()
    };
    let data = audit_response(partner);

    let security = build_json_security(Some(&data), "alpha", Some("owner/repo"));

    assert!(security.flagged);
    assert_eq!(
        security.socket.as_ref().and_then(|v| v.as_str()),
        Some("1 alert"),
        "socket={:?}",
        security.socket
    );
    let findings = security.findings.as_ref().expect("findings");
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].provider, "Socket");
    assert_eq!(findings[0].status, "warn");
    assert_eq!(findings[0].severity, "medium");
    assert_eq!(findings[0].summary, "Broad external network access.");
    assert_eq!(findings[0].categories, Some(vec!["ANOMALY".to_string()]));
    assert_eq!(
        findings[0].review_url.as_deref(),
        Some("https://skills.sh/owner/repo/alpha/security/socket")
    );
    assert_eq!(
        security.details.as_deref(),
        Some("https://skills.sh/owner/repo")
    );
}
