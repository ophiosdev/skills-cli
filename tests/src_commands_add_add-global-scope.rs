//!
//! upstream cases: 8 (two `it.each` pairs, one `it.each` pair, named Eve, and
//! globally-supported-only offerings).
//!
//! Deviations from upstream mock mechanics (not outcomes):
//! - upstream mocks `@clack/prompts` (`confirm`/`select` -> Global/yes),
//!   `searchMultiselect`, `detectInstalledAgents` / `detectAgent`, and the
//!   Well-Known provider (`discoverSkills` spy). The CLI port drives the
//!   real prompts with keystrokes via `run_cli_with_input`: search queries
//!   + space toggles + backspaces for the multiselect, Ctrl+N (`\u{e}`,
//!     mapped to Down by `configurePromptKeybindings`) + Enter for the
//!     `Installation scope` select, and `y` for `Proceed with installation?`.
//!     upstream mocks return exactly the picked agents; the real prompt preselects
//!     the default agents (claude-code/opencode/codex/grok), so the pick
//!     sequences toggle the unwanted defaults off and keep/toggle the wanted
//!     agents on (same technique as `tests/sync-agent-memory.rs`).
//! - Detected agents are produced with real marker paths: none (empty
//!   home/project), `promptscript.yaml` in the project for PromptScript.
//! - The mocked Well-Known source is replaced by a local HTTP server
//!   (`TcpListener`, as in `tests/update-placement.rs`) serving the v1
//!   index at `/.well-known/agent-skills/index.json` and the skill at
//!   `/.well-known/agent-skills/global-scope-skill/SKILL.md`.
//! - upstream asserts on mock calls (`log.message`, `log.info`, `multiselect`
//!   not called, `process.exitCode`); the CLI port asserts the rendered
//!   stdout lines, absence of the Eve subagent prompt text, installed
//!   file contents, and exact exit codes.

mod common;
use common::*;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf, MAIN_SEPARATOR};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

const SKILL_NAME: &str = "global-scope-skill";
const CONTENT: &str = "---\nname: global-scope-skill\ndescription: Global scope regression\n---\n";

/// Minimal HTTP/1.1 Well-Known server on a thread (v1 index + SKILL.md).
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
        let index_body = serde_json::json!({
            "skills": [{ "name": SKILL_NAME, "description": "Global scope regression", "files": ["SKILL.md"] }]
        })
        .to_string();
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
                        (200, "application/json", index_body.clone())
                    } else if path == "/.well-known/agent-skills/global-scope-skill/SKILL.md" {
                        (200, "text/plain", CONTENT.to_string())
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

struct Fixture {
    _root: tempfile::TempDir,
    home: PathBuf,
    project: PathBuf,
    local_source: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("tempdir");
        let home = root.path().join("home");
        let project = root.path().join("project");
        let local_source = root.path().join("source");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        // upstream writes the exact frontmatter-only content as SKILL.md.
        let skill_md = make_skill(&local_source, SKILL_NAME, "Global scope regression");
        std::fs::write(&skill_md, CONTENT).unwrap();
        Self {
            _root: root,
            home,
            project,
            local_source,
        }
    }

    fn env(&self) -> std::collections::HashMap<String, String> {
        env_of(&[
            ("HOME", self.home.to_str().unwrap()),
            ("USERPROFILE", self.home.to_str().unwrap()),
        ])
    }

    /// upstream `getCanonicalPath(name, { global: true })` under the isolated HOME.
    fn installed_skill_md(&self) -> PathBuf {
        self.home
            .join(format!(".agents{MAIN_SEPARATOR}skills"))
            .join(SKILL_NAME)
            .join("SKILL.md")
    }

    fn detect_promptscript(&self) {
        write_file(&self.project.join("promptscript.yaml"), "{}\n");
    }
}

/// Search-multiselect keystrokes: type `query`, space to toggle the first
/// match, then backspace the query away. Toggling a preselected default
/// deselects it; toggling an unselected agent selects it.
fn toggle(query: &str) -> String {
    format!("{} {}", query, "\u{7f}".repeat(query.len()))
}

/// Keystrokes picking exactly {codex, promptscript} from the default
/// preselection {claude-code, opencode, codex, grok}: codex stays
/// preselected, promptscript is toggled on, the other defaults are toggled off.
fn pick_codex_and_promptscript() -> String {
    let mut input = String::new();
    input.push_str(&toggle("claude-code"));
    input.push_str(&toggle("opencode"));
    input.push_str(&toggle("grok"));
    input.push_str(&toggle("promptscript"));
    input
}

