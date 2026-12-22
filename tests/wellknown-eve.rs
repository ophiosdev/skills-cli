//!
//! upstream calls `runAdd` in-process with mocked `@clack/prompts`,
//! `detectInstalledAgents` and global `fetch`. The Rust port drives the
//! real CLI (`run_cli` / `run_cli_with_input` from tests/common) against a
//! local legacy-index `TcpListener` server serving
//! `/.well-known/skills/index.json` (agent-skills index 404s, exactly like
//! the upstream mock's `endsWith('/.well-known/skills/index.json')` routing),
//! with an isolated HOME via `env_of(HOME)` and the `--agent=eve
//! --subagent=<name> --copy -y` flag forms. Interactive cases are driven
//! with real keystrokes the way `tests/src_commands_add_add-global-scope.rs`
//! does it (search query + space toggles + backspaces for multiselects).
//!
//! Seam adaptations vs upstream mocks:
//! - upstream `prompts.multiselect` mock assertions become rendered-stdout
//!   assertions (`Where should Eve skills be installed?` prompt text,
//!   `Eve does not support global skill installation` message).
//! - upstream installer mock failures (`blocked` subagent, all-targets-fail)
//!   are injected with the filesystem instead: `agent/subagents/<name>`
//!   is a regular file, so creating `<name>/skills/...` fails for real.
//! - upstream `readLocalLock` becomes parsing `skills-lock.json` as JSON.
//! - The terminal-command label test uses a raw (non-ANSI-stripping)
//!   Command run, because `run_cli` strips escapes from stdout and would
//!   hide the very injection being asserted against.
mod common;
use common::*;
use serde_json::Value;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf, MAIN_SEPARATOR};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

const CONTENT: &str =
    "---\nname: remote-eve\ndescription: Remote Eve fixture\n---\n# Remote fixture\n";
const NOTE: &str = "Reference fixture\n";

// ---------- legacy well-known server (upstream fetch mock) ----------

struct Server {
    base: String,
    shutdown: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
    requests: Arc<std::sync::Mutex<Vec<String>>>,
}
impl Server {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind server");
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let shutdown = Arc::new(AtomicBool::new(false));
        let requests: Arc<std::sync::Mutex<Vec<String>>> =
            Arc::new(std::sync::Mutex::new(Vec::new()));
        let thread_shutdown = shutdown.clone();
        let thread_requests = requests.clone();
        let index_body = serde_json::json!({
            "skills": [{
                "name": "remote-eve",
                "description": "Remote Eve fixture",
                "files": ["SKILL.md", "references/note.md"],
            }],
        })
        .to_string();
        let handle = std::thread::spawn(move || loop {
            if thread_shutdown.load(Ordering::Relaxed) {
                break;
            }
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream.set_nonblocking(false).expect("blocking stream");
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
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
                    let req = String::from_utf8_lossy(&buf).into_owned();
                    let path = req.split_whitespace().nth(1).unwrap_or("").to_string();
                    thread_requests
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(path.clone());
                    let (status, ctype, body) = if path.ends_with("/.well-known/skills/index.json")
                    {
                        (200, "application/json", index_body.clone())
                    } else if path.ends_with("/.well-known/skills/remote-eve/SKILL.md") {
                        (200, "text/plain", CONTENT.to_string())
                    } else if path.ends_with("/.well-known/skills/remote-eve/references/note.md") {
                        (200, "text/plain", NOTE.to_string())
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
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(_) => std::thread::sleep(Duration::from_millis(5)),
            }
        });
        Self {
            base: format!("http://127.0.0.1:{port}"),
            shutdown,
            handle: Some(handle),
            requests,
        }
    }
    fn request_count(&self) -> usize {
        self.requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len()
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

// ---------- fixture ----------

struct Fixture {
    _root: tempfile::TempDir,
    home: PathBuf,
    project: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("tempdir");
        let home = root.path().join("home");
        let project = root.path().join("project");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        // upstream beforeEach: mkdir agent/subagents/research
        std::fs::create_dir_all(project.join(format!(
            "agent{MAIN_SEPARATOR}subagents{MAIN_SEPARATOR}research"
        )))
        .unwrap();
        Self {
            _root: root,
            home,
            project,
        }
    }
    fn env(&self) -> std::collections::HashMap<String, String> {
        env_of(&[
            ("HOME", self.home.to_str().unwrap()),
            ("USERPROFILE", self.home.to_str().unwrap()),
        ])
    }
}

