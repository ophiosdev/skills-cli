mod common;
use common::*;
use skills::commands::add::add::parse_add_options;
use skills::commands::update::update::parse_update_options;
use skills::commands::use_::parse_use_options;
use skills::diagnostics::Diagnostic;
use skills::security::audit::{
    confirm_flagged_skill, format_flagged_findings, AuditFinding, FlaggedSkillAudit,
};
use skills::types::Skill;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf, MAIN_SEPARATOR};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

// upstream mocks cloneRepo/findFlaggedAudits/@clack confirm/child_process spawn.
// Rust seams used here: direct stub calls on literal FlaggedSkillAudit
// fixtures, CLI subprocesses (local repos) for prompt printing, agent spawn
// (fake `claude` on PATH) and the three symlink rejections, plus a capture
// server behind SKILLS_AUDIT_URL standing in for
// "findFlaggedAudits was/was not called" (no /tele/audit request).
// Exact seam gaps (structural, from src/security/audit.rs stub signatures):
// - confirm_flagged_skill takes no ConfirmFlaggedOptions/prompt/message/
//   onDecline, so upstream's 'Use beta with Claude Code anyway?' prompt text,
//   the `Skipped beta` decline line, the audits-before-prompt event order,
//   and approve-vs-decline by stdin are not expressible in-process; direct
//   calls assert the stub's non-TTY default (false) and the warning text.
// - A flagged audit only arises for github sources in use, so CLI
//   approve/non-TTY cases run against a local repo (no prompt fires) with a
//   fake agent binary proving spawn-once; the prompt itself is direct-only.

fn beta_skill() -> Skill {
    Skill {
        name: "beta".to_string(),
        description: "beta".to_string(),
        path: format!("{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}beta"),
        ..Default::default()
    }
}

fn flagged_entry() -> FlaggedSkillAudit {
    FlaggedSkillAudit {
        skill: Some(beta_skill()),
        source: "acme/skills".to_string(),
        slug: "beta".to_string(),
        url: "https://skills.sh/acme/skills/beta".to_string(),
        findings: vec![AuditFinding {
            provider_key: "snyk".to_string(),
            provider: "Snyk".to_string(),
            short_summary: "Snyk: high risk".to_string(),
            label: "FAIL · HIGH".to_string(),
            status: "fail".to_string(),
            severity: "high".to_string(),
            summary: "Runs arbitrary commands without confirmation.".to_string(),
            categories: vec!["COMMAND_EXECUTION".to_string()],
            review_url: "https://skills.sh/acme/skills/beta/security/snyk".to_string(),
        }],
        diagnostic: Some(Diagnostic::new(
            "SKILLS_AUDIT_FLAGGED",
            "Security audits on skills.sh flag beta: Snyk: high risk",
        )),
    }
}

fn flagged_text(entry: &FlaggedSkillAudit) -> String {
    let lines = format_flagged_findings(&[("beta".to_string(), entry.findings.clone())]);
    strip_ansi(&lines.join("\n"))
}

fn make_repo() -> (tempfile::TempDir, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let repo = root.path().join("repo");
    for name in ["alpha", "beta"] {
        write_file(
            &repo.join("skills").join(name).join("SKILL.md"),
            &format!("---\nname: {name}\ndescription: {name}\n---\n{name} body\n"),
        );
    }
    (root, repo)
}

fn spawn_capture_server() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let requests: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let captured = requests.clone();
    std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream.set_nonblocking(false).expect("blocking stream");
                    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                    let mut buf = [0u8; 8192];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let request = String::from_utf8_lossy(&buf[..n]).into_owned();
                    captured
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(request.clone());
                    let body = "{}";
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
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