/// Keystrokes picking exactly {codex} from the default preselection.
fn pick_codex_only() -> String {
    let mut input = String::new();
    input.push_str(&toggle("claude-code"));
    input.push_str(&toggle("opencode"));
    input.push_str(&toggle("grok"));
    input
}

/// 'Installation scope' select: Ctrl+N moves Project -> Global, Enter confirms.
const SCOPE_GLOBAL: &str = "\u{e}\r";
/// 'Proceed with installation?' confirm.
const CONFIRM_YES: &str = "y";

fn installing_to_lines(stdout: &str) -> Vec<String> {
    // Clack log.info lines carry a leading "●  " glyph (upstream same);
    // strip box glyphs before matching the message start.
    stdout
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim_start_matches(['●', '│', ' ']);
            trimmed
                .starts_with("Installing to")
                .then(|| trimmed.to_string())
        })
        .collect()
}

fn no_global_dir_lines(stdout: &str) -> Vec<String> {
    stdout
        .lines()
        .filter(|line| line.ends_with(": no global skills directory"))
        .map(|line| line.to_string())
        .collect()
}

// ---------------------------------------------------------------------------
// keeps agents picked before choosing Global (local + well-known)
// upstream: searchMultiselect mockResolvedValueOnce(['codex', 'promptscript']),
// prompts.select (scope) -> true (Global), prompts.confirm -> true.
// With no detected agents the picker has no locked section and runs before
// the scope prompt; PromptScript is then kept (explicit prompt pick) and
// fails globally, while codex installs. process.exitCode === 1.
// ---------------------------------------------------------------------------

#[test]
fn keeps_agents_picked_before_choosing_global_for_a_local_source() {
    let f = Fixture::new();
    // No detected agents: empty home/project markers (upstream detect -> []).

    let mut input = pick_codex_and_promptscript();
    input.push_str(SCOPE_GLOBAL);
    input.push_str(CONFIRM_YES);
    let result = run_cli_with_input(
        &["add", f.local_source.to_str().unwrap(), "--copy"],
        &input,
        Some(&f.project),
        Some(&f.env()),
    );

    assert_eq!(
        result.exit_code, 1,
        "stdout={}\nstderr={}",
        result.stdout, result.stderr
    );
    assert_eq!(
        std::fs::read_to_string(f.installed_skill_md()).unwrap(),
        CONTENT
    );
    let combined = format!("{}{}", result.stdout, result.stderr);
    assert!(
        combined.contains("PromptScript does not support global skill installation"),
        "combined={combined}"
    );
    assert!(
        result
            .stdout
            .contains("Which agents do you want to install to?"),
        "stdout={}",
        result.stdout
    );
    assert!(
        result.stdout.contains("Installation scope"),
        "stdout={}",
        result.stdout
    );
    assert!(
        result.stdout.contains("Proceed with installation?"),
        "stdout={}",
        result.stdout
    );
    // The source copy itself is untouched.
    assert_eq!(
        std::fs::read_to_string(f.local_source.join("SKILL.md")).unwrap(),
        CONTENT
    );
}

#[test]
fn keeps_agents_picked_before_choosing_global_for_a_well_known_source() {
    let f = Fixture::new();
    let server = WkServer::start();

    let mut input = pick_codex_and_promptscript();
    input.push_str(SCOPE_GLOBAL);
    input.push_str(CONFIRM_YES);
    let result = run_cli_with_input(
        &["add", &server.url, "--copy"],
        &input,
        Some(&f.project),
        Some(&f.env()),
    );

    assert_eq!(
        result.exit_code, 1,
        "stdout={}\nstderr={}",
        result.stdout, result.stderr
    );
    assert_eq!(
        std::fs::read_to_string(f.installed_skill_md()).unwrap(),
        CONTENT
    );
    let combined = format!("{}{}", result.stdout, result.stderr);
    assert!(
        combined.contains("PromptScript does not support global skill installation"),
        "combined={combined}"
    );
    assert!(
        result
            .stdout
            .contains("Which agents do you want to install to?"),
        "stdout={}",
        result.stdout
    );
    assert!(
        result.stdout.contains("Installation scope"),
        "stdout={}",
        result.stdout
    );
    assert!(
        result.stdout.contains("Proceed with installation?"),
        "stdout={}",
        result.stdout
    );
}

// ---------------------------------------------------------------------------
// reports final Well-Known targets after choosing Global
// upstream: detectInstalledAgents -> ['promptscript']; prompts.select -> Global.
// ---------------------------------------------------------------------------

