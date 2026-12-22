//!
//! Deviations from upstream mock mechanics (not outcomes):
//! - The upstream interactive cases mock `detectInstalledAgents`, the
//!   `@clack/prompts` scope/mode/confirm selects, the search-multiselect
//!   (returning locked agents plus antigravity whenever it is offered),
//!   and the Well-Known provider. The CLI port drives the real prompts
//!   with keystrokes via `run_cli_with_input`: Ctrl+N (`\u{e}`) + Enter
//!   for Global, Enter for Project, search query + space + backspaces
//!   to toggle `antigravity` in the agent prompt, Enter for the
//!   `Installation method` prompt (first option Symlink, the value the
//!   upstream select mock returns), and `y` for `Proceed with installation?`.
//!   Detected agents are produced with real marker paths: `~/.claude`
//!   and `~/.codex` in home, and for Eve a project `agent/` dir plus a
//!   `package.json` depending on `eve` (the upstream mock declinable Eve
//!   confirm is answered with `n`).
//! - The mocked Well-Known source is replaced by a local HTTP server
//!   (`TcpListener`) serving the index at
//!   `/.well-known/agent-skills/index.json` and the skill at
//!   `/.well-known/agent-skills/probe-skill/SKILL.md`.
//! - upstream asserts on mock call order (`scopeAskedFirst`) and on the
//!   search-multiselect `items` (`offered`); the CLI port asserts the
//!   rendered stdout: `Installation scope` appears before
//!   `Which agents do you want to install to?`, and the offered label
//!   `Antigravity` (with its `.gemini/config/skills` hint) is rendered
//!   after toggling it in global mode, while a project-mode search for
//!   `antigravity` renders `No matches found` and no `Antigravity` label.
mod common;
use common::*;
use skills::agents::definitions::reads_canonical_globally;
use skills::types::AgentType;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{PathBuf, MAIN_SEPARATOR};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

const SKILL_CONTENT: &str = "---\nname: probe-skill\ndescription: Probe\n---\nBody\n";
const AGENT_PROMPT: &str = "Which agents do you want to install to?";

fn install(
    agent_args: &[&str],
    home_dirs: &[&str],
    home_files: &[(&str, &str)],
) -> (tempfile::TempDir, PathBuf, CliResult) {
    let root = tempfile::tempdir().expect("temp root");
    let home = root.path().join("home");
    fs::create_dir_all(&home).expect("home directory");
    for dir in home_dirs {
        fs::create_dir_all(home.join(dir)).expect("agent marker directory");
    }
    for (path, content) in home_files {
        write_file(&home.join(path), content);
    }
    let source = root
        .path()
        .join(format!("source{MAIN_SEPARATOR}probe-skill"));
    write_file(&source.join("SKILL.md"), SKILL_CONTENT);
    let mut args = vec!["add", source.to_str().expect("source path"), "-g", "-y"];
    if !agent_args.is_empty() {
        args.push("-a");
        args.extend_from_slice(agent_args);
    }
    let overrides = env_of(&[
        ("HOME", home.to_str().expect("home path")),
        ("USERPROFILE", home.to_str().expect("home path")),
    ]);
    let result = run_cli(&args, Some(root.path()), Some(&overrides), None, None);
    (root, home, result)
}

#[test]
fn antigravity_does_not_read_canonical_dir_globally() {
    assert!(!reads_canonical_globally(AgentType::Antigravity));
    assert!(!reads_canonical_globally(AgentType::AntigravityCli));
    assert!(reads_canonical_globally(AgentType::Codex));
    assert!(reads_canonical_globally(AgentType::GithubCopilot));
}

#[test]
fn copies_to_gemini_config_when_installed_alone() {
    let (_root, home, result) = install(&["antigravity-cli"], &[], &[]);
    assert_eq!(result.exit_code, 0);
    let target = home.join(format!(
        ".gemini{MAIN_SEPARATOR}config{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}probe-skill"
    ));
    assert!(target.join("SKILL.md").exists());
    assert!(!fs::symlink_metadata(&target)
        .unwrap()
        .file_type()
        .is_symlink());
}