fn location(project: &Path, subagent: Option<&str>) -> PathBuf {
    match subagent {
        Some(name) => project
            .join(format!("agent{MAIN_SEPARATOR}subagents"))
            .join(name)
            .join(format!(
                "skills{MAIN_SEPARATOR}remote-eve{MAIN_SEPARATOR}SKILL.md"
            )),
        None => project.join(format!(
            "agent{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}remote-eve{MAIN_SEPARATOR}SKILL.md"
        )),
    }
}
fn lock_entry(project: &Path) -> Value {
    let text = std::fs::read_to_string(project.join("skills-lock.json")).expect("lock file");
    let v: Value = serde_json::from_str(&text).expect("lock json");
    v["skills"]["remote-eve"].clone()
}
fn lock_subagents(project: &Path) -> Vec<String> {
    let entry = lock_entry(project);
    entry
        .get("subagents")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}
fn run(f: &Fixture, args: &[&str]) -> CliResult {
    run_cli(args, Some(&f.project), Some(&f.env()), None, None)
}
/// Search-multiselect keystrokes (see global-scope port): type query,
/// space toggles the first match, backspaces clear the query.
fn toggle(query: &str) -> String {
    format!("{} {}", query, "\u{7f}".repeat(query.len()))
}
fn run_raw(f: &Fixture, args: &[&str]) -> (String, String, i32) {
    let mut cmd = Command::new(cli_bin());
    cmd.args(args)
        .env_clear()
        .envs(f.env())
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .current_dir(&f.project)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = cmd.output().expect("spawn skills cli");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code().unwrap_or(1),
    )
}

#[test]
fn writes_the_named_subagent_and_records_its_placement() {
    let f = Fixture::new();
    let server = Server::start();
    let result = run(
        &f,
        &[
            "add",
            &server.base,
            "--agent=eve",
            "--subagent=research",
            "--copy",
            "-y",
        ],
    );
    assert_eq!(
        result.exit_code, 0,
        "stdout={}\nstderr={}",
        result.stdout, result.stderr
    );
    let body = std::fs::read_to_string(location(&f.project, Some("research"))).unwrap();
    assert!(body.contains("# Remote fixture"), "body={body}");
    assert!(!location(&f.project, None).exists());
    let note = std::fs::read_to_string(
        f.project
            .join(format!("agent{MAIN_SEPARATOR}subagents{MAIN_SEPARATOR}research{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}remote-eve{MAIN_SEPARATOR}references{MAIN_SEPARATOR}note.md")),
    )
    .unwrap();
    assert_eq!(note, "Reference fixture\n");
    assert_eq!(lock_subagents(&f.project), ["research"]);
}

#[test]
fn supports_the_root_alias() {
    for alias in ["root", "."] {
        let f = Fixture::new();
        let server = Server::start();
        let flag = format!("--subagent={alias}");
        let result = run(
            &f,
            &["add", &server.base, "--agent=eve", &flag, "--copy", "-y"],
        );
        assert_eq!(
            result.exit_code, 0,
            "alias={alias} stdout={}\nstderr={}",
            result.stdout, result.stderr
        );
        let body = std::fs::read_to_string(location(&f.project, None)).unwrap();
        assert!(body.contains("# Remote fixture"), "alias={alias}");
        assert!(
            !location(&f.project, Some("research")).exists(),
            "alias={alias}"
        );
        // upstream: lock subagents is undefined for the root alias (absent/empty here).
        assert!(lock_subagents(&f.project).is_empty(), "alias={alias}");
        let entry = lock_entry(&f.project);
        assert!(
            entry.get("subagents").is_none()
                || entry["subagents"]
                    .as_array()
                    .map(|a| a.is_empty())
                    .unwrap_or(false),
            "alias={alias} entry={entry}"
        );
    }
}

#[test]
fn expands_and_deduplicates_root_and_multiple_named_targets() {
    let f = Fixture::new();
    let server = Server::start();
    let result = run(
        &f,
        &[
            "add",
            &server.base,
            "--agent=eve",
            "--subagent=root",
            "--subagent=research",
            "--subagent=.",
            "--subagent=writer",
            "--subagent=research",
            "--copy",
            "-y",
        ],
    );
    assert_eq!(
        result.exit_code, 0,
        "stdout={}\nstderr={}",
        result.stdout, result.stderr
    );
    for subagent in [None, Some("research"), Some("writer")] {
        let body = std::fs::read_to_string(location(&f.project, subagent)).unwrap();
        assert!(body.contains("# Remote fixture"), "subagent={subagent:?}");
    }
    assert_eq!(lock_subagents(&f.project), ["", "research", "writer"]);
}

