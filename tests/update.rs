//!
//! upstream has 71 plain `it` cases plus 2 `it.each` blocks (2 cases each) = 75
//! executable cases across describes updateProjectSkills (incl. flagged-audit
//! nested describe), updateGlobalSkills (incl. cannot-be-checked nested
//! describe), runUpdate exit status, check, tips for --prune/--discover,
//! skillPath casing self-healing, and parseUpdateOptions.
//!
//! Mock-only upstream areas with NO Rust seam in this subprocess harness — documented
//! here, deliberately NOT faked with placeholder assertions:
//! - Security-audit flagged updates (project x5, global x1): upstream mocks
//!   `findFlaggedAudits` and answers the `p.confirm` "Install the update for
//!   ... anyway?" prompt. There is no seam to inject a flagged audit into the
//!   CLI subprocess, and the skills.sh audit endpoint is not a local fixture.
//!   Only the portable `--bypass-audit` parse flag and a behavioural
//!   bypass-installs test are ported.
//! - `p.confirm` TTY deletion prompts: prompt-to-remove (project), prompt-
//!   to-remove (global), and the interactive prune-tip declined/confirmed
//!   cases. `run_cli` stdin is a pipe (non-TTY), exactly like the upstream
//!   isTTY=false cases, so only the non-interactive equivalents can run.
//! - Hardcoded `api.github.com` GitHub Trees API mocks (`fetchRepoTree`):
//!   plugin-skill-in-tree, per-ref trees, casing-heal tree assertions,
//!   tree-based --discover tips, and tree-hash-only update checks. The Rust
//!   blob stub has no `SKILLS_GITHUB_API_URL` seam yet (see report), so these
//!   are ported via their clone-path equivalents (file:// git fixtures whose
//!   observable lock/file outcomes match); internal mock assertions such as
//!   "cloneRepo was not called" have no seam and are not ported. GitHub-source
//!   CLI tests point `SKILLS_GITHUB_API_URL` at a local TcpListener 404 server
//!   so that, once the seam exists, the Trees attempt fails locally and the
//!   clone fallback under test is deterministic; without the seam the real
//!   API 404 for these fictional repos reaches the same fallback.
//! - Mocked install-target failure (`cursor: EACCES`), fetch-batching and
//!   audit-before-install ordering internals: no subprocess seam. Failure /
//!   exit-code behaviour is covered for real via clone-failure fixtures.
//!
//! Stub shapes assumed (see report for the central change list):
//! `commands::update::source::build_*` return `Option<String>` (already the
//! stub shape; those helpers are ported in tests/src_commands_update_source.rs
//! and not duplicated here), `prune::PruneLockEntry` still lacks the upstream
//! computedHash/commit/skillName fields, so the prune literals that require
//! them (local source, missing source/path/commit, renamed) cannot be
//! constructed purely yet — only the four literals reachable with the current
//! struct are asserted below.

mod common;
use common::*;
use skills::commands::add::targets::skip_agents_without_global_dir;
use skills::commands::update::prune::{prune_skip_reason, PruneLockEntry};
use skills::commands::update::update::{
    get_install_source, get_skip_reason, has_project_skills, matches_skill_filter,
    parse_update_options, resolve_update_scope, SkippedSkill, UpdateCheckOptions, UpdateScope,
};
use skills::lock::global::SkillLockEntry;
use skills::lock::local::{compute_skill_file_hash, compute_skill_folder_hash};
use skills::types::AgentType;
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf, MAIN_SEPARATOR};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

// ---------------------------------------------------------------------------
// Local GitHub API stub: 404 for every path, so a GitHub-source update falls
// back to cloning (the upstream "authenticated API access unavailable" case).
// ---------------------------------------------------------------------------

struct Api404 {
    base: String,
    shutdown: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

fn start_api_404() -> Api404 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind api stub");
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let shutdown = Arc::new(AtomicBool::new(false));
    let thread_shutdown = shutdown.clone();
    let handle = std::thread::spawn(move || loop {
        if thread_shutdown.load(Ordering::Relaxed) {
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
                            if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                                break;
                            }
                        }
                    }
                }
                let body = "{\"message\":\"Not Found\"}";
                let resp = format!(
                    "HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => std::thread::sleep(Duration::from_millis(10)),
        }
    });
    Api404 {
        base,
        shutdown,
        handle: Some(handle),
    }
}

impl Drop for Api404 {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

// ---------------------------------------------------------------------------
// Fixture: one git repo (file:// source), one project dir, one home dir.
// ---------------------------------------------------------------------------

fn skill_content(name: &str, version: &str) -> String {
    format!("---\nname: {name}\ndescription: {name}\n---\n{version}\n")
}

fn file_url(path: &Path) -> String {
    // Forward slashes only: backslash file URLs are ambiguous by design
    // (upstream pathToFileURL form), unlike raw Windows path displays.
    let text = path.display().to_string().replace('\\', "/");
    if text.starts_with('/') {
        format!("file://{text}")
    } else {
        format!("file:///{text}")
    }
}

fn ok(r: &CliResult) {
    assert_eq!(r.exit_code, 0, "stdout={} stderr={}", r.stdout, r.stderr);
}

fn combined(r: &CliResult) -> String {
    format!("{}{}", r.stdout, r.stderr)
}

struct Fx {
    _root: tempfile::TempDir,
    project: PathBuf,
    home: PathBuf,
    repo: PathBuf,
    url: String,
}

impl Fx {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("tempdir");
        let root_path = root.path().to_path_buf();
        let project = root_path.join("project");
        let home = root_path.join("home");
        let repo = root_path.join("repo");
        fs::create_dir_all(&repo).unwrap();
        fs::create_dir_all(project.join(".claude")).unwrap();
        fs::create_dir_all(home.join(".claude")).unwrap();
        let fx = Self {
            url: file_url(&repo),
            _root: root,
            project,
            home,
            repo,
        };
        fx.git(&["init", "-q"]);
        fx
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .current_dir(&self.repo)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn skill(&self, rel_dir: &str, name: &str, version: &str) {
        self.skill_file(rel_dir, "SKILL.md", name, version);
    }

    fn skill_file(&self, rel_dir: &str, file_name: &str, name: &str, version: &str) {
        write_file(
            &self.repo.join(rel_dir).join(file_name),
            &skill_content(name, version),
        );
    }

    fn commit(&self, message: &str) {
        self.git(&["add", "."]);
        self.git(&["commit", "-q", "-m", message]);
    }

    fn head(&self) -> String {
        self.git(&["rev-parse", "HEAD"])
    }

    fn tree_hash(&self, rel_dir: &str) -> String {
        self.git(&["rev-parse", &format!("HEAD:{rel_dir}")])
    }

    fn folder_hash(&self, rel_dir: &str) -> String {
        compute_skill_folder_hash(&self.repo.join(rel_dir)).unwrap()
    }

    fn home_env(&self) -> HashMap<String, String> {
        env_of(&[("HOME", self.home.to_str().unwrap())])
    }

    /// Map `remote` onto the file:// repo so a locked https/ssh-shaped source
    /// clones locally (the GIT_CONFIG insteadOf pattern from sibling tests).
    fn redirect_env(&self, remote: &str) -> HashMap<String, String> {
        let key = format!("url.{}.insteadOf", self.url);
        let mut m = self.home_env();
        m.insert("GIT_CONFIG_COUNT".into(), "1".into());
        m.insert("GIT_CONFIG_KEY_0".into(), key);
        m.insert("GIT_CONFIG_VALUE_0".into(), remote.to_string());
        m
    }

    fn github_env(&self, remote: &str, api: &Api404) -> HashMap<String, String> {
        let mut m = self.redirect_env(remote);
        m.insert("SKILLS_GITHUB_API_URL".into(), api.base.clone());
        m
    }

    fn cli(&self, args: &[&str]) -> CliResult {
        let env = self.home_env();
        run_cli(args, Some(&self.project), Some(&env), None, None)
    }

    fn cli_env(&self, args: &[&str], env: &HashMap<String, String>) -> CliResult {
        run_cli(args, Some(&self.project), Some(env), None, None)
    }

    fn add_project(&self, skill: &str) {
        self.add_project_extra(skill, &[]);
    }

    fn add_project_extra(&self, skill: &str, extra: &[&str]) {
        let mut a = vec![
            "add",
            self.url.as_str(),
            "--skill",
            skill,
            "-a",
            "claude-code",
        ];
        a.extend_from_slice(extra);
        a.push("-y");
        ok(&run_cli(&a, Some(&self.project), None, None, None));
    }

    fn add_global(&self, skill: &str) {
        self.add_global_extra(skill, &[]);
    }

    fn add_global_extra(&self, skill: &str, extra: &[&str]) {
        let env = self.home_env();
        let mut a = vec![
            "add",
            self.url.as_str(),
            "--skill",
            skill,
            "-g",
            "-a",
            "claude-code",
        ];
        a.extend_from_slice(extra);
        a.push("-y");
        ok(&run_cli(&a, Some(&self.project), Some(&env), None, None));
    }

    fn project_lock(&self) -> serde_json::Value {
        serde_json::from_str(&fs::read_to_string(self.project.join("skills-lock.json")).unwrap())
            .unwrap()
    }

    fn write_project_lock(&self, lock: &serde_json::Value) {
        write_file(&self.project.join("skills-lock.json"), &lock.to_string());
    }

    fn global_lock_path(&self) -> PathBuf {
        self.home
            .join(".local")
            .join("state")
            .join("skills")
            .join(".skill-lock.json")
    }

    fn global_lock(&self) -> serde_json::Value {
        serde_json::from_str(&fs::read_to_string(self.global_lock_path()).unwrap()).unwrap()
    }

    fn write_global_lock(&self, lock: &serde_json::Value) {
        write_file(&self.global_lock_path(), &lock.to_string());
    }

    fn craft_project_installed(&self, name: &str, frontmatter: &str, version: &str) {
        write_file(
            &self
                .project
                .join(format!(".claude{MAIN_SEPARATOR}skills"))
                .join(name)
                .join("SKILL.md"),
            &skill_content(frontmatter, version),
        );
    }

    fn craft_global_installed(&self, name: &str, frontmatter: &str, version: &str) {
        write_file(
            &self
                .home
                .join(format!(".agents{MAIN_SEPARATOR}skills"))
                .join(name)
                .join("SKILL.md"),
            &skill_content(frontmatter, version),
        );
    }