#[test]
fn reports_final_well_known_targets_after_choosing_global_with_agent_detection() {
    let f = Fixture::new();
    f.detect_promptscript();
    let server = WkServer::start();

    let mut input = String::from(SCOPE_GLOBAL);
    input.push_str(CONFIRM_YES);
    let result = run_cli_with_input(
        &["add", &server.url, "--copy"],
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
        result.stdout.contains("Installation scope"),
        "stdout={}",
        result.stdout
    );

    // upstream (automatic 'detected'): exactly one destination line, matching
    // /^Installing to: .*\bCodex\b/ and not containing PromptScript.
    let destinations = installing_to_lines(&result.stdout);
    assert_eq!(destinations.len(), 1, "stdout={}", result.stdout);
    assert!(
        destinations[0].starts_with("Installing to: "),
        "line={}",
        destinations[0]
    );
    assert!(
        destinations[0].contains("Codex"),
        "line={}",
        destinations[0]
    );
    assert!(
        !destinations[0].contains("PromptScript"),
        "line={}",
        destinations[0]
    );

    // One skip notice line; PromptScript is the skipped automatic agent.
    let skipped = no_global_dir_lines(&result.stdout);
    assert_eq!(
        skipped,
        vec!["Skipping PromptScript: no global skills directory".to_string()]
    );

    // upstream: prompts.log.error not called -> no unsupported-global failure text.
    let combined = format!("{}{}", result.stdout, result.stderr);
    assert!(
        !combined.contains("does not support global skill installation"),
        "combined={combined}"
    );

    assert_eq!(
        std::fs::read_to_string(f.installed_skill_md()).unwrap(),
        CONTENT
    );
}

#[test]
fn reports_final_well_known_targets_after_choosing_global_with_the_agent_wildcard() {
    let f = Fixture::new();
    f.detect_promptscript();
    let server = WkServer::start();

    // upstream globalAgentCount: Object.values(agents) filtered to those with a
    // globalSkillsDir. Of the 79 agent specs only eve and promptscript
    // declare `globalSkillsDir: undefined`, so the count is 77.
    const GLOBAL_AGENT_COUNT: usize = 77;

    let mut input = String::from(SCOPE_GLOBAL);
    input.push_str(CONFIRM_YES);
    let result = run_cli_with_input(
        &["add", &server.url, "--copy", "--agent", "*"],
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
        result.stdout.contains("Installation scope"),
        "stdout={}",
        result.stdout
    );

    let destinations = installing_to_lines(&result.stdout);
    assert_eq!(
        destinations,
        vec![format!("Installing to all {GLOBAL_AGENT_COUNT} agents")],
        "stdout={}",
        result.stdout
    );
    assert!(
        !destinations[0].contains("PromptScript"),
        "line={}",
        destinations[0]
    );

    let skipped = no_global_dir_lines(&result.stdout);
    assert_eq!(skipped.len(), 1, "stdout={}", result.stdout);
    assert!(skipped[0].contains("PromptScript"), "line={}", skipped[0]);
    assert!(skipped[0].contains("Eve"), "line={}", skipped[0]);

    let combined = format!("{}{}", result.stdout, result.stderr);
    assert!(
        !combined.contains("does not support global skill installation"),
        "combined={combined}"
    );

    assert_eq!(
        std::fs::read_to_string(f.installed_skill_md()).unwrap(),
        CONTENT
    );
}

// ---------------------------------------------------------------------------
// skips the automatic Eve subagent prompt when Global is selected
// upstream it.each([true, undefined]): --agent '*' with global preset, or the
// scope select answering Global. prompts.multiselect (Eve subagents, with
// agent/subagents/research present) must not be called.
// ---------------------------------------------------------------------------

fn create_eve_subagents(project: &Path) {
    std::fs::create_dir_all(project.join(format!(
        "agent{MAIN_SEPARATOR}subagents{MAIN_SEPARATOR}research"
    )))
    .unwrap();
}