#[test]
fn adds_eve_when_a_subagent_is_requested_alongside_another_agent() {
    let f = Fixture::new();
    std::fs::create_dir_all(f.project.join(".claude")).unwrap();
    let server = Server::start();
    let result = run(
        &f,
        &[
            "add",
            &server.base,
            "--agent=claude-code",
            "--subagent=research",
            "--copy",
            "-y",
        ],
    );
    assert_eq!(
        result.exit_code, 0,
        "stdout={}\nstderr={}",
        result.stdout, result.stderr
    );
    let eve_body = std::fs::read_to_string(location(&f.project, Some("research"))).unwrap();
    assert!(eve_body.contains("# Remote fixture"));
    let claude_body = std::fs::read_to_string(f.project.join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}remote-eve{MAIN_SEPARATOR}SKILL.md"
    )))
    .unwrap();
    assert!(claude_body.contains("# Remote fixture"));
    assert!(!location(&f.project, None).exists());
}

#[test]
fn offers_the_existing_subagent_selection_in_interactive_mode() {
    let f = Fixture::new();
    let server = Server::start();
    // Multiselect options: Root agent (preselected) + research. Toggle
    // Root off, research on, submit with Enter, then confirm with `y`.
    let mut input = toggle("Root agent");
    input.push_str(&toggle("research"));
    input.push('\r');
    input.push('y');
    let result = run_cli_with_input(
        &["add", &server.base, "--agent=eve", "--copy"],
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
            .contains("Where should Eve skills be installed?"),
        "stdout={}",
        result.stdout
    );
    let body = std::fs::read_to_string(location(&f.project, Some("research"))).unwrap();
    assert!(body.contains("# Remote fixture"));
    assert!(!location(&f.project, None).exists());
}

#[test]
fn skips_the_eve_subagent_prompt_on_global_interactive_installs() {
    let f = Fixture::new();
    let server = Server::start();
    let result = run_cli_with_input(
        &["add", &server.base, "--agent=eve", "--global", "--copy"],
        "y",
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
    assert!(!location(&f.project, None).exists());
    assert!(!location(&f.project, Some("research")).exists());
}

#[test]
fn uses_the_actual_named_target_in_preview_and_overwrite_detection() {
    let f = Fixture::new();
    std::fs::create_dir_all(f.project.join(format!("agent{MAIN_SEPARATOR}subagents{MAIN_SEPARATOR}research{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}remote-eve"))).unwrap();
    write_file(
        &location(&f.project, Some("research")),
        "pre-existing marker\n",
    );
    let server = Server::start();
    let result = run(
        &f,
        &[
            "add",
            &server.base,
            "--agent=eve",
            "--subagent=research",
            "--copy",
            "-y",
        ],
    );
    assert_eq!(
        result.exit_code, 0,
        "stdout={}\nstderr={}",
        result.stdout, result.stderr
    );
    let combined = format!("{}{}", result.stdout, result.stderr);
    assert!(combined.contains("research"), "combined={combined}");
    assert!(combined.contains("overwrites:"), "combined={combined}");
    assert!(combined.contains("Eve (research)"), "combined={combined}");
    // Overwrite detection is real: the pre-existing file was replaced.
    let body = std::fs::read_to_string(location(&f.project, Some("research"))).unwrap();
    assert_eq!(body, CONTENT);
}

#[test]
fn routes_mixed_eve_and_ordinary_targets_copy() {
    for copy in [true, false] {
        let f = Fixture::new();
        std::fs::create_dir_all(f.project.join(".claude")).unwrap();
        let server = Server::start();
        let mut args: Vec<&str> = vec![
            "add",
            &server.base,
            "--agent=eve",
            "--agent=claude-code",
            "--subagent=research",
        ];
        if copy {
            args.push("--copy");
        }
        args.push("-y");
        let result = run(&f, &args);
        assert_eq!(
            result.exit_code, 0,
            "copy={copy} stdout={}\nstderr={}",
            result.stdout, result.stderr
        );
        let eve_body = std::fs::read_to_string(location(&f.project, Some("research"))).unwrap();
        assert!(eve_body.contains("# Remote fixture"), "copy={copy}");
        let claude_body = std::fs::read_to_string(f.project.join(format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}remote-eve{MAIN_SEPARATOR}SKILL.md"
        )))
        .unwrap();
        assert!(claude_body.contains("# Remote fixture"), "copy={copy}");
        assert!(!location(&f.project, None).exists(), "copy={copy}");
    }
}