    fn remove_global_installed(&self, name: &str) {
        for base in [
            format!(".agents{MAIN_SEPARATOR}skills"),
            format!(".claude{MAIN_SEPARATOR}skills"),
        ] {
            let dir = self.home.join(base).join(name);
            if dir.exists() {
                fs::remove_dir_all(dir).unwrap();
            }
        }
    }

    fn project_installed(&self, name: &str) -> String {
        fs::read_to_string(
            self.project
                .join(format!(".claude{MAIN_SEPARATOR}skills"))
                .join(name)
                .join("SKILL.md"),
        )
        .unwrap()
    }

    fn global_installed(&self, name: &str) -> String {
        // `add -g -a claude-code` installs a copy in the agent dir (no canonical
        // copy, same as upstream copy mode); crafted canonical installs live in
        // ~/.agents/skills. Accept either location, canonical first.
        self.global_installed_any(name)
    }

    fn global_installed_any(&self, name: &str) -> String {
        for base in [
            format!(".agents{MAIN_SEPARATOR}skills"),
            format!(".claude{MAIN_SEPARATOR}skills"),
        ] {
            for file in ["SKILL.md", "skill.md"] {
                let p = self.home.join(&base).join(name).join(file);
                if p.exists() {
                    return fs::read_to_string(p).unwrap();
                }
            }
        }
        panic!("no installed global skill {name}");
    }
}

fn p_entry(
    source: &str,
    source_url: Option<&str>,
    source_type: &str,
    skill_path: &str,
    hash: &str,
) -> serde_json::Value {
    let mut e = serde_json::json!({
        "source": source,
        "sourceType": source_type,
        "skillPath": skill_path,
        "computedHash": hash,
    });
    if let Some(u) = source_url {
        e["sourceUrl"] = serde_json::json!(u);
    }
    e
}

fn g_entry(
    source: &str,
    source_url: Option<&str>,
    source_type: &str,
    skill_path: &str,
    hash: &str,
) -> serde_json::Value {
    let mut e = serde_json::json!({
        "source": source,
        "sourceType": source_type,
        "skillPath": skill_path,
        "skillFolderHash": hash,
        "installedAt": "",
        "updatedAt": "",
    });
    if let Some(u) = source_url {
        e["sourceUrl"] = serde_json::json!(u);
    }
    e
}

// ---------------------------------------------------------------------------
// Pure helpers: parseUpdateOptions (upstream describe parseUpdateOptions + flags)
// ---------------------------------------------------------------------------

fn args(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn parse_rejects_unknown_long_option() {
    let error = parse_update_options(&args(&["--dry-run"])).unwrap_err();
    assert_eq!(error.message, "Unknown option: --dry-run");
}

#[test]
fn parse_rejects_unknown_short_option() {
    let error = parse_update_options(&args(&["-z"])).unwrap_err();
    assert_eq!(error.message, "Unknown option: -z");
}

#[test]
fn parse_accepts_documented_scope_flags_and_skill_names_literal() {
    // upstream literal: parseUpdateOptions(['-g', '-y', 'alpha'])
    assert_eq!(
        parse_update_options(&args(&["-g", "-y", "alpha"])).unwrap(),
        UpdateCheckOptions {
            global: true,
            yes: true,
            skills: vec!["alpha".into()],
            ..Default::default()
        }
    );
}

#[test]
fn parse_accepts_all_documented_long_flags() {
    assert_eq!(
        parse_update_options(&args(&[
            "--global",
            "--project",
            "--yes",
            "--prune",
            "--discover",
            "--bypass-audit",
            "--audit",
            "--no-config",
            "--source",
            "owner/repo",
            "alpha",
            "beta",
        ]))
        .unwrap(),
        UpdateCheckOptions {
            global: true,
            project: true,
            yes: true,
            prune: true,
            discover: true,
            bypass_audit: true,
            audit: true,
            no_config: true,
            source: Some("owner/repo".into()),
            skills: vec!["alpha".into(), "beta".into()],
            ..Default::default()
        }
    );
    // Each long flag alone sets only its own field.
    for (flag, check) in [
        ("--prune", "prune"),
        ("--discover", "discover"),
        ("--bypass-audit", "bypass_audit"),
        ("--audit", "audit"),
        ("--no-config", "no_config"),
    ] {
        let o = parse_update_options(&args(&[flag])).unwrap();
        let set = [
            o.global,
            o.project,
            o.yes,
            o.prune,
            o.discover,
            o.bypass_audit,
            o.audit,
            o.no_config,
        ]
        .iter()
        .filter(|b| **b)
        .count();
        assert_eq!(
            set, 1,
            "{flag} ({check}) should set exactly one flag: {o:?}"
        );
    }
}

#[test]
fn parse_accepts_grouped_short_flags_and_repeated_booleans() {
    assert_eq!(
        parse_update_options(&args(&["-gpy"])).unwrap(),
        UpdateCheckOptions {
            global: true,
            project: true,
            yes: true,
            ..Default::default()
        }
    );
    assert!(parse_update_options(&args(&["-g", "-g"])).unwrap().global);
}

#[test]
fn parse_source_space_and_equals_forms() {
    assert_eq!(
        parse_update_options(&args(&["--source", "owner/repo"]))
            .unwrap()
            .source
            .as_deref(),
        Some("owner/repo")
    );
    assert_eq!(
        parse_update_options(&args(&["--source=owner/repo"]))
            .unwrap()
            .source
            .as_deref(),
        Some("owner/repo")
    );
}

#[test]
fn parse_rejects_duplicate_source() {
    let error = parse_update_options(&args(&["--source", "a", "--source", "b"])).unwrap_err();
    assert_eq!(error.message, "Only one --source value can be provided");
}

#[test]
fn parse_rejects_missing_source_value() {
    for a in [
        &["--source"][..],
        &["--source="][..],
        &["--source", "-g"][..],
    ] {
        let error = parse_update_options(&args(a)).unwrap_err();
        assert_eq!(error.message, "--source requires a skill source", "{a:?}");
    }
}

#[test]
fn parse_rejects_value_on_boolean_flag() {
    let error = parse_update_options(&args(&["--yes=true"])).unwrap_err();
    assert_eq!(error.message, "--yes does not take a value");
}

#[test]
fn parse_positionals_and_double_dash_terminator() {
    assert_eq!(
        parse_update_options(&args(&["alpha", "beta"]))
            .unwrap()
            .skills,
        vec!["alpha".to_string(), "beta".to_string()]
    );
    assert_eq!(
        parse_update_options(&args(&["--", "-g"])).unwrap().skills,
        vec!["-g".to_string()]
    );
    assert_eq!(
        parse_update_options(&args(&[])).unwrap(),
        UpdateCheckOptions::default()
    );
}

#[test]
fn parse_accepts_color_global_flags_without_setting_update_fields() {
    assert_eq!(
        parse_update_options(&args(&["--color", "--no-color"])).unwrap(),
        UpdateCheckOptions::default()
    );
}

// ---------------------------------------------------------------------------
// Pure helpers: resolveUpdateScope, matchesSkillFilter, hasProjectSkills
// (cwd/TTY/config-scope branches have no pure Rust seam; see report)
// ---------------------------------------------------------------------------

#[test]
fn resolve_scope_both_when_global_and_project() {
    assert_eq!(
        resolve_update_scope(&UpdateCheckOptions {
            global: true,
            project: true,
            ..Default::default()
        }),
        UpdateScope::All
    );
}

#[test]
fn resolve_scope_both_for_skill_filter_without_scope_flags() {
    assert_eq!(
        resolve_update_scope(&UpdateCheckOptions {
            skills: vec!["alpha".into()],
            ..Default::default()
        }),
        UpdateScope::All
    );
}

#[test]
fn resolve_scope_global_for_skill_filter_with_global_flag() {
    assert_eq!(
        resolve_update_scope(&UpdateCheckOptions {
            global: true,
            skills: vec!["alpha".into()],
            ..Default::default()
        }),
        UpdateScope::Global
    );
    assert_eq!(
        resolve_update_scope(&UpdateCheckOptions {
            global: true,
            ..Default::default()
        }),
        UpdateScope::Global
    );
}

#[test]
fn resolve_scope_project_for_skill_filter_with_project_flag() {
    assert_eq!(
        resolve_update_scope(&UpdateCheckOptions {
            project: true,
            skills: vec!["alpha".into()],
            ..Default::default()
        }),
        UpdateScope::Project
    );
    assert_eq!(
        resolve_update_scope(&UpdateCheckOptions {
            project: true,
            ..Default::default()
        }),
        UpdateScope::Project
    );
}

#[test]
fn matches_skill_filter_is_case_insensitive() {
    let filter = vec!["ALPHA".to_string(), "beta".to_string()];
    assert!(matches_skill_filter("alpha", Some(&filter)));
    assert!(matches_skill_filter("Alpha", Some(&filter)));
    assert!(matches_skill_filter("BETA", Some(&filter)));
    assert!(!matches_skill_filter("gamma", Some(&filter)));
    assert!(!matches_skill_filter("alp", Some(&filter)));
    assert!(!matches_skill_filter(
        "skill_a",
        Some(&["skill-a".to_string()])
    ));
    // No filter (or an empty one) matches everything.
    assert!(matches_skill_filter("anything", None));
    assert!(matches_skill_filter("anything", Some(&[])));
}

#[test]
fn has_project_skills_detects_lock_and_agents_dir() {
    let d = tempfile::tempdir().unwrap();
    assert!(!has_project_skills(Some(d.path())));
    write_file(
        &d.path().join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
        )),
        "x",
    );
    assert!(has_project_skills(Some(d.path())));
    let d2 = tempfile::tempdir().unwrap();
    write_file(&d2.path().join("skills-lock.json"), "{}");
    assert!(has_project_skills(Some(d2.path())));
    let d3 = tempfile::tempdir().unwrap();
    fs::create_dir_all(d3.path().join(format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    )))
    .unwrap();
    assert!(!has_project_skills(Some(d3.path())));
}

// ---------------------------------------------------------------------------
// Pure helpers: getSkipReason / getInstallSource (skipped listing)
// ---------------------------------------------------------------------------

fn lock_entry(source_type: &str, skill_path: Option<&str>, hash: &str) -> SkillLockEntry {
    SkillLockEntry {
        source: "owner/repo".into(),
        source_type: source_type.into(),
        skill_path: skill_path.map(|s| s.to_string()),
        skill_folder_hash: hash.into(),
        ..Default::default()
    }
}