#[test]
fn links_gemini_config_to_canonical_copy_beside_other_agents() {
    let (_root, home, result) = install(&["antigravity", "codex", "claude-code"], &[], &[]);
    assert_eq!(result.exit_code, 0);
    let canonical = home.join(format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}probe-skill"
    ));
    let target = home.join(format!(
        ".gemini{MAIN_SEPARATOR}config{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}probe-skill"
    ));
    assert!(canonical.join("SKILL.md").exists());
    assert!(fs::symlink_metadata(&target)
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(
        fs::canonicalize(target).unwrap(),
        fs::canonicalize(canonical).unwrap()
    );
}

#[test]
fn links_gemini_config_when_other_agent_reads_agents_skills() {
    let (_root, home, result) = install(&["antigravity", "codex"], &[], &[]);
    assert_eq!(result.exit_code, 0);
    let canonical = home.join(format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}probe-skill"
    ));
    let target = home.join(format!(
        ".gemini{MAIN_SEPARATOR}config{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}probe-skill"
    ));
    assert!(canonical.join("SKILL.md").exists());
    assert!(fs::symlink_metadata(&target)
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(
        fs::canonicalize(target).unwrap(),
        fs::canonicalize(canonical).unwrap()
    );
}

#[test]
fn does_not_install_antigravity_when_not_requested_or_detected() {
    let (_root, home, _) = install(&[], &[".claude"], &[]);
    assert!(home
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}probe-skill{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
    assert!(home
        .join(format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}probe-skill"
        ))
        .exists());
    assert!(!home
        .join(format!(
            ".gemini{MAIN_SEPARATOR}config{MAIN_SEPARATOR}skills"
        ))
        .exists());
}

#[test]
fn installs_antigravity_when_detected() {
    let (_root, home, _) = install(
        &[],
        &[".claude", &format!(".gemini{MAIN_SEPARATOR}antigravity")],
        &[],
    );
    assert!(home
        .join(format!(".gemini{MAIN_SEPARATOR}config{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}probe-skill{MAIN_SEPARATOR}SKILL.md"))
        .exists());
}

#[test]
fn installs_when_antigravity_ide_marker_exists() {
    let (_root, home, result) = install(
        &[],
        &[
            ".claude",
            &format!(".gemini{MAIN_SEPARATOR}antigravity-ide"),
        ],
        &[],
    );
    assert_eq!(result.exit_code, 0);
    assert!(home
        .join(format!(".gemini{MAIN_SEPARATOR}config{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}probe-skill{MAIN_SEPARATOR}SKILL.md"))
        .exists());
}

#[test]
fn installs_when_gemini_config_skills_directory_exists() {
    let (_root, home, result) = install(
        &[],
        &[
            ".claude",
            &format!(".gemini{MAIN_SEPARATOR}config{MAIN_SEPARATOR}skills"),
        ],
        &[],
    );
    assert_eq!(result.exit_code, 0);
    assert!(home
        .join(format!(".gemini{MAIN_SEPARATOR}config{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}probe-skill{MAIN_SEPARATOR}SKILL.md"))
        .exists());
}

#[test]
fn installs_when_gemini_config_file_exists() {
    let (_root, home, result) = install(
        &[],
        &[".claude"],
        &[(
            &format!(".gemini{MAIN_SEPARATOR}config{MAIN_SEPARATOR}config.json"),
            "{}",
        )],
    );
    assert_eq!(result.exit_code, 0);
    assert!(home
        .join(format!(".gemini{MAIN_SEPARATOR}config{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}probe-skill{MAIN_SEPARATOR}SKILL.md"))
        .exists());
}