#[test]
fn rejects_global_eve_subagents_without_writing_targets_or_a_lock() {
    let f = Fixture::new();
    let server = Server::start();
    let result = run(
        &f,
        &[
            "add",
            &server.base,
            "--agent=eve",
            "--subagent=research",
            "--global",
            "--copy",
            "-y",
        ],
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
    assert!(!location(&f.project, None).exists());
    assert!(!location(&f.project, Some("research")).exists());
    assert!(!f.project.join("skills-lock.json").exists());
    assert!(!f
        .home
        .join(format!(".agents{MAIN_SEPARATOR}.skill-lock.json"))
        .exists());
}

#[test]
fn records_only_eve_targets_that_installed_successfully() {
    let f = Fixture::new();
    // upstream mocks the installer to fail for subagent `blocked`; here
    // agent/subagents/blocked is a regular file so installs under it fail.
    write_file(
        &f.project.join(format!(
            "agent{MAIN_SEPARATOR}subagents{MAIN_SEPARATOR}blocked"
        )),
        "not a directory\n",
    );
    let server = Server::start();
    let result = run(
        &f,
        &[
            "add",
            &server.base,
            "--agent=eve",
            "--subagent=research",
            "--subagent=blocked",
            "--copy",
            "-y",
        ],
    );
    let _ = result;
    let body = std::fs::read_to_string(location(&f.project, Some("research"))).unwrap();
    assert!(body.contains("# Remote fixture"));
    assert!(!location(&f.project, Some("blocked")).exists());
    assert_eq!(lock_subagents(&f.project), ["research"]);
}

#[test]
fn does_not_reject_ordinary_global_batch_targets() {
    for agent_arg in [None, Some("*")] {
        let f = Fixture::new();
        std::fs::create_dir_all(f.project.join(".claude")).unwrap();
        let server = Server::start();
        let mut args: Vec<&str> = vec!["add", &server.base, "--global", "--copy", "-y"];
        let flag: String;
        if let Some(a) = agent_arg {
            flag = format!("--agent={a}");
            args.insert(2, &flag);
        }
        let result = run(&f, &args);
        assert_eq!(
            result.exit_code, 0,
            "agent={agent_arg:?} stdout={}\nstderr={}",
            result.stdout, result.stderr
        );
        let combined = format!("{}{}", result.stdout, result.stderr);
        assert!(
            !combined.contains("Eve does not support global skill installation"),
            "agent={agent_arg:?} combined={combined}"
        );
        assert!(!location(&f.project, None).exists(), "agent={agent_arg:?}");
        assert!(
            !location(&f.project, Some("research")).exists(),
            "agent={agent_arg:?}"
        );
        if agent_arg.is_some() {
            // upstream: installSpy called and never with agent `eve`. The `*`
            // batch installs into the canonical global dir under HOME.
            let installed = f.home.join(format!(
                ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}remote-eve{MAIN_SEPARATOR}SKILL.md"
            ));
            assert_eq!(std::fs::read_to_string(installed).unwrap(), CONTENT);
        }
    }
}

#[test]
fn does_not_create_a_lock_entry_when_every_named_target_fails() {
    let f = Fixture::new();
    // Both named targets fail for real: each subagent path is a file.
    std::fs::remove_dir_all(f.project.join(format!(
        "agent{MAIN_SEPARATOR}subagents{MAIN_SEPARATOR}research"
    )))
    .unwrap();
    write_file(
        &f.project.join(format!(
            "agent{MAIN_SEPARATOR}subagents{MAIN_SEPARATOR}research"
        )),
        "not a directory\n",
    );
    write_file(
        &f.project.join(format!(
            "agent{MAIN_SEPARATOR}subagents{MAIN_SEPARATOR}writer"
        )),
        "not a directory\n",
    );
    let server = Server::start();
    let result = run(
        &f,
        &[
            "add",
            &server.base,
            "--agent=eve",
            "--subagent=research",
            "--subagent=writer",
            "--copy",
            "-y",
        ],
    );
    let _ = result;
    assert!(
        server.request_count() > 0,
        "the install must have been attempted"
    );
    assert!(!f.project.join("skills-lock.json").exists());
    assert!(!location(&f.project, Some("research")).exists());
    assert!(!location(&f.project, Some("writer")).exists());
}

#[test]
fn strips_terminal_commands_from_subagent_display_labels() {
    let f = Fixture::new();
    let server = Server::start();
    let command = "\u{1b}]0;injected-title\u{7}";
    let flag = format!("--subagent=research{command}");
    let (stdout, stderr, code) = run_raw(
        &f,
        &["add", &server.base, "--agent=eve", &flag, "--copy", "-y"],
    );
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert!(stdout.contains("Eve (research)"), "stdout={stdout:?}");
    assert!(!stdout.contains(command), "stdout={stdout:?}");
    assert!(!stderr.contains(command), "stderr={stderr:?}");
    let body = std::fs::read_to_string(location(&f.project, Some("research"))).unwrap();
    assert_eq!(body, CONTENT);
    let lock_text = std::fs::read_to_string(f.project.join("skills-lock.json")).unwrap();
    assert!(!lock_text.contains("injected-title"), "lock={lock_text}");
}