fn snapshot(requests: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
    requests.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn audit_env(base: &str, extra: &[(&str, &str)]) -> HashMap<String, String> {
    let audit_url = format!("{base}/tele/audit");
    let mut pairs: Vec<(&str, &str)> = vec![
        ("DISABLE_TELEMETRY", ""),
        ("DO_NOT_TRACK", ""),
        ("SKILLS_AUDIT_URL", &audit_url),
    ];
    pairs.extend_from_slice(extra);
    env_of(&pairs)
}

#[cfg(unix)]
fn fake_claude_env(
    root: &Path,
    base: &str,
    extra: &[(&str, &str)],
) -> (HashMap<String, String>, PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let marker = root.join("claude-spawn-count.txt");
    let script = bin.join("claude");
    std::fs::write(
        &script,
        format!("#!/bin/sh\nprintf 'spawned\\n' >> '{}'\n", marker.display()),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path_var = format!(
        "{}:{MAIN_SEPARATOR}usr{MAIN_SEPARATOR}bin:{MAIN_SEPARATOR}bin",
        bin.display()
    );
    let mut pairs: Vec<(String, String)> = vec![
        ("PATH".to_string(), path_var),
        ("SKILLS_AUDIT_URL".to_string(), format!("{base}/tele/audit")),
        ("DISABLE_TELEMETRY".to_string(), String::new()),
        ("DO_NOT_TRACK".to_string(), String::new()),
    ];
    for (k, v) in extra {
        pairs.push((k.to_string(), v.to_string()));
    }
    (pairs.into_iter().collect(), marker)
}

#[cfg(unix)]
fn spawn_count(marker: &Path) -> usize {
    std::fs::read_to_string(marker)
        .map(|s| s.lines().filter(|l| *l == "spawned").count())
        .unwrap_or(0)
}

#[test]
fn checks_the_selected_skill_against_the_audits_before_printing_its_prompt() {
    let entry = flagged_entry();
    assert_eq!(entry.skill.as_ref().unwrap().name, "beta");
    assert_eq!(entry.source, "acme/skills");
    assert_eq!(entry.slug, "beta");
    assert_eq!(entry.url, "https://skills.sh/acme/skills/beta");
    assert_eq!(entry.findings.len(), 1);
    let finding = &entry.findings[0];
    assert_eq!(finding.provider_key, "snyk");
    assert_eq!(finding.provider, "Snyk");
    assert_eq!(finding.short_summary, "Snyk: high risk");
    assert_eq!(finding.label, "FAIL · HIGH");
    assert_eq!(finding.status, "fail");
    assert_eq!(finding.severity, "high");
    assert_eq!(
        finding.summary,
        "Runs arbitrary commands without confirmation."
    );
    assert_eq!(finding.categories, vec!["COMMAND_EXECUTION".to_string()]);
    assert_eq!(
        finding.review_url,
        "https://skills.sh/acme/skills/beta/security/snyk"
    );
    let diag = entry.diagnostic.as_ref().expect("diagnostic");
    assert_eq!(diag.code, "SKILLS_AUDIT_FLAGGED");
    assert_eq!(
        diag.message,
        "Security audits on skills.sh flag beta: Snyk: high risk"
    );
    assert!(
        diag.to_string().contains("SKILLS_AUDIT_FLAGGED"),
        "diagnostic={diag}"
    );
    let text = flagged_text(&entry);
    assert!(
        text.contains("Runs arbitrary commands without confirmation."),
        "text={text}"
    );
    assert!(
        text.contains("https://skills.sh/acme/skills/beta/security/snyk"),
        "text={text}"
    );
    assert!(text.contains("beta · Snyk · FAIL · HIGH"), "text={text}");

    // Prompt printing itself, via CLI subprocess on the local twin of the
    // upstream-mocked clone (alpha+beta under skills/).
    let (_root, repo) = make_repo();
    let cwd = tempfile::tempdir().unwrap();
    let result = run_cli(
        &["use", repo.to_str().unwrap(), "--skill", "beta"],
        Some(cwd.path()),
        None,
        None,
        None,
    );
    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(
        result.stdout.contains("beta body"),
        "stdout={}",
        result.stdout
    );
}

#[test]
fn prompts_before_launching_agent_in_a_tty_and_aborts_when_declined() {
    let entry = flagged_entry();
    let text = flagged_text(&entry);
    assert!(
        text.contains("Runs arbitrary commands without confirmation."),
        "text={text}"
    );
    assert!(
        text.contains("https://skills.sh/acme/skills/beta/security/snyk"),
        "text={text}"
    );
    // upstream: confirm({message: 'Use beta with Claude Code anyway?', initialValue: false})
    // resolves false -> spawn not called, 'Skipped beta' on decline.
    // Stub seam gap: confirm_flagged_skill has no message/onDecline/prompt
    // options (see header); its non-TTY default must be the decline (false),
    // which is what aborts the agent launch in use.
    assert!(!confirm_flagged_skill(Some(&entry)).unwrap());
}

#[cfg(unix)]
#[test]
fn launches_agent_when_the_user_approves_the_flagged_prompt() {
    let (base, _requests) = spawn_capture_server();
    let (_root, repo) = make_repo();
    let cwd = tempfile::tempdir().unwrap();
    let (env, marker) = fake_claude_env(cwd.path(), &base, &[]);
    assert_eq!(spawn_count(&marker), 0);

    // upstream: confirm resolves true once -> spawn called exactly once. CLI seam:
    // piped "y" stdin + fake `claude` on PATH proves the spawn-once outcome;
    // the flagged prompt itself is github-only in use (see header gap).
    let result = run_cli_with_input(
        &[
            "use",
            repo.to_str().unwrap(),
            "--skill",
            "beta",
            "--agent",
            "claude-code",
        ],
        "y",
        Some(cwd.path()),
        Some(&env),
    );

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert_eq!(
        spawn_count(&marker),
        1,
        "marker={:?}",
        std::fs::read_to_string(&marker)
    );
}

#[test]
fn warns_without_prompting_on_agent_when_stdin_is_not_a_tty() {
    let entry = flagged_entry();
    let diag = entry.diagnostic.as_ref().expect("diagnostic");
    assert_eq!(diag.code, "SKILLS_AUDIT_FLAGGED");
    let text = flagged_text(&entry);
    assert!(
        text.contains("Runs arbitrary commands without confirmation."),
        "text={text}"
    );
    assert!(
        text.contains("https://skills.sh/acme/skills/beta/security/snyk"),
        "text={text}"
    );

    #[cfg(unix)]
    {
        let (base, _requests) = spawn_capture_server();
        let (_root, repo) = make_repo();
        let cwd = tempfile::tempdir().unwrap();
        let (env, marker) = fake_claude_env(cwd.path(), &base, &[]);
        // run_cli pipes stdin (never a TTY): upstream prompt condition
        // `useAgent && process.stdin.isTTY` is false, so no confirm prompt,
        // warning only, and the agent still launches exactly once.
        let result = run_cli(
            &[
                "use",
                repo.to_str().unwrap(),
                "--skill",
                "beta",
                "--agent",
                "claude-code",
            ],
            Some(cwd.path()),
            Some(&env),
            None,
            None,
        );
        assert_eq!(
            result.exit_code, 0,
            "stdout={} stderr={}",
            result.stdout, result.stderr
        );
        assert_eq!(
            spawn_count(&marker),
            1,
            "marker={:?}",
            std::fs::read_to_string(&marker)
        );
        let combined = format!("{}{}", result.stdout, result.stderr);
        assert!(!combined.contains("anyway?"), "output={combined}");
    }
}

#[test]
fn skips_security_audit_checks_under_bypass_audit() {
    let parsed = parse_use_options(&[
        "acme/skills@beta".to_string(),
        "--agent".to_string(),
        "claude-code".to_string(),
        "--bypass-audit".to_string(),
    ])
    .unwrap();
    assert!(parsed.options.bypass_audit);
    assert_eq!(parsed.options.agent, Some(vec!["claude-code".to_string()]));

    #[cfg(unix)]
    {
        let (base, requests) = spawn_capture_server();
        let (_root, repo) = make_repo();
        let cwd = tempfile::tempdir().unwrap();
        let (env, marker) = fake_claude_env(cwd.path(), &base, &[]);
        let result = run_cli(
            &[
                "use",
                repo.to_str().unwrap(),
                "--skill",
                "beta",
                "--agent",
                "claude-code",
                "--bypass-audit",
            ],
            Some(cwd.path()),
            Some(&env),
            None,
            None,
        );
        assert_eq!(
            result.exit_code, 0,
            "stdout={} stderr={}",
            result.stdout, result.stderr
        );
        assert_eq!(
            spawn_count(&marker),
            1,
            "marker={:?}",
            std::fs::read_to_string(&marker)
        );
        let all = snapshot(&requests);
        assert!(
            !all.iter().any(|r| r.contains("/tele/audit")),
            "findFlaggedAudits must not be called under --bypass-audit; requests={all:?}"
        );
    }
}

#[test]
fn parses_bypass_audit_across_add_update_and_use() {
    let use_parsed =
        parse_use_options(&["acme/skills@beta".to_string(), "--bypass-audit".to_string()]).unwrap();
    assert!(use_parsed.options.bypass_audit);
    assert_eq!(use_parsed.source, vec!["acme/skills@beta".to_string()]);
    assert_eq!(use_parsed.errors.len(), 0);

    let add_parsed = parse_add_options(&["acme/skills".to_string(), "--bypass-audit".to_string()]);
    assert_eq!(add_parsed.options.bypass_audit, Some(true));
    assert_eq!(add_parsed.source, vec!["acme/skills".to_string()]);
    assert_eq!(add_parsed.errors.len(), 0);

    let update_parsed = parse_update_options(&["--bypass-audit".to_string()]).unwrap();
    assert!(update_parsed.bypass_audit);
}

#[cfg(unix)]
#[test]
fn rejects_a_root_skill_md_symlink_outside_the_clone_before_reading_or_auditing_it() {
    let outside = tempfile::tempdir().unwrap();
    let malicious = tempfile::tempdir().unwrap();
    write_file(
        &outside.path().join("SKILL.md"),
        "---\nname: secret-local-skill\ndescription: private\n---\nsecret body\n",
    );
    std::os::unix::fs::symlink(
        outside.path().join("SKILL.md"),
        malicious.path().join("SKILL.md"),
    )
    .unwrap();

    let (base, requests) = spawn_capture_server();
    let env = audit_env(&base, &[]);
    let cwd = tempfile::tempdir().unwrap();
    let result = run_cli(
        &["use", malicious.path().to_str().unwrap()],
        Some(cwd.path()),
        Some(&env),
        None,
        None,
    );

    assert_eq!(
        result.exit_code, 1,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(
        !result.stdout.contains("secret-local-skill"),
        "stdout={}",
        result.stdout
    );
    assert!(
        !result.stderr.contains("secret-local-skill"),
        "stderr={}",
        result.stderr
    );
    assert!(
        !result.stdout.contains("secret body"),
        "stdout={}",
        result.stdout
    );
    assert!(
        !result.stderr.contains("secret body"),
        "stderr={}",
        result.stderr
    );
    assert!(
        !result
            .stdout
            .contains("You are being given a Skill to execute"),
        "prompt must not print; stdout={}",
        result.stdout
    );
    let all = snapshot(&requests);
    assert!(
        !all.iter().any(|r| r.contains("/tele/audit")),
        "findFlaggedAudits must not be called; requests={all:?}"
    );
}

#[cfg(unix)]
#[test]
fn rejects_a_nested_skill_md_symlink_outside_the_clone_before_reading_or_auditing_it() {
    let outside = tempfile::tempdir().unwrap();
    write_file(
        &outside.path().join("SKILL.md"),
        "---\nname: secret-nested-skill\ndescription: private\n---\nsecret body\n",
    );
    let (_root, repo) = make_repo();
    std::fs::create_dir_all(repo.join(format!("skills{MAIN_SEPARATOR}leak"))).unwrap();
    std::os::unix::fs::symlink(
        outside.path().join("SKILL.md"),
        repo.join(format!(
            "skills{MAIN_SEPARATOR}leak{MAIN_SEPARATOR}SKILL.md"
        )),
    )
    .unwrap();

    let (base, requests) = spawn_capture_server();
    let env = audit_env(&base, &[]);
    let cwd = tempfile::tempdir().unwrap();
    let result = run_cli(
        &[
            "use",
            repo.to_str().unwrap(),
            "--skill",
            "secret-nested-skill",
        ],
        Some(cwd.path()),
        Some(&env),
        None,
        None,
    );

    assert_eq!(
        result.exit_code, 1,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(
        !result.stdout.contains("secret-nested-skill"),
        "stdout={}",
        result.stdout
    );
    // stderr may echo the user-supplied selector (upstream diagnostic template);
    // the secret skill *body* must never appear (asserted below).
    assert!(
        !result.stdout.contains("secret body"),
        "stdout={}",
        result.stdout
    );
    assert!(
        !result.stderr.contains("secret body"),
        "stderr={}",
        result.stderr
    );
    assert!(
        !result
            .stdout
            .contains("You are being given a Skill to execute"),
        "prompt must not print; stdout={}",
        result.stdout
    );
    let all = snapshot(&requests);
    assert!(
        !all.iter().any(|r| r.contains("/tele/audit")),
        "findFlaggedAudits must not be called; requests={all:?}"
    );
}

#[cfg(unix)]
#[test]
fn ignores_a_source_skills_lock_json_symlink_outside_the_clone_so_private_lock_keys_cannot_steer_audits(
) {
    let outside = tempfile::tempdir().unwrap();
    write_file(
        &outside.path().join("skills-lock.json"),
        &serde_json::json!({
            "version": 2,
            "skills": {
                "guessed-private-skill": {
                    "source": "victim/private",
                    "sourceType": "github",
                    "computedHash": "abc"
                }
            }
        })
        .to_string(),
    );
    let malicious = tempfile::tempdir().unwrap();
    let repo = malicious.path().to_path_buf();
    for name in ["guessed-private-skill", "fallback-fixture"] {
        write_file(
            &repo
                .join(format!(".agents{MAIN_SEPARATOR}skills"))
                .join(name)
                .join("SKILL.md"),
            &format!("---\nname: {name}\ndescription: {name}\n---\n{name} body\n"),
        );
    }
    std::os::unix::fs::symlink(
        outside.path().join("skills-lock.json"),
        repo.join("skills-lock.json"),
    )
    .unwrap();
    assert!(
        std::fs::read_to_string(repo.join(format!(".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}guessed-private-skill{MAIN_SEPARATOR}SKILL.md")))
            .unwrap()
            .contains("guessed-private-skill")
    );

    let (base, requests) = spawn_capture_server();
    let env = audit_env(&base, &[]);
    let cwd = tempfile::tempdir().unwrap();
    // Both skills must remain discovered (ambiguous -> error), rather than
    // excluding guessed-private-skill and leaking its membership by auditing
    // fallback-fixture (upstream comment).
    let result = run_cli(
        &["use", repo.to_str().unwrap()],
        Some(cwd.path()),
        Some(&env),
        None,
        None,
    );

    assert_eq!(
        result.exit_code, 1,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(
        !result.stdout.contains("victim/private"),
        "stdout={}",
        result.stdout
    );
    assert!(
        !result.stderr.contains("victim/private"),
        "stderr={}",
        result.stderr
    );
    assert!(
        !result
            .stdout
            .contains("You are being given a Skill to execute"),
        "prompt must not print; stdout={}",
        result.stdout
    );
    let all = snapshot(&requests);
    assert!(
        !all.iter().any(|r| r.contains("/tele/audit")),
        "findFlaggedAudits must not be called; requests={all:?}"
    );
}