#[test]
fn does_not_detect_antigravity_from_gemini_cli_skills_only() {
    let (_root, home, result) = install(
        &[],
        &[".claude", &format!(".gemini{MAIN_SEPARATOR}skills")],
        &[],
    );
    assert_eq!(result.exit_code, 0);
    assert!(home
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}probe-skill{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
    assert!(!home
        .join(format!(
            ".gemini{MAIN_SEPARATOR}config{MAIN_SEPARATOR}skills"
        ))
        .exists());
}

#[test]
fn keeps_universal_agent_in_canonical_directory() {
    let (_root, home, result) = install(&["github-copilot"], &[], &[]);
    assert_eq!(result.exit_code, 0);
    assert!(home
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}probe-skill{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
    assert!(!home
        .join(format!(
            ".copilot{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}probe-skill"
        ))
        .exists());
}

// ---------------------------------------------------------------------------
// Interactive add without a scope flag (upstream `describe` block).
// upstream mocks: prompts.select -> host.scope for 'Installation scope'
// (true = Global, false = Project) and 'symlink' otherwise;
// prompts.confirm -> true only for 'Proceed with installation?'
// (so the Eve confirm is declined); searchMultiselect returns the
// locked agents plus 'antigravity' whenever it is among the offered
// items. CLI keystrokes below reproduce those answers exactly.
// ---------------------------------------------------------------------------

struct InteractiveFixture {
    _root: tempfile::TempDir,
    home: PathBuf,
    project: PathBuf,
    source: PathBuf,
}

impl InteractiveFixture {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("temp root");
        let home = root.path().join("home");
        let project = root.path().join("project");
        let source = root
            .path()
            .join(format!("source{MAIN_SEPARATOR}probe-skill"));
        fs::create_dir_all(&home).expect("home directory");
        fs::create_dir_all(&project).expect("project directory");
        write_file(&source.join("SKILL.md"), SKILL_CONTENT);
        Self {
            _root: root,
            home,
            project,
            source,
        }
    }

    fn env(&self) -> std::collections::HashMap<String, String> {
        env_of(&[
            ("HOME", self.home.to_str().unwrap()),
            ("USERPROFILE", self.home.to_str().unwrap()),
            (
                "XDG_STATE_HOME",
                self.home
                    .join(format!(".local{MAIN_SEPARATOR}state"))
                    .to_str()
                    .unwrap(),
            ),
        ])
    }

    /// upstream `detected: ['claude-code', 'codex']` via real home markers.
    fn mark_claude_and_codex(&self) {
        fs::create_dir_all(self.home.join(".claude")).unwrap();
        fs::create_dir_all(self.home.join(".codex")).unwrap();
    }

    /// upstream `detected: ['eve', 'claude-code']`: claude in home, Eve from a
    /// project `agent/` dir and a `package.json` depending on `eve`.
    fn mark_eve_and_claude(&self) {
        fs::create_dir_all(self.home.join(".claude")).unwrap();
        fs::create_dir_all(self.project.join("agent")).unwrap();
        write_file(
            &self.project.join("package.json"),
            "{\"dependencies\":{\"eve\":\"1\"}}",
        );
    }

    fn global_canonical_skill_md(&self) -> PathBuf {
        self.home.join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}probe-skill{MAIN_SEPARATOR}SKILL.md"
        ))
    }

    fn gemini_skill(&self) -> PathBuf {
        self.home.join(format!(
            ".gemini{MAIN_SEPARATOR}config{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}probe-skill"
        ))
    }
}

/// Search-multiselect keystrokes: type `query`, space to toggle the first
/// match, then backspace the query away.
fn toggle(query: &str) -> String {
    format!("{} {}", query, "\u{7f}".repeat(query.len()))
}

/// 'Installation scope' select: Ctrl+N moves Project -> Global, Enter confirms.
const SCOPE_GLOBAL: &str = "\u{e}\r";
/// 'Installation scope' select: Enter picks the first option, Project.
const SCOPE_PROJECT: &str = "\r";
/// Enter submits the agent prompt, Enter picks the first 'Installation
/// method' option (Symlink, the upstream select mock's return), `y` confirms.
const SUBMIT_MODE_CONFIRM: &str = "\r\ry";

/// upstream `scopeAskedFirst`: the scope prompt is invoked before the agent prompt.
fn assert_scope_prompt_before_agent_prompt(result: &CliResult) {
    assert!(
        result.stdout.contains("Installation scope"),
        "stdout={}",
        result.stdout
    );
    assert!(
        result.stdout.contains(AGENT_PROMPT),
        "stdout={}",
        result.stdout
    );
    let scope_pos = result.stdout.find("Installation scope").unwrap();
    let agent_pos = result.stdout.find(AGENT_PROMPT).unwrap();
    assert!(
        scope_pos < agent_pos,
        "scope prompt must precede agent prompt: scope_pos={scope_pos} agent_pos={agent_pos}\nstdout={}",
        result.stdout
    );
}