#[test]
fn get_skip_reason_all_literal_reasons() {
    // sourceType checks come first, in this order.
    assert_eq!(
        get_skip_reason(&lock_entry("local", Some("x/SKILL.md"), "abc")).as_deref(),
        Some("Local path")
    );
    assert_eq!(
        get_skip_reason(&lock_entry("git", Some("x/SKILL.md"), "abc")).as_deref(),
        Some("Git URL")
    );
    assert_eq!(
        get_skip_reason(&lock_entry("well-known", Some("x/SKILL.md"), "abc")).as_deref(),
        Some("Well-known skill")
    );
    // A migrated pre-v3 entry has no hash but is not a private repo: the
    // missing-path check comes before the missing-hash check.
    assert_eq!(
        get_skip_reason(&lock_entry("github", None, "abc")).as_deref(),
        Some("No skill path recorded")
    );
    assert_eq!(
        get_skip_reason(&lock_entry("github", Some("x/SKILL.md"), "")).as_deref(),
        Some("Private or deleted repo")
    );
    assert_eq!(
        get_skip_reason(&lock_entry("github", Some("x/SKILL.md"), "abc")).as_deref(),
        Some("No version tracking")
    );
}

fn skipped(source_url: &str, source_type: &str, r#ref: Option<&str>) -> SkippedSkill {
    SkippedSkill {
        name: "alpha".into(),
        reason: "No skill path recorded".into(),
        source_url: source_url.into(),
        source_type: source_type.into(),
        r#ref: r#ref.map(|s| s.to_string()),
    }
}

#[test]
fn get_install_source_returns_full_url_and_ref() {
    // upstream returns the FULL sourceUrl, never an owner/repo shorthand.
    assert_eq!(
        get_install_source(&skipped(
            "https://github.com/owner/repo.git",
            "github",
            None
        )),
        "https://github.com/owner/repo.git"
    );
    assert_eq!(
        get_install_source(&skipped(
            "https://github.com/owner/repo.git",
            "github",
            Some("feature/install")
        )),
        "https://github.com/owner/repo.git#feature/install"
    );
    assert_eq!(
        get_install_source(&skipped(
            "https://gitlab.example.com/acme/skills.git",
            "git",
            None
        )),
        "https://gitlab.example.com/acme/skills.git"
    );
}

#[test]
fn get_install_source_splits_well_known_url() {
    assert_eq!(
        get_install_source(&skipped(
            "https://example.com/.well-known/agent-skills/alpha/SKILL.md",
            "well-known",
            None
        )),
        "https://example.com"
    );
    assert_eq!(
        get_install_source(&skipped(
            "https://example.com/.well-known/agent-skills/alpha/SKILL.md",
            "well-known",
            Some("v1")
        )),
        "https://example.com#v1"
    );
    // No /.well-known/ segment: the URL is unchanged.
    assert_eq!(
        get_install_source(&skipped("https://example.com/skills", "well-known", None)),
        "https://example.com/skills"
    );
    // The split applies only to well-known entries.
    assert_eq!(
        get_install_source(&skipped(
            "https://example.com/.well-known/agent-skills/alpha",
            "github",
            None
        )),
        "https://example.com/.well-known/agent-skills/alpha"
    );
}

// ---------------------------------------------------------------------------
// Pure helpers: pruneSkipReason literals reachable with the current stub
// struct, and skipAgentsWithoutGlobalDir promptscript cases (upstream it.each).
// The "Skipping ...: no global skills directory" notice count has no pure
// seam (the Rust fn returns only the agent list); it is covered by CLI
// tests in tests/global-agent-skip.rs / tests/update-global-agent.rs.
// ---------------------------------------------------------------------------

#[test]
fn prune_skip_reason_global_literal() {
    let lock: HashMap<String, PruneLockEntry> = HashMap::new();
    assert_eq!(
        prune_skip_reason(
            "alpha",
            true,
            Some(&lock),
            Some(&std::env::temp_dir().join("repo").to_string_lossy())
        )
        .as_deref(),
        Some("the global lock does not contain a portable installed-content hash")
    );
    // Global is checked before the reserved-name rule.
    assert_eq!(
        prune_skip_reason("*", true, None, None).as_deref(),
        Some("the global lock does not contain a portable installed-content hash")
    );
}

#[test]
fn prune_skip_reason_no_checkout_literal() {
    let lock: HashMap<String, PruneLockEntry> = HashMap::new();
    assert_eq!(
        prune_skip_reason("alpha", false, Some(&lock), None).as_deref(),
        Some("this source has no Git checkout to verify")
    );
}

#[test]
fn prune_skip_reason_reserved_name_literal() {
    let lock: HashMap<String, PruneLockEntry> = HashMap::new();
    assert_eq!(
        prune_skip_reason(
            "*",
            false,
            Some(&lock),
            Some(&std::env::temp_dir().join("repo").to_string_lossy())
        )
        .as_deref(),
        Some("the installed name is reserved by the remove command")
    );
}

#[test]
fn prune_skip_reason_without_trusted_hash_literal() {
    // No lock map at all, and a lock entry with no trusted installed-content
    // hash (the stub struct cannot carry one yet) hit the same literal.
    assert_eq!(
        prune_skip_reason(
            "alpha",
            false,
            None,
            Some(&std::env::temp_dir().join("repo").to_string_lossy())
        )
        .as_deref(),
        Some("no trusted installed-content hash is available")
    );
    let entry = PruneLockEntry {
        skill_path: Some("skills/alpha/SKILL.md".into()),
        source_type: Some("github".into()),
        source: "owner/repo".into(),
    };
    let lock = HashMap::from([("alpha".to_string(), entry)]);
    assert_eq!(
        prune_skip_reason(
            "alpha",
            false,
            Some(&lock),
            Some(&std::env::temp_dir().join("repo").to_string_lossy())
        )
        .as_deref(),
        Some("no trusted installed-content hash is available")
    );
}

#[test]
fn skip_agents_without_global_dir_promptscript_mixed_selection() {
    // upstream it.each: detected [claude-code, promptscript] -> [claude-code].
    assert_eq!(
        skip_agents_without_global_dir(
            &[AgentType::ClaudeCode, AgentType::Promptscript],
            true,
            false
        ),
        vec![AgentType::ClaudeCode]
    );
}

#[test]
fn skip_agents_without_global_dir_promptscript_only_fallback() {
    // upstream it.each: detected [promptscript] -> [promptscript] (no agent in the
    // selection supports a global install, so the selection is kept intact).
    assert_eq!(
        skip_agents_without_global_dir(&[AgentType::Promptscript], true, false),
        vec![AgentType::Promptscript]
    );
    // Project scope leaves the selection untouched.
    assert_eq!(
        skip_agents_without_global_dir(
            &[AgentType::ClaudeCode, AgentType::Promptscript],
            false,
            false
        ),
        vec![AgentType::ClaudeCode, AgentType::Promptscript]
    );
}

// ---------------------------------------------------------------------------
// CLI: updateProjectSkills
// ---------------------------------------------------------------------------