#[test]
fn skips_the_automatic_eve_subagent_prompt_when_global_is_selected_by_flag() {
    let f = Fixture::new();
    create_eve_subagents(&f.project);

    let result = run_cli_with_input(
        &[
            "add",
            f.local_source.to_str().unwrap(),
            "--agent",
            "*",
            "--global",
            "--copy",
        ],
        CONFIRM_YES,
        Some(&f.project),
        Some(&f.env()),
    );

    assert_eq!(
        result.exit_code, 0,
        "stdout={}\nstderr={}",
        result.stdout, result.stderr
    );
    assert!(
        !result
            .stdout
            .contains("Where should Eve skills be installed?"),
        "stdout={}",
        result.stdout
    );
    assert!(
        !result.stdout.contains("Root agent"),
        "stdout={}",
        result.stdout
    );
    assert!(
        !result.stdout.contains("Installation scope"),
        "stdout={}",
        result.stdout
    );
    assert_eq!(
        std::fs::read_to_string(f.installed_skill_md()).unwrap(),
        CONTENT
    );
    assert!(!f
        .project
        .join(format!("agent{MAIN_SEPARATOR}skills"))
        .join(SKILL_NAME)
        .exists());
}

#[test]
fn skips_the_automatic_eve_subagent_prompt_when_global_is_selected_by_the_scope_prompt() {
    let f = Fixture::new();
    create_eve_subagents(&f.project);

    let mut input = String::from(SCOPE_GLOBAL);
    input.push_str(CONFIRM_YES);
    let result = run_cli_with_input(
        &[
            "add",
            f.local_source.to_str().unwrap(),
            "--agent",
            "*",
            "--copy",
        ],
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
        result.stdout.contains("Installation scope"),
        "stdout={}",
        result.stdout
    );
    assert!(
        !result
            .stdout
            .contains("Where should Eve skills be installed?"),
        "stdout={}",
        result.stdout
    );
    assert!(
        !result.stdout.contains("Root agent"),
        "stdout={}",
        result.stdout
    );
    assert_eq!(
        std::fs::read_to_string(f.installed_skill_md()).unwrap(),
        CONTENT
    );
    assert!(!f
        .project
        .join(format!("agent{MAIN_SEPARATOR}skills"))
        .join(SKILL_NAME)
        .exists());
}

// ---------------------------------------------------------------------------
// named Eve is reported unsupported globally without a subagent prompt
// ---------------------------------------------------------------------------

#[test]
fn reports_named_eve_as_unsupported_globally_without_asking_for_a_project_subagent() {
    let f = Fixture::new();
    create_eve_subagents(&f.project);

    let result = run_cli_with_input(
        &[
            "add",
            f.local_source.to_str().unwrap(),
            "--agent",
            "eve",
            "--global",
            "--copy",
        ],
        CONFIRM_YES,
        Some(&f.project),
        Some(&f.env()),
    );

    assert_eq!(
        result.exit_code, 1,
        "stdout={}\nstderr={}",
        result.stdout, result.stderr
    );
    let combined = format!("{}{}", result.stdout, result.stderr);
    assert!(
        combined.contains("Eve does not support global skill installation"),
        "combined={combined}"
    );
    assert!(
        !result
            .stdout
            .contains("Where should Eve skills be installed?"),
        "stdout={}",
        result.stdout
    );
    assert!(
        !result.stdout.contains("Root agent"),
        "stdout={}",
        result.stdout
    );
    assert!(std::fs::symlink_metadata(f.installed_skill_md()).is_err());
}

// ---------------------------------------------------------------------------
// offers only globally supported agents when none are detected
// upstream: searchMultiselect items contain codex and not promptscript (global
// preset filters the picker choices). CLI evidence: typing the
// "promptscript" query renders "No matches found" and the label
// "PromptScript" never appears in any prompt frame, while Codex is
// preselected/rendered and installs.
// ---------------------------------------------------------------------------

#[test]
fn offers_only_globally_supported_agents_when_none_are_detected() {
    let f = Fixture::new();

    let mut input = String::new();
    // Probe: search for promptscript (must match nothing), then clear.
    input.push_str("promptscript");
    input.push_str(&"\u{7f}".repeat("promptscript".len()));
    // Pick exactly {codex} from the defaults.
    input.push_str(&pick_codex_only());
    input.push('\r');
    input.push_str(CONFIRM_YES);

    let result = run_cli_with_input(
        &[
            "add",
            f.local_source.to_str().unwrap(),
            "--global",
            "--copy",
        ],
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
            .contains("Which agents do you want to install to?"),
        "stdout={}",
        result.stdout
    );
    assert!(
        result.stdout.contains("No matches found"),
        "stdout={}",
        result.stdout
    );
    assert!(
        !result.stdout.contains("PromptScript"),
        "stdout={}",
        result.stdout
    );
    assert!(result.stdout.contains("Codex"), "stdout={}", result.stdout);
    assert_eq!(
        std::fs::read_to_string(f.installed_skill_md()).unwrap(),
        CONTENT
    );
}