#[test]
fn interactive_global_add_lets_detected_claude_and_codex_pick_antigravity() {
    // upstream it.each(['claude-code', 'codex']): offered contains 'antigravity'.
    let f = InteractiveFixture::new();
    f.mark_claude_and_codex();

    let mut input = String::from(SCOPE_GLOBAL);
    input.push_str(&toggle("antigravity"));
    input.push_str(SUBMIT_MODE_CONFIRM);
    let result = run_cli_with_input(
        &["add", f.source.to_str().unwrap()],
        &input,
        Some(&f.project),
        Some(&f.env()),
    );

    assert_eq!(
        result.exit_code, 0,
        "stdout={}\nstderr={}",
        result.stdout, result.stderr
    );
    assert_scope_prompt_before_agent_prompt(&result);
    // Offered output contains antigravity (label + global hint rendered
    // by the search toggle) and it was picked.
    assert!(
        result.stdout.contains("Antigravity"),
        "stdout={}",
        result.stdout
    );
    assert!(
        result.stdout.contains(".gemini/config/skills"),
        "stdout={}",
        result.stdout
    );
    assert!(
        result.stdout.contains("Installation method"),
        "stdout={}",
        result.stdout
    );
    assert!(f.global_canonical_skill_md().exists());
    assert!(f.gemini_skill().join("SKILL.md").exists());
    // upstream select mock returns 'symlink': the gemini entry links to canonical.
    assert!(fs::symlink_metadata(f.gemini_skill())
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(
        fs::canonicalize(f.gemini_skill()).unwrap(),
        fs::canonicalize(f.home.join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}probe-skill"
        )))
        .unwrap()
    );
    assert_eq!(
        fs::read_to_string(f.gemini_skill().join("SKILL.md")).unwrap(),
        SKILL_CONTENT
    );
}

#[test]
fn interactive_global_add_declines_detected_eve_and_picks_antigravity() {
    // upstream it.each(['eve', 'claude-code']): the mocked confirm declines the
    // detected Eve (only 'Proceed with installation?' confirms), which
    // falls back to the agent prompt; offered contains 'antigravity'.
    let f = InteractiveFixture::new();
    f.mark_eve_and_claude();

    let mut input = String::from("n"); // decline Eve project-exclusive confirm
    input.push_str(SCOPE_GLOBAL);
    input.push_str(&toggle("antigravity"));
    input.push_str(SUBMIT_MODE_CONFIRM);
    let result = run_cli_with_input(
        &["add", f.source.to_str().unwrap()],
        &input,
        Some(&f.project),
        Some(&f.env()),
    );

    assert_eq!(
        result.exit_code, 0,
        "stdout={}\nstderr={}",
        result.stdout, result.stderr
    );
    assert!(
        result
            .stdout
            .contains("Detected an eve project. Install probe-skill for your eve agent to use?"),
        "stdout={}",
        result.stdout
    );
    assert_scope_prompt_before_agent_prompt(&result);
    assert!(
        result.stdout.contains("Antigravity"),
        "stdout={}",
        result.stdout
    );
    assert!(
        result.stdout.contains(".gemini/config/skills"),
        "stdout={}",
        result.stdout
    );
    assert!(f.global_canonical_skill_md().exists());
    assert!(f.gemini_skill().join("SKILL.md").exists());
    assert_eq!(
        fs::read_to_string(f.gemini_skill().join("SKILL.md")).unwrap(),
        SKILL_CONTENT
    );
}