#[test]
fn project_update_skips_deletion_non_interactive_and_prints_prune_tip() {
    // upstream: skip deletion in non-interactive mode (--yes) +
    // tips: --prune tip when deleted project skills are skipped.
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.skill(&format!("skills{MAIN_SEPARATOR}beta"), "beta", "beta-v1");
    fx.commit("v1");
    fx.add_project("alpha");
    fx.add_project("beta");
    fs::remove_dir_all(fx.repo.join(format!("skills{MAIN_SEPARATOR}beta"))).unwrap();
    fx.commit("delete beta");

    let r = fx.cli(&["update", "-p", "-y"]);
    ok(&r);
    assert!(r.stdout.contains("deleted upstream"), "{}", r.stdout);
    assert!(
        r.stdout.contains("skills update -p --prune"),
        "{}",
        r.stdout
    );
    assert!(fx
        .project
        .join(format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}beta{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
    assert!(fx.project_lock()["skills"].get("beta").is_some());
}

#[test]
fn project_update_skips_deletion_when_stdin_is_not_a_tty() {
    // upstream: skip deletion when isTTY is false (no --yes either). The harness
    // stdin is a pipe, so run_cli exercises the non-interactive branch.
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.skill(&format!("skills{MAIN_SEPARATOR}beta"), "beta", "beta-v1");
    fx.commit("v1");
    fx.add_project("alpha");
    fx.add_project("beta");
    fs::remove_dir_all(fx.repo.join(format!("skills{MAIN_SEPARATOR}beta"))).unwrap();
    fx.commit("delete beta");

    let r = fx.cli(&["update", "-p"]);
    ok(&r);
    assert!(
        r.stdout.contains("skills update -p --prune"),
        "{}",
        r.stdout
    );
    assert!(fx
        .project
        .join(format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}beta{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
    assert!(fx.project_lock()["skills"].get("beta").is_some());
}

#[test]
fn project_update_keeps_deep_skill_via_full_depth_discovery() {
    // upstream: uses full-depth discovery for project deletion checks — the deep
    // plugin skill is still there, so it is neither deleted nor reinstalled.
    let fx = Fx::new();
    let deep = "plugins/help-me-read/skills/help-me-read";
    fx.skill(deep, "help-me-read", "deep-v1");
    fx.commit("v1");
    let hash = fx.folder_hash(deep);
    fx.craft_project_installed("help-me-read", "help-me-read", "deep-v1");
    fx.write_project_lock(&serde_json::json!({"version": 2, "skills": {
        "help-me-read": p_entry(&fx.url.clone(), Some(&fx.url.clone()), "git", &format!("{deep}/SKILL.md"), &hash)
    }}));

    let r = fx.cli(&["update", "-p", "-y"]);
    ok(&r);
    assert!(
        r.stdout.contains("All project skills are up to date"),
        "{}",
        r.stdout
    );
    assert_eq!(
        fx.project_lock()["skills"]["help-me-read"]["skillPath"],
        format!("{deep}/SKILL.md")
    );
}

#[test]
fn project_update_reinstalls_relocated_skill_with_unchanged_content() {
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.commit("v1");
    fx.add_project("alpha");
    fs::create_dir_all(fx.repo.join("moved")).unwrap();
    fs::rename(
        fx.repo.join(format!("skills{MAIN_SEPARATOR}alpha")),
        fx.repo.join(format!("moved{MAIN_SEPARATOR}alpha")),
    )
    .unwrap();
    fx.commit("relocate alpha");

    let r = fx.cli(&["update", "-p", "-y"]);
    ok(&r);
    assert!(r.stdout.contains("Updated alpha"), "{}", r.stdout);
    assert_eq!(
        fx.project_lock()["skills"]["alpha"]["skillPath"],
        "moved/alpha/SKILL.md"
    );
    assert!(fx.project_installed("alpha").contains("alpha-v1"));
}

#[test]
fn project_update_does_not_reinstall_unchanged_skill() {
    // Also covers upstream runUpdate exit status: success leaves exit code 0.
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.commit("v1");
    fx.add_project("alpha");
    let before = fx.project_lock()["skills"]["alpha"].clone();

    let r = fx.cli(&["update", "-p", "-y"]);
    ok(&r);
    assert!(
        r.stdout.contains("All project skills are up to date"),
        "{}",
        r.stdout
    );
    assert!(!r.stdout.contains("Updated alpha"), "{}", r.stdout);
    assert_eq!(fx.project_lock()["skills"]["alpha"], before);
}

#[test]
fn project_update_reinstalls_only_changed_skills() {
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.skill(&format!("skills{MAIN_SEPARATOR}beta"), "beta", "beta-v1");
    fx.commit("v1");
    fx.add_project("alpha");
    fx.add_project("beta");
    let alpha_hash_before = fx.project_lock()["skills"]["alpha"]["computedHash"].clone();

    fx.skill(&format!("skills{MAIN_SEPARATOR}beta"), "beta", "beta-v2");
    fx.commit("beta v2");
    let r = fx.cli(&["update", "-p", "-y"]);
    ok(&r);
    assert!(r.stdout.contains("Updated beta"), "{}", r.stdout);
    assert!(!r.stdout.contains("Updated alpha"), "{}", r.stdout);
    assert!(fx.project_installed("alpha").contains("alpha-v1"));
    assert!(fx.project_installed("beta").contains("beta-v2"));
    assert_eq!(
        fx.project_lock()["skills"]["alpha"]["computedHash"],
        alpha_hash_before
    );
    assert_ne!(
        fx.project_lock()["skills"]["beta"]["computedHash"],
        "beta-v1"
    );
}

#[test]
fn project_update_bypass_audit_flag_installs_changed_skill() {
    // Behavioural half of upstream "skips security audit checks under --bypass-audit";
    // the flagged-audit invocation itself has no Rust seam (see header).
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.commit("v1");
    fx.add_project("alpha");
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v2");
    fx.commit("v2");

    let r = fx.cli(&["update", "-p", "-y", "--bypass-audit"]);
    ok(&r);
    assert!(r.stdout.contains("Updated alpha"), "{}", r.stdout);
    assert!(fx.project_installed("alpha").contains("alpha-v2"));
}

#[test]
fn project_update_skips_ambiguous_relocation_without_deleting() {
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.commit("v1");
    fx.add_project("alpha");
    fs::remove_dir_all(fx.repo.join(format!("skills{MAIN_SEPARATOR}alpha"))).unwrap();
    fx.skill(&format!("a1{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v2");
    fx.skill(&format!("a2{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v3");
    fx.commit("ambiguous relocation");

    let r = fx.cli(&["update", "-p", "-y"]);
    ok(&r);
    assert!(
        r.stdout.contains("Multiple current paths match"),
        "{}",
        r.stdout
    );
    assert!(fx.project_installed("alpha").contains("alpha-v1"));
    assert_eq!(
        fx.project_lock()["skills"]["alpha"]["skillPath"],
        "skills/alpha/SKILL.md"
    );
}

#[test]
fn project_update_uses_locked_path_when_github_mirror_exists() {
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.commit("v1");
    fx.add_project("alpha");
    let mut lock = fx.project_lock();
    lock["skills"]["alpha"]["source"] = serde_json::json!("owner/repo");
    lock["skills"]["alpha"]["sourceUrl"] = serde_json::json!("https://github.com/owner/repo.git");
    lock["skills"]["alpha"]["sourceType"] = serde_json::json!("github");
    fx.write_project_lock(&lock);

    fx.skill(
        &format!("skills{MAIN_SEPARATOR}alpha"),
        "alpha",
        "v2-locked",
    );
    fx.skill(
        &format!(".openclaw{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"),
        "alpha",
        "v3-mirror",
    );
    fx.commit("v2 plus mirror");

    let env = fx.redirect_env("https://github.com/owner/repo.git");
    let r = fx.cli_env(&["update", "-p", "-y"], &env);
    ok(&r);
    let installed = fx.project_installed("alpha");
    assert!(installed.contains("v2-locked"), "{installed}");
    assert!(!installed.contains("v3-mirror"), "{installed}");
}

#[test]
fn project_update_uses_locked_path_when_generic_git_mirror_exists() {
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.commit("v1");
    fx.add_project("alpha");

    fx.skill(
        &format!("skills{MAIN_SEPARATOR}alpha"),
        "alpha",
        "v2-locked",
    );
    fx.skill(
        &format!("plugins{MAIN_SEPARATOR}example{MAIN_SEPARATOR}alpha"),
        "alpha",
        "v3-conflicting",
    );
    fx.commit("v2 plus conflicting mirror");

    let r = fx.cli(&["update", "-p", "-y"]);
    ok(&r);
    let installed = fx.project_installed("alpha");
    assert!(installed.contains("v2-locked"), "{installed}");
    assert!(!installed.contains("v3-conflicting"), "{installed}");
}

#[test]
fn run_update_sets_nonzero_exit_code_when_clone_fails() {
    // upstream: does not reinstall project skills when source discovery fails +
    // runUpdate exit status: non-zero when requested updates fail.
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.commit("v1");
    fx.add_project("alpha");
    let before = fx.project_lock();
    fs::remove_dir_all(&fx.repo).unwrap();

    let r = fx.cli(&["update", "-p", "-y"]);
    assert_eq!(r.exit_code, 1, "{}", combined(&r));
    assert!(combined(&r).contains("Failed to check"), "{}", combined(&r));
    assert!(fx.project_installed("alpha").contains("alpha-v1"));
    assert_eq!(fx.project_lock(), before);
}

// upstream #3047: a global source that cannot be fetched counts as failed in
// both modes, exits 1, and must not claim all global skills are up to date.
#[test]
fn global_update_and_check_exit_1_when_source_cannot_be_fetched() {
    for (args, mode_word) in [
        (vec!["update", "-g", "-y"], "update"),
        (vec!["check", "-g"], "check"),
    ] {
        let fx = Fx::new();
        fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
        fx.commit("v1");
        fx.add_global("alpha");
        fs::remove_dir_all(&fx.repo).unwrap();

        let r = fx.cli(&args);
        assert_eq!(r.exit_code, 1, "{args:?}: {}", combined(&r));
        assert!(
            combined(&r).contains("Failed to check skills from"),
            "{args:?}: {}",
            combined(&r)
        );
        assert!(
            combined(&r).contains(&format!("Failed to {mode_word} 1 skill(s)")),
            "{args:?}: {}",
            combined(&r)
        );
        assert!(
            !combined(&r).contains("All global skills are up to date"),
            "{args:?}: {}",
            combined(&r)
        );
    }
}

#[test]
fn project_update_uses_source_url_for_self_hosted_gitlab_deep_skill() {
    let fx = Fx::new();
    let deep = "plugins/example/skills/alpha";
    fx.skill(deep, "alpha", "alpha-v1");
    fx.commit("v1");
    let hash = fx.folder_hash(deep);
    fx.craft_project_installed("alpha", "alpha", "alpha-v1");
    fx.write_project_lock(&serde_json::json!({"version": 2, "skills": {
        "alpha": p_entry("acme/skills", Some("https://gitlab.example.com/acme/skills.git"), "git", &format!("{deep}/SKILL.md"), &hash)
    }}));

    fx.skill(deep, "alpha", "alpha-v2");
    fx.commit("v2");
    let env = fx.redirect_env("https://gitlab.example.com/acme/skills.git");
    let r = fx.cli_env(&["update", "-p", "-y"], &env);
    ok(&r);
    assert!(fx.project_installed("alpha").contains("alpha-v2"));
    assert_eq!(
        fx.project_lock()["skills"]["alpha"]["skillPath"],
        format!("{deep}/SKILL.md")
    );
}

#[test]
fn project_update_normalizes_github_shorthand_and_keeps_deep_path() {
    let fx = Fx::new();
    let deep = "plugins/example/skills/alpha";
    fx.skill(deep, "alpha", "alpha-v1");
    fx.commit("v1");
    let hash = fx.folder_hash(deep);
    fx.craft_project_installed("alpha", "alpha", "alpha-v1");
    fx.write_project_lock(&serde_json::json!({"version": 2, "skills": {
        "alpha": p_entry("owner/repo", None, "github", &format!("{deep}/SKILL.md"), &hash)
    }}));

    fx.skill(deep, "alpha", "alpha-v2");
    fx.commit("v2");
    let env = fx.redirect_env("https://github.com/owner/repo.git");
    let r = fx.cli_env(&["update", "-p", "-y"], &env);
    ok(&r);
    assert!(fx.project_installed("alpha").contains("alpha-v2"));
    assert_eq!(
        fx.project_lock()["skills"]["alpha"]["skillPath"],
        format!("{deep}/SKILL.md")
    );
}

#[test]
fn project_update_reinstalls_eve_root_and_recorded_subagent() {
    // upstream: reinstalls into the Eve subagents recorded at install time
    // (root '' plus 'research'). Pattern mirrors tests/update-global-agent.rs.
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.commit("v1");
    fs::create_dir_all(fx.project.join(format!(
        "agent{MAIN_SEPARATOR}subagents{MAIN_SEPARATOR}research"
    )))
    .unwrap();
    write_file(
        &fx.project.join("package.json"),
        &serde_json::json!({"dependencies": {"eve": "1"}}).to_string(),
    );
    let env = fx.home_env();
    ok(&run_cli(
        &[
            "add",
            &fx.url,
            "-y",
            "--agent",
            "eve",
            "--subagent",
            "root",
            "research",
        ],
        Some(&fx.project),
        Some(&env),
        None,
        None,
    ));
    let root_skill = fx.project.join(format!(
        "agent{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
    ));
    let sub_skill = fx
        .project
        .join(format!("agent{MAIN_SEPARATOR}subagents{MAIN_SEPARATOR}research{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"));
    assert!(fs::read_to_string(&root_skill)
        .unwrap()
        .contains("alpha-v1"));
    assert!(fs::read_to_string(&sub_skill).unwrap().contains("alpha-v1"));
    let subagents = fx.project_lock()["skills"]["alpha"]["subagents"]
        .as_array()
        .expect("subagents recorded")
        .clone();
    assert!(
        subagents.iter().any(|s| s.as_str() == Some("research")),
        "{subagents:?}"
    );

    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v2");
    fx.commit("v2");
    let r = fx.cli(&["update", "-p", "-y"]);
    ok(&r);
    assert!(fs::read_to_string(&root_skill)
        .unwrap()
        .contains("alpha-v2"));
    assert!(fs::read_to_string(&sub_skill).unwrap().contains("alpha-v2"));
}

#[test]
fn project_update_root_blob_compares_only_skill_file() {
    // upstream: compares root blob installs using only the installed skill file —
    // a README-only upstream change is not an update for a skill-file-scoped
    // lock entry.
    let fx = Fx::new();
    fx.skill_file("", "SKILL.md", "root-skill", "root-v1");
    write_file(&fx.repo.join("README.md"), "readme v1\n");
    fx.commit("v1");
    fx.add_project("root-skill");
    let file_hash = compute_skill_file_hash(&fx.repo, "SKILL.md").unwrap();
    let mut lock = fx.project_lock();
    lock["skills"]["root-skill"]["computedHash"] = serde_json::json!(file_hash);
    lock["skills"]["root-skill"]["computedHashScope"] = serde_json::json!("skill-file");
    fx.write_project_lock(&lock);
    let before = fx.project_lock()["skills"]["root-skill"].clone();

    write_file(&fx.repo.join("README.md"), "readme v2\n");
    fx.commit("readme v2");
    let r = fx.cli(&["update", "-p", "-y"]);
    ok(&r);
    assert!(
        r.stdout.contains("All project skills are up to date"),
        "{}",
        r.stdout
    );
    assert_eq!(fx.project_lock()["skills"]["root-skill"], before);
}

#[test]
fn project_update_root_blob_reinstall_records_folder_hash_without_scope() {
    let fx = Fx::new();
    fx.skill_file("", "SKILL.md", "root-skill", "root-v1");
    write_file(&fx.repo.join("README.md"), "readme v1\n");
    fx.commit("v1");
    fx.add_project("root-skill");
    let file_hash = compute_skill_file_hash(&fx.repo, "SKILL.md").unwrap();
    let mut lock = fx.project_lock();
    lock["skills"]["root-skill"]["computedHash"] = serde_json::json!(file_hash);
    lock["skills"]["root-skill"]["computedHashScope"] = serde_json::json!("skill-file");
    fx.write_project_lock(&lock);

    fx.skill_file("", "SKILL.md", "root-skill", "root-v2");
    fx.commit("v2");
    let folder_hash = compute_skill_folder_hash(&fx.repo).unwrap();
    let r = fx.cli(&["update", "-p", "-y"]);
    ok(&r);
    assert!(r.stdout.contains("Updated root-skill"), "{}", r.stdout);
    let entry = fx.project_lock()["skills"]["root-skill"].clone();
    assert_eq!(entry["computedHash"], folder_hash);
    assert!(entry.get("computedHashScope").is_none(), "{entry}");
}

#[test]
fn project_update_pins_github_shorthand_despite_gh_host() {
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.commit("v1");
    fx.add_project("alpha");
    let mut lock = fx.project_lock();
    lock["skills"]["alpha"]["source"] = serde_json::json!("owner/repo");
    lock["skills"]["alpha"]["sourceUrl"] = serde_json::json!("https://github.com/owner/repo.git");
    lock["skills"]["alpha"]["sourceType"] = serde_json::json!("github");
    fx.write_project_lock(&lock);

    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v2");
    fx.commit("v2");
    let mut env = fx.redirect_env("https://github.com/owner/repo.git");
    env.insert("GH_HOST".into(), "github.example.com".into());
    let r = fx.cli_env(&["update", "-p", "-y"], &env);
    ok(&r);
    assert!(fx.project_installed("alpha").contains("alpha-v2"));
}

#[test]
fn project_update_rejects_generic_git_shorthand_without_source_url() {
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.commit("v1");
    fx.add_project("alpha");
    let mut lock = fx.project_lock();
    lock["skills"]["alpha"]["source"] = serde_json::json!("acme/skills");
    lock["skills"]["alpha"]["sourceType"] = serde_json::json!("git");
    lock["skills"]["alpha"]
        .as_object_mut()
        .unwrap()
        .remove("sourceUrl");
    fx.write_project_lock(&lock);
    let before = fx.project_lock();

    let r = fx.cli(&["update", "-p", "-y"]);
    assert_eq!(r.exit_code, 1, "{}", combined(&r));
    assert!(
        combined(&r).contains("missing sourceUrl"),
        "{}",
        combined(&r)
    );
    assert!(fx.project_installed("alpha").contains("alpha-v1"));
    assert_eq!(fx.project_lock(), before);
}

// ---------------------------------------------------------------------------
// CLI: updateGlobalSkills
// ---------------------------------------------------------------------------

#[test]
fn global_update_skips_deletion_non_interactive_without_prune_tip() {
    // Non-interactive equivalent of upstream global prompt-to-remove, plus tips:
    // no --prune tip for global deleted skills.
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.skill(&format!("skills{MAIN_SEPARATOR}beta"), "beta", "beta-v1");
    fx.commit("v1");
    fx.add_global("alpha");
    fx.add_global("beta");
    fs::remove_dir_all(fx.repo.join(format!("skills{MAIN_SEPARATOR}beta"))).unwrap();
    fx.commit("delete beta");

    let r = fx.cli(&["update", "-g", "-y"]);
    ok(&r);
    assert!(!r.stdout.contains("--prune"), "{}", r.stdout);
    assert!(fx.global_installed("beta").contains("beta-v1"));
    assert!(fx.global_lock()["skills"].get("beta").is_some());
}

#[test]
fn global_update_with_prune_keeps_deleted_skill_it_cannot_verify() {
    // upstream: keeps global deleted skills when --prune cannot verify contents.
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.skill(&format!("skills{MAIN_SEPARATOR}beta"), "beta", "beta-v1");
    fx.commit("v1");
    fx.add_global("alpha");
    fx.add_global("beta");
    fs::remove_dir_all(fx.repo.join(format!("skills{MAIN_SEPARATOR}beta"))).unwrap();
    fx.commit("delete beta");

    let r = fx.cli(&["update", "-g", "-y", "--prune"]);
    ok(&r);
    assert!(
        combined(&r).contains("cannot prune: the global lock"),
        "{}",
        combined(&r)
    );
    assert!(fx.global_installed("beta").contains("beta-v1"));
    assert!(fx.global_lock()["skills"].get("beta").is_some());
}

#[test]
fn global_update_uses_exact_locked_path_when_github_mirror_exists() {
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.commit("v1");
    fx.add_global("alpha");
    let mut lock = fx.global_lock();
    lock["skills"]["alpha"]["source"] = serde_json::json!("owner/repo");
    lock["skills"]["alpha"]["sourceUrl"] = serde_json::json!("https://github.com/owner/repo.git");
    lock["skills"]["alpha"]["sourceType"] = serde_json::json!("github");
    lock["skills"]["alpha"]["skillFolderHash"] = serde_json::json!(fx.tree_hash("skills/alpha"));
    fx.write_global_lock(&lock);

    fx.skill(
        &format!("skills{MAIN_SEPARATOR}alpha"),
        "alpha",
        "v2-locked",
    );
    fx.skill(
        &format!(".openclaw{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"),
        "alpha",
        "v3-mirror",
    );
    fx.commit("v2 plus mirror");
    let api = start_api_404();
    let env = fx.github_env("https://github.com/owner/repo.git", &api);
    let r = fx.cli_env(&["update", "-g", "-y"], &env);
    ok(&r);
    let installed = fx.global_installed("alpha");
    assert!(installed.contains("v2-locked"), "{installed}");
    assert!(!installed.contains("v3-mirror"), "{installed}");
    assert_eq!(
        fx.global_lock()["skills"]["alpha"]["skillFolderHash"],
        fx.tree_hash("skills/alpha")
    );
}

#[test]
fn global_update_reinstalls_relocated_skill_with_unchanged_content() {
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.commit("v1");
    fx.add_global("alpha");
    fs::create_dir_all(fx.repo.join("moved")).unwrap();
    fs::rename(
        fx.repo.join(format!("skills{MAIN_SEPARATOR}alpha")),
        fx.repo.join(format!("moved{MAIN_SEPARATOR}alpha")),
    )
    .unwrap();
    fx.commit("relocate alpha");

    let r = fx.cli(&["update", "-g", "-y"]);
    ok(&r);
    assert!(r.stdout.contains("Updated alpha"), "{}", r.stdout);
    assert_eq!(
        fx.global_lock()["skills"]["alpha"]["skillPath"],
        "moved/alpha/SKILL.md"
    );
    assert!(fx.global_installed("alpha").contains("alpha-v1"));
}

#[test]
fn global_update_keeps_deep_github_plugin_skill_not_reported_deleted() {
    // Clone-path equivalent of upstream "does not report a locked plugin skill as
    // deleted when it exists in the GitHub tree".
    let fx = Fx::new();
    let deep = "plugins/help-me-read/skills/help-me-read";
    fx.skill(deep, "help-me-read", "deep-v1");
    fx.commit("v1");
    let tree = fx.tree_hash(deep);
    fx.craft_global_installed("help-me-read", "help-me-read", "deep-v1");
    fx.write_global_lock(&serde_json::json!({"version": 3, "skills": {
        "help-me-read": g_entry("owner/repo", Some("https://github.com/owner/repo.git"), "github", &format!("{deep}/SKILL.md"), &tree)
    }}));

    let api = start_api_404();
    let env = fx.github_env("https://github.com/owner/repo.git", &api);
    let r = fx.cli_env(&["update", "-g", "-y"], &env);
    ok(&r);
    assert!(
        r.stdout.contains("All global skills are up to date"),
        "{}",
        r.stdout
    );
    assert!(fx.global_installed("help-me-read").contains("deep-v1"));
}

#[test]
fn global_update_uses_full_depth_for_non_github_deletion_checks() {
    let fx = Fx::new();
    let deep = "plugins/example/skills/deep-skill";
    fx.skill(deep, "deep-skill", "deep-v1");
    fx.commit("v1");
    let hash = fx.folder_hash(deep);
    fx.craft_global_installed("deep-skill", "deep-skill", "deep-v1");
    fx.write_global_lock(&serde_json::json!({"version": 3, "skills": {
        "deep-skill": g_entry(&fx.url.clone(), Some(&fx.url.clone()), "git", &format!("{deep}/SKILL.md"), &hash)
    }}));

    let r = fx.cli(&["update", "-g", "-y"]);
    ok(&r);
    assert!(
        r.stdout.contains("All global skills are up to date"),
        "{}",
        r.stdout
    );
    assert!(fx.global_installed("deep-skill").contains("deep-v1"));
}

#[test]
fn global_update_checks_same_repo_refs_independently() {
    // Clone-path equivalent of upstream per-ref GitHub Trees grouping: skill-b on
    // v2 must not be checked (and reported deleted) against v1's tree.
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.commit("alpha");
    fx.git(&["checkout", "-b", "v1"]);
    let alpha_hash = fx.folder_hash(&format!("skills{MAIN_SEPARATOR}alpha"));
    fx.git(&["checkout", "--orphan", "v2"]);
    fs::remove_dir_all(fx.repo.join("skills")).unwrap();
    fx.skill(&format!("skills{MAIN_SEPARATOR}beta"), "beta", "beta-v1");
    fx.commit("beta only");
    let beta_hash = fx.folder_hash(&format!("skills{MAIN_SEPARATOR}beta"));

    fx.craft_global_installed("alpha", "alpha", "alpha-v1");
    fx.craft_global_installed("beta", "beta", "beta-v1");
    let mut alpha = g_entry(
        &fx.url.clone(),
        Some(&fx.url.clone()),
        "git",
        "skills/alpha/SKILL.md",
        &alpha_hash,
    );
    alpha["ref"] = serde_json::json!("v1");
    let mut beta = g_entry(
        &fx.url.clone(),
        Some(&fx.url.clone()),
        "git",
        "skills/beta/SKILL.md",
        &beta_hash,
    );
    beta["ref"] = serde_json::json!("v2");
    fx.write_global_lock(
        &serde_json::json!({"version": 3, "skills": {"alpha": alpha, "beta": beta}}),
    );

    let r = fx.cli(&["update", "-g", "-y"]);
    ok(&r);
    assert!(
        r.stdout.contains("All global skills are up to date"),
        "{}",
        r.stdout
    );
    assert!(fx.global_installed("alpha").contains("alpha-v1"));
    assert!(fx.global_installed("beta").contains("beta-v1"));
}

#[test]
fn global_update_falls_back_to_clone_when_github_api_unavailable() {
    // upstream: checks a private GitHub update by cloning when authenticated API
    // access is unavailable. The 404 API stub forces the same fallback.
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.commit("v1");
    fx.add_global("alpha");
    let mut lock = fx.global_lock();
    lock["skills"]["alpha"]["source"] = serde_json::json!("owner/private-repo");
    lock["skills"]["alpha"]["sourceUrl"] =
        serde_json::json!("https://github.com/owner/private-repo.git");
    lock["skills"]["alpha"]["sourceType"] = serde_json::json!("github");
    lock["skills"]["alpha"]["skillFolderHash"] = serde_json::json!("old-content-hash");
    fx.write_global_lock(&lock);

    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v2");
    fx.commit("v2");
    let expected_hash = fx.folder_hash(&format!("skills{MAIN_SEPARATOR}alpha"));
    let api = start_api_404();
    let env = fx.github_env("https://github.com/owner/private-repo.git", &api);
    let r = fx.cli_env(&["update", "-g", "-y"], &env);
    ok(&r);
    assert!(fx.global_installed("alpha").contains("alpha-v2"));
    assert_eq!(
        fx.global_lock()["skills"]["alpha"]["skillFolderHash"],
        expected_hash
    );
}

#[test]
fn global_update_unchanged_tree_hash_after_api_fallback_stays_up_to_date() {
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.commit("v1");
    fx.add_global("alpha");
    let mut lock = fx.global_lock();
    lock["skills"]["alpha"]["source"] = serde_json::json!("owner/private-repo");
    lock["skills"]["alpha"]["sourceUrl"] =
        serde_json::json!("https://github.com/owner/private-repo.git");
    lock["skills"]["alpha"]["sourceType"] = serde_json::json!("github");
    lock["skills"]["alpha"]["skillFolderHash"] = serde_json::json!(fx.tree_hash("skills/alpha"));
    fx.write_global_lock(&lock);
    let before = fx.global_lock();

    let api = start_api_404();
    let env = fx.github_env("https://github.com/owner/private-repo.git", &api);
    let r = fx.cli_env(&["update", "-g", "-y"], &env);
    ok(&r);
    assert!(
        r.stdout.contains("All global skills are up to date"),
        "{}",
        r.stdout
    );
    assert_eq!(fx.global_lock(), before);
}

#[test]
fn global_update_reinstalls_unchanged_missing_skill_after_api_fallback() {
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.commit("v1");
    fx.add_global("alpha");
    let mut lock = fx.global_lock();
    lock["skills"]["alpha"]["source"] = serde_json::json!("owner/private-repo");
    lock["skills"]["alpha"]["sourceUrl"] =
        serde_json::json!("https://github.com/owner/private-repo.git");
    lock["skills"]["alpha"]["sourceType"] = serde_json::json!("github");
    lock["skills"]["alpha"]["skillFolderHash"] = serde_json::json!(fx.tree_hash("skills/alpha"));
    fx.write_global_lock(&lock);
    fx.remove_global_installed("alpha");

    let api = start_api_404();
    let env = fx.github_env("https://github.com/owner/private-repo.git", &api);
    let r = fx.cli_env(&["update", "-g", "-y"], &env);
    ok(&r);
    assert!(r.stdout.contains("Updated alpha"), "{}", r.stdout);
    assert!(fx.global_installed("alpha").contains("alpha-v1"));
}

#[test]
fn global_update_checks_non_github_git_source_by_cloning_deep_path() {
    let fx = Fx::new();
    let deep = "plugins/example/skills/alpha";
    fx.skill(deep, "alpha", "alpha-v1");
    fx.commit("v1");
    let hash = fx.folder_hash(deep);
    fx.craft_global_installed("alpha", "alpha", "alpha-v1");
    fx.write_global_lock(&serde_json::json!({"version": 3, "skills": {
        "alpha": g_entry("https://git.example.com/owner/repo.git", Some("https://git.example.com/owner/repo.git"), "git", &format!("{deep}/SKILL.md"), &hash)
    }}));

    fx.skill(deep, "alpha", "alpha-v2");
    fx.commit("v2");
    let env = fx.redirect_env("https://git.example.com/owner/repo.git");
    let r = fx.cli_env(&["update", "-g", "-y"], &env);
    ok(&r);
    assert!(fx.global_installed("alpha").contains("alpha-v2"));
    assert_eq!(
        fx.global_lock()["skills"]["alpha"]["skillPath"],
        format!("{deep}/SKILL.md")
    );
}

#[test]
fn global_update_uses_locked_path_when_generic_git_mirror_exists() {
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.commit("v1");
    fx.add_global("alpha");

    fx.skill(
        &format!("skills{MAIN_SEPARATOR}alpha"),
        "alpha",
        "v2-locked",
    );
    fx.skill(
        &format!(".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"),
        "alpha",
        "v3-mirror",
    );
    fx.commit("v2 plus mirror");

    let r = fx.cli(&["update", "-g", "-y"]);
    ok(&r);
    let installed = fx.global_installed("alpha");
    assert!(installed.contains("v2-locked"), "{installed}");
    assert!(!installed.contains("v3-mirror"), "{installed}");
}

#[test]
fn global_update_uses_source_url_for_host_stripped_git_source() {
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.commit("v1");
    fx.add_global("alpha");
    let mut lock = fx.global_lock();
    lock["skills"]["alpha"]["source"] = serde_json::json!("acme/skills");
    lock["skills"]["alpha"]["sourceUrl"] =
        serde_json::json!("https://gitlab.example.com/acme/skills.git");
    lock["skills"]["alpha"]["sourceType"] = serde_json::json!("git");
    fx.write_global_lock(&lock);

    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v2");
    fx.commit("v2");
    let env = fx.redirect_env("https://gitlab.example.com/acme/skills.git");
    let r = fx.cli_env(&["update", "-g", "-y"], &env);
    ok(&r);
    assert!(fx.global_installed("alpha").contains("alpha-v2"));
}

#[test]
fn global_update_pins_github_despite_gh_host() {
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.commit("v1");
    fx.add_global("alpha");
    let mut lock = fx.global_lock();
    lock["skills"]["alpha"]["source"] = serde_json::json!("owner/repo");
    lock["skills"]["alpha"]["sourceUrl"] = serde_json::json!("https://github.com/owner/repo.git");
    lock["skills"]["alpha"]["sourceType"] = serde_json::json!("github");
    lock["skills"]["alpha"]["skillFolderHash"] = serde_json::json!(fx.tree_hash("skills/alpha"));
    fx.write_global_lock(&lock);

    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v2");
    fx.commit("v2");
    let api = start_api_404();
    let mut env = fx.github_env("https://github.com/owner/repo.git", &api);
    env.insert("GH_HOST".into(), "github.example.com".into());
    let r = fx.cli_env(&["update", "-g", "-y"], &env);
    ok(&r);
    assert!(fx.global_installed("alpha").contains("alpha-v2"));
    assert_eq!(
        fx.global_lock()["skills"]["alpha"]["skillFolderHash"],
        fx.tree_hash("skills/alpha")
    );
}

#[test]
fn global_update_keeps_github_enterprise_url_and_targets_locked_skill() {
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.commit("v1");
    fx.add_global("alpha");
    let mut lock = fx.global_lock();
    lock["skills"]["alpha"]["source"] =
        serde_json::json!("https://github.example.com/acme/skills.git");
    lock["skills"]["alpha"]["sourceUrl"] =
        serde_json::json!("https://github.example.com/acme/skills.git");
    lock["skills"]["alpha"]["sourceType"] = serde_json::json!("git");
    fx.write_global_lock(&lock);

    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v2");
    fx.commit("v2");
    let env = fx.redirect_env("https://github.example.com/acme/skills.git");
    let r = fx.cli_env(&["update", "-g", "-y"], &env);
    ok(&r);
    assert!(fx.global_installed("alpha").contains("alpha-v2"));
}

#[test]
fn global_update_keeps_locked_ref_when_refetching() {
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "v2ref");
    fx.commit("v2ref");
    fx.git(&["checkout", "-b", "pinned"]);
    fx.git(&["checkout", "-"]);
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "v3main");
    fx.commit("v3main");

    fx.craft_global_installed("alpha", "alpha", "v1old");
    // Lock hash predates the pinned tip (upstream: 'old-hash' vs tree 'new-hash'), so
    // the pinned ref is refetched and its v2ref content wins over main's v3main.
    let old_hash = compute_skill_folder_hash(&fx.home.join(format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    )))
    .unwrap();
    let mut entry = g_entry(
        &fx.url.clone(),
        Some(&fx.url.clone()),
        "git",
        "skills/alpha/SKILL.md",
        &old_hash,
    );
    entry["ref"] = serde_json::json!("pinned");
    fx.write_global_lock(&serde_json::json!({"version": 3, "skills": {"alpha": entry}}));

    let r = fx.cli(&["update", "-g", "-y"]);
    ok(&r);
    let installed = fx.global_installed("alpha");
    assert!(installed.contains("v2ref"), "{installed}");
    assert!(!installed.contains("v3main"), "{installed}");
}

#[test]
fn global_update_reinstalls_unchanged_skill_whose_folder_is_missing() {
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.commit("v1");
    fx.add_global("alpha");
    fx.remove_global_installed("alpha");

    let r = fx.cli(&["update", "-g", "-y"]);
    ok(&r);
    assert!(r.stdout.contains("Updated alpha"), "{}", r.stdout);
    assert!(fx.global_installed("alpha").contains("alpha-v1"));
}

#[test]
fn global_update_updates_renamed_skill_by_source_name_keeping_installed_name() {
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v2");
    fx.commit("v2");
    fx.craft_global_installed("beta", "alpha", "alpha-v1");
    let installed_dir = fx
        .home
        .join(format!(".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}beta"));
    let v1_hash = compute_skill_folder_hash(&installed_dir).unwrap();
    let mut entry = g_entry(
        &fx.url.clone(),
        Some(&fx.url.clone()),
        "git",
        "skills/alpha/SKILL.md",
        &v1_hash,
    );
    entry["skillName"] = serde_json::json!("alpha");
    fx.write_global_lock(&serde_json::json!({"version": 3, "skills": {"beta": entry}}));

    let r = fx.cli(&["update", "-g", "-y"]);
    ok(&r);
    assert!(fx.global_installed("beta").contains("alpha-v2"));
    let skills = fx.global_lock()["skills"].clone();
    assert!(skills.get("beta").is_some(), "{skills}");
    assert!(skills.get("alpha").is_none(), "{skills}");
    assert_eq!(skills["beta"]["skillName"], "alpha");
    assert_eq!(
        skills["beta"]["skillFolderHash"],
        fx.folder_hash(&format!("skills{MAIN_SEPARATOR}alpha"))
    );
}

#[test]
fn global_update_reinstalls_copied_skill_as_copy() {
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.commit("v1");
    fx.add_global_extra("alpha", &["universal", "--copy"]);
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v2");
    fx.commit("v2");
    fx.remove_global_installed("alpha");

    let r = fx.cli(&["update", "-g", "-y"]);
    ok(&r);
    let agent_dir = fx.home.join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    ));
    assert!(!fs::symlink_metadata(&agent_dir)
        .unwrap()
        .file_type()
        .is_symlink());
    assert!(fs::read_to_string(agent_dir.join("SKILL.md"))
        .unwrap()
        .contains("alpha-v2"));
    assert_eq!(fx.global_lock()["skills"]["alpha"]["installMode"], "copy");
}

#[test]
fn global_update_updates_multiple_changed_skills_in_one_run() {
    // Behavioural half of upstream "fetches every global update before installing
    // any" (batching/audit ordering internals have no subprocess seam).
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.skill(&format!("skills{MAIN_SEPARATOR}beta"), "beta", "beta-v1");
    fx.commit("v1");
    fx.add_global("alpha");
    fx.add_global("beta");

    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v2");
    fx.skill(&format!("skills{MAIN_SEPARATOR}beta"), "beta", "beta-v2");
    fx.commit("v2");
    let r = fx.cli(&["update", "-g", "-y"]);
    ok(&r);
    assert!(r.stdout.contains("Updated alpha"), "{}", r.stdout);
    assert!(r.stdout.contains("Updated beta"), "{}", r.stdout);
    assert!(fx.global_installed("alpha").contains("alpha-v2"));
    assert!(fx.global_installed("beta").contains("beta-v2"));
}

#[test]
fn global_update_migrated_entry_without_hash_is_filled() {
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.commit("v1");
    fx.add_global("alpha");
    let mut lock = fx.global_lock();
    lock["skills"]["alpha"]["skillFolderHash"] = serde_json::json!("");
    fx.write_global_lock(&lock);

    let r = fx.cli(&["update", "-g", "-y"]);
    ok(&r);
    assert!(r.stdout.contains("Updated alpha"), "{}", r.stdout);
    let hash = fx.global_lock()["skills"]["alpha"]["skillFolderHash"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(!hash.is_empty());
    assert_eq!(
        hash,
        fx.folder_hash(&format!("skills{MAIN_SEPARATOR}alpha"))
    );
}

#[test]
fn global_update_migrated_github_entry_checked_via_clone_fills_tree_hash() {
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.commit("v1");
    fx.add_global("alpha");
    let mut lock = fx.global_lock();
    lock["skills"]["alpha"]["source"] = serde_json::json!("owner/repo");
    lock["skills"]["alpha"]["sourceUrl"] = serde_json::json!("https://github.com/owner/repo.git");
    lock["skills"]["alpha"]["sourceType"] = serde_json::json!("github");
    lock["skills"]["alpha"]["skillFolderHash"] = serde_json::json!("");
    fx.write_global_lock(&lock);

    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v2");
    fx.commit("v2");
    let api = start_api_404();
    let env = fx.github_env("https://github.com/owner/repo.git", &api);
    let r = fx.cli_env(&["update", "-g", "-y"], &env);
    ok(&r);
    assert!(fx.global_installed("alpha").contains("alpha-v2"));
    assert_eq!(
        fx.global_lock()["skills"]["alpha"]["skillFolderHash"],
        fx.tree_hash("skills/alpha")
    );
}

// ---------------------------------------------------------------------------
// CLI: skills that cannot be checked (skipped listing)
// ---------------------------------------------------------------------------

fn unchecked_entry() -> serde_json::Value {
    serde_json::json!({
        "source": "other/repo",
        "sourceUrl": "https://github.com/other/repo.git",
        "sourceType": "github",
        "skillFolderHash": "",
        "installedAt": "",
        "updatedAt": "",
    })
}

#[test]
fn global_skipped_listing_reports_all_up_to_date_when_none_skipped() {
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.commit("v1");
    fx.add_global("alpha");

    let r = fx.cli(&["update", "-g", "-y"]);
    ok(&r);
    assert!(
        r.stdout.contains("All global skills are up to date"),
        "{}",
        r.stdout
    );
    assert!(!r.stdout.contains("cannot be checked"), "{}", r.stdout);
}

#[test]
fn global_skipped_listing_replaces_all_up_to_date_message() {
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.commit("v1");
    fx.add_global("alpha");
    let mut lock = fx.global_lock();
    lock["skills"]["skill-b"] = unchecked_entry();
    fx.write_global_lock(&lock);

    let r = fx.cli(&["update", "-g", "-y"]);
    ok(&r);
    assert!(
        r.stdout
            .contains("1 skill(s) cannot be checked automatically"),
        "{}",
        r.stdout
    );
    assert!(
        r.stdout.contains("skill-b (No skill path recorded)"),
        "{}",
        r.stdout
    );
    assert!(
        r.stdout
            .contains("skills add https://github.com/other/repo.git -g -y"),
        "{}",
        r.stdout
    );
    assert!(
        !r.stdout.contains("All global skills are up to date"),
        "{}",
        r.stdout
    );
}

#[test]
fn global_skipped_listing_in_check_mode() {
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.commit("v1");
    fx.add_global("alpha");
    let mut lock = fx.global_lock();
    lock["skills"]["skill-b"] = unchecked_entry();
    fx.write_global_lock(&lock);

    let r = fx.cli(&["check", "-g"]);
    assert_eq!(r.exit_code, 0, "{}", combined(&r));
    assert!(
        r.stdout
            .contains("1 skill(s) cannot be checked automatically"),
        "{}",
        r.stdout
    );
    assert!(
        !r.stdout.contains("All global skills are up to date"),
        "{}",
        r.stdout
    );
}

#[test]
fn global_skipped_listing_after_installing_updates() {
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.commit("v1");
    fx.add_global("alpha");
    let mut lock = fx.global_lock();
    lock["skills"]["skill-b"] = unchecked_entry();
    fx.write_global_lock(&lock);

    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v2");
    fx.commit("v2");
    let r = fx.cli(&["update", "-g", "-y"]);
    ok(&r);
    assert!(fx.global_installed("alpha").contains("alpha-v2"));
    assert!(
        r.stdout
            .contains("1 skill(s) cannot be checked automatically"),
        "{}",
        r.stdout
    );
}

#[test]
fn global_skipped_listing_when_no_skill_could_be_checked() {
    let fx = Fx::new();
    fx.write_global_lock(
        &serde_json::json!({"version": 3, "skills": {"skill-b": unchecked_entry()}}),
    );

    let r = fx.cli(&["update", "-g", "-y"]);
    ok(&r);
    assert!(
        r.stdout
            .contains("1 skill(s) cannot be checked automatically"),
        "{}",
        r.stdout
    );
    assert!(
        r.stdout.contains("skill-b (No skill path recorded)"),
        "{}",
        r.stdout
    );
    assert!(
        !r.stdout.contains("All global skills are up to date"),
        "{}",
        r.stdout
    );
}

// ---------------------------------------------------------------------------
// CLI: check mode (read-only, no scope prompt on a non-TTY harness)
// ---------------------------------------------------------------------------

#[test]
fn check_project_reports_update_without_prompt_or_install() {
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.commit("v1");
    fx.add_project("alpha");
    let before = fx.project_lock();

    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v2");
    fx.commit("v2");
    let r = fx.cli(&["check"]);
    assert_eq!(r.exit_code, 1, "{}", combined(&r));
    assert!(r.stdout.contains("alpha has an update"), "{}", r.stdout);
    assert!(fx.project_installed("alpha").contains("alpha-v1"));
    assert_eq!(fx.project_lock(), before);
}

#[test]
fn check_global_reports_update_without_installing() {
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.commit("v1");
    fx.add_global("alpha");
    let before = fx.global_lock();

    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v2");
    fx.commit("v2");
    let r = fx.cli(&["check", "-g"]);
    assert_eq!(r.exit_code, 1, "{}", combined(&r));
    assert!(r.stdout.contains("alpha has an update"), "{}", r.stdout);
    assert!(fx.global_installed("alpha").contains("alpha-v1"));
    assert_eq!(fx.global_lock(), before);
}

// ---------------------------------------------------------------------------
// CLI: --discover tips (clone-path equivalents of the upstream tree tips)
// ---------------------------------------------------------------------------

#[test]
fn discover_tip_printed_for_new_global_skill() {
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.commit("v1");
    fx.add_global("alpha");

    fx.skill(&format!("skills{MAIN_SEPARATOR}beta"), "beta", "beta-v1");
    fx.commit("beta");
    let r = fx.cli(&["update", "-g", "-y"]);
    ok(&r);
    assert!(r.stdout.contains("1 new skill available"), "{}", r.stdout);
    assert!(r.stdout.contains("beta"), "{}", r.stdout);
    assert!(
        r.stdout.contains("skills update -g --discover"),
        "{}",
        r.stdout
    );
    assert!(fx.global_lock()["skills"].get("beta").is_none());
    assert!(!fx
        .home
        .join(format!(".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}beta"))
        .exists());
}

#[test]
fn discover_tip_truncates_long_new_skill_list() {
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.commit("v1");
    fx.add_global("alpha");

    for n in ["s1", "s2", "s3", "s4", "s5", "s6", "s7"] {
        fx.skill(&format!("skills{MAIN_SEPARATOR}{n}"), n, "v1");
    }
    fx.commit("seven new skills");
    let r = fx.cli(&["update", "-g", "-y"]);
    ok(&r);
    assert!(r.stdout.contains("7 new skills available"), "{}", r.stdout);
    assert!(
        r.stdout.contains("s1, s2, s3, s4, s5, and 2 more"),
        "{}",
        r.stdout
    );
    assert!(
        r.stdout.contains("skills update -g --discover"),
        "{}",
        r.stdout
    );
}

#[test]
fn discover_tip_ignores_locked_mirror() {
    // Clone-path half of upstream "ignores repo-installed project skills and locked
    // mirrors in GitHub tree --discover tips" (the tree-filter half needs the
    // hardcoded Trees seam; see header).
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.commit("v1");
    fx.add_global("alpha");

    fx.skill(
        &format!(".openclaw{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"),
        "alpha",
        "v3-mirror",
    );
    fx.commit("mirror only");
    let r = fx.cli(&["update", "-g", "-y"]);
    ok(&r);
    assert!(!r.stdout.contains("--discover"), "{}", r.stdout);
    assert!(fx.global_installed("alpha").contains("alpha-v1"));
}

#[test]
fn discover_tip_printed_for_new_project_skill() {
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.commit("v1");
    fx.add_project("alpha");

    fx.skill(&format!("skills{MAIN_SEPARATOR}beta"), "beta", "beta-v1");
    fx.commit("beta");
    let r = fx.cli(&["update", "-p", "-y"]);
    ok(&r);
    assert!(r.stdout.contains("1 new skill available"), "{}", r.stdout);
    assert!(r.stdout.contains("beta"), "{}", r.stdout);
    assert!(
        r.stdout.contains("skills update -p --discover"),
        "{}",
        r.stdout
    );
    assert!(fx.project_lock()["skills"].get("beta").is_none());
    assert!(!fx
        .project
        .join(format!(".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}beta"))
        .exists());
}

// ---------------------------------------------------------------------------
// CLI: pinned-commit fast path (behavioural equivalents; the ls-remote /
// clone-skip internals themselves have no subprocess seam)
// ---------------------------------------------------------------------------

fn pin_project_commit(fx: &Fx) {
    let head = fx.head();
    let mut lock = fx.project_lock();
    lock["skills"]["alpha"]["commit"] = serde_json::json!(head);
    fx.write_project_lock(&lock);
}

#[test]
fn project_update_pinned_commit_up_to_date_without_changes() {
    // upstream: skips cloning when getRemoteHeadCommit matches all pinned commits.
    // Observable behaviour: an unchanged, pinned, tracked skill is simply
    // up to date with exit 0.
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.commit("v1");
    fx.add_project("alpha");
    pin_project_commit(&fx);

    let r = fx.cli(&["update", "-p", "-y"]);
    ok(&r);
    assert!(
        r.stdout.contains("All project skills are up to date"),
        "{}",
        r.stdout
    );
}

#[test]
fn project_update_clones_when_locked_hash_differs_despite_pinned_commit() {
    // upstream: clones when locked computedHash differs from installed files even
    // if the pinned commit still matches HEAD. A stale zero hash forces the
    // clone path, which reinstalls and records the real folder hash.
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.commit("v1");
    fx.add_project("alpha");
    pin_project_commit(&fx);
    let mut lock = fx.project_lock();
    lock["skills"]["alpha"]["computedHash"] = serde_json::json!("0".repeat(64));
    fx.write_project_lock(&lock);

    let r = fx.cli(&["update", "-p", "-y"]);
    ok(&r);
    assert!(r.stdout.contains("Updated alpha"), "{}", r.stdout);
    assert_eq!(
        fx.project_lock()["skills"]["alpha"]["computedHash"],
        fx.folder_hash(&format!("skills{MAIN_SEPARATOR}alpha"))
    );
    assert!(fx.project_installed("alpha").contains("alpha-v1"));
}

#[test]
fn project_update_still_discovers_new_skills_with_pinned_commit_when_discover_flag() {
    // upstream: still clones when --discover is passed even if the remote HEAD
    // matches the pin — observable because the new skill gets installed.
    let fx = Fx::new();
    fx.skill(&format!("skills{MAIN_SEPARATOR}alpha"), "alpha", "alpha-v1");
    fx.commit("v1");
    fx.add_project("alpha");
    pin_project_commit(&fx);

    fx.skill(&format!("skills{MAIN_SEPARATOR}beta"), "beta", "beta-v1");
    fx.commit("beta");
    let r = fx.cli(&["update", "-p", "-y", "--discover"]);
    ok(&r);
    assert!(
        fx.project_lock()["skills"].get("beta").is_some(),
        "{}",
        r.stdout
    );
    assert!(fx
        .project
        .join(format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}beta{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
    assert!(fx.project_installed("alpha").contains("alpha-v1"));
}

// ---------------------------------------------------------------------------
// CLI: skillPath casing self-healing (clone-path equivalents of the upstream
// GitHub Trees cases; tree-internal assertions have no seam — see header)
// Case-only renames and coexisting case variants require a case-sensitive
// filesystem, so these run on Linux only.
// ---------------------------------------------------------------------------

#[cfg(target_os = "linux")]
#[test]
fn global_update_heals_skill_path_casing_on_update() {
    let fx = Fx::new();
    fx.skill("logs-support", "logs-support", "v1");
    fx.commit("v1");
    fx.add_global("logs-support");
    assert_eq!(
        fx.global_lock()["skills"]["logs-support"]["skillPath"],
        "logs-support/SKILL.md"
    );

    fs::rename(
        fx.repo
            .join(format!("logs-support{MAIN_SEPARATOR}SKILL.md")),
        fx.repo
            .join(format!("logs-support{MAIN_SEPARATOR}skill.md")),
    )
    .unwrap();
    fx.skill_file("logs-support", "skill.md", "logs-support", "v2");
    fx.commit("lowercase rename plus v2");

    let r = fx.cli(&["update", "-g", "-y"]);
    ok(&r);
    assert_eq!(
        fx.global_lock()["skills"]["logs-support"]["skillPath"],
        "logs-support/skill.md"
    );
    assert!(fx.global_installed_any("logs-support").contains("v2"));
}

#[cfg(target_os = "linux")]
#[test]
fn global_check_does_not_heal_casing_but_update_does() {
    let fx = Fx::new();
    fx.skill("logs-support", "logs-support", "v1");
    fx.commit("v1");
    fx.add_global("logs-support");

    // Case-only rename, identical content (hash unchanged).
    fs::rename(
        fx.repo
            .join(format!("logs-support{MAIN_SEPARATOR}SKILL.md")),
        fx.repo
            .join(format!("logs-support{MAIN_SEPARATOR}skill.md")),
    )
    .unwrap();
    fx.commit("lowercase rename only");

    let _check = fx.cli(&["check", "-g"]);
    assert_eq!(
        fx.global_lock()["skills"]["logs-support"]["skillPath"],
        "logs-support/SKILL.md",
        "check mode must not heal the locked path"
    );

    let r = fx.cli(&["update", "-g", "-y"]);
    ok(&r);
    assert_eq!(
        fx.global_lock()["skills"]["logs-support"]["skillPath"],
        "logs-support/skill.md"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn global_update_skips_ambiguous_case_variant_paths() {
    // upstream: falls back to clone when multiple case-variant paths exist in the
    // tree. Observable clone outcome: ambiguous skills are skipped, neither
    // deleted nor migrated to either variant.
    let fx = Fx::new();
    fx.skill("logs-support", "logs-support", "v1");
    fx.commit("v1");
    fx.add_global("logs-support");

    fs::remove_file(
        fx.repo
            .join(format!("logs-support{MAIN_SEPARATOR}SKILL.md")),
    )
    .unwrap();
    fx.skill_file("Logs-Support", "skill.md", "logs-support", "v2");
    fx.skill_file("logs-support", "Skill.md", "logs-support", "v3");
    fx.commit("case variants");

    let r = fx.cli(&["update", "-g", "-y"]);
    ok(&r);
    assert!(
        r.stdout.contains("Multiple current paths match"),
        "{}",
        r.stdout
    );
    assert_eq!(
        fx.global_lock()["skills"]["logs-support"]["skillPath"],
        "logs-support/SKILL.md"
    );
    assert!(fx.global_installed("logs-support").contains("v1"));
}