// Minimal HTTP/1.1 Well-Known server (index + SKILL.md), as in
// tests/src_commands_add_add-global-scope.rs.
struct WkServer {
    url: String,
    shutdown: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl WkServer {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let shutdown = Arc::new(AtomicBool::new(false));
        let thread_shutdown = shutdown.clone();
        let index_body =
            r#"{"skills":[{"name":"probe-skill","description":"Probe","files":["SKILL.md"]}]}"#;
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
                    let req = String::from_utf8_lossy(&buf);
                    let path = req.split_whitespace().nth(1).unwrap_or("").to_string();
                    let (status, ctype, body) = if path == "/.well-known/agent-skills/index.json" {
                        (200, "application/json", index_body.to_string())
                    } else if path == "/.well-known/agent-skills/probe-skill/SKILL.md" {
                        (200, "text/plain", SKILL_CONTENT.to_string())
                    } else {
                        (404, "text/plain", String::new())
                    };
                    let resp = format!(
                        "HTTP/1.1 {status} X\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => {
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        });
        Self {
            url: format!("http://127.0.0.1:{port}"),
            shutdown,
            handle: Some(handle),
        }
    }
}

impl Drop for WkServer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

#[test]
fn interactive_global_add_from_well_known_source_picks_antigravity() {
    // upstream: wellKnownProvider.discoverSkills spy returns probe-skill with
    // content `---\nname: probe-skill\ndescription: Probe\n---\nBody\n`
    // from https://skills.example.com; detected ['claude-code', 'codex'],
    // scope Global. The TcpListener server serves the same index + skill.
    let f = InteractiveFixture::new();
    f.mark_claude_and_codex();
    let server = WkServer::start();

    let mut input = String::from(SCOPE_GLOBAL);
    input.push_str(&toggle("antigravity"));
    input.push_str(SUBMIT_MODE_CONFIRM);
    let result = run_cli_with_input(
        &["add", &server.url],
        &input,
        Some(&f.project),
        Some(&f.env()),
    );

    assert_eq!(
        result.exit_code, 0,
        "stdout={}\nstderr={}",
        result.stdout, result.stderr
    );
    assert_scope_prompt_before_agent_prompt(&result);
    assert!(
        result.stdout.contains("Antigravity"),
        "stdout={}",
        result.stdout
    );
    assert!(
        result.stdout.contains(".gemini/config/skills"),
        "stdout={}",
        result.stdout
    );
    assert!(f.gemini_skill().join("SKILL.md").exists());
    assert_eq!(
        fs::read_to_string(f.gemini_skill().join("SKILL.md")).unwrap(),
        SKILL_CONTENT
    );
    assert_eq!(
        fs::read_to_string(f.global_canonical_skill_md()).unwrap(),
        SKILL_CONTENT
    );
}

#[test]
fn interactive_project_add_keeps_project_agent_prompt_without_antigravity() {
    // upstream: detected ['claude-code', 'codex'], scope Project (false):
    // offered does NOT contain 'antigravity'; the skill lands in the
    // project's .agents/skills and ~/.gemini is absent. No scope/agent
    // flags: `add <source>` only, exactly as upstream calls runAdd([source], {}).
    let f = InteractiveFixture::new();
    f.mark_claude_and_codex();

    // Probe the project prompt: searching "antigravity" must match
    // nothing (it is covered by the canonical project dir, not offered),
    // then clear the query and submit the preselected detected agents.
    let mut input = String::from(SCOPE_PROJECT);
    input.push_str("antigravity");
    input.push_str(&"\u{7f}".repeat("antigravity".len()));
    input.push_str(SUBMIT_MODE_CONFIRM);
    let result = run_cli_with_input(
        &["add", f.source.to_str().unwrap()],
        &input,
        Some(&f.project),
        Some(&f.env()),
    );

    assert_eq!(
        result.exit_code, 0,
        "stdout={}\nstderr={}",
        result.stdout, result.stderr
    );
    assert_scope_prompt_before_agent_prompt(&result);
    assert!(
        result.stdout.contains("No matches found"),
        "stdout={}",
        result.stdout
    );
    assert!(
        !result.stdout.contains("Antigravity"),
        "stdout={}",
        result.stdout
    );
    assert!(f
        .project
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}probe-skill{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
    assert!(!f.home.join(".gemini").exists());
    // Project scope installs nothing into the home canonical directory.
    assert!(!f.global_canonical_skill_md().exists());
    assert_eq!(
        fs::read_to_string(f.project.join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}probe-skill{MAIN_SEPARATOR}SKILL.md"
        )))
        .unwrap(),
        SKILL_CONTENT
    );
}
