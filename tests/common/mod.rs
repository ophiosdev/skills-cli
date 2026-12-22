//! Shared harness ported from `src/utils/test-utils`.
//!
//! CLI subprocesses only inherit OS/runtime essentials (allowlist below).
//! Everything else (agent markers, CI flags, proxies, tokens, XDG and agent
//! home overrides) is dropped. Per-test vars pass via `env` overrides.
//! Each run gets an isolated temp HOME, removed on drop of the tempdir
//! scope inside the call (mirrors upstream `createIsolatedTestEnvironment`).
#![allow(dead_code)]

use std::collections::HashMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub mod test_utils;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct CliResult {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: i32,
}

pub fn cli_bin() -> PathBuf {
    if let Ok(p) = std::env::var("SKILLS_TEST_CLI_PATH") {
        return PathBuf::from(p);
    }
    PathBuf::from(env!("CARGO_BIN_EXE_skills"))
}

const PASSTHROUGH: &[&str] = &[
    "PATH",
    "PATHEXT",
    "SYSTEMROOT",
    "COMSPEC",
    "WINDIR",
    "HOME",
    "USERPROFILE",
    "HOMEDRIVE",
    "HOMEPATH",
    "APPDATA",
    "LOCALAPPDATA",
    "TMPDIR",
    "TEMP",
    "TMP",
    "LANG",
    "LC_ALL",
    "TERM",
    "TZ",
    "SHELL",
    "USER",
    "USERNAME",
];

/// Ambient env vars that mark an agent session / CI (from test-utils).
pub const AMBIENT_AGENT_ENV_VARS: &[&str] = &[
    "AI_AGENT",
    "ANTIGRAVITY_AGENT",
    "AUGMENT_AGENT",
    "CLAUDE_CODE",
    "CLAUDE_CODE_IS_COWORK",
    "CLAUDECODE",
    "CODEX_CI",
    "CODEX_SANDBOX",
    "CODEX_THREAD_ID",
    "COPILOT_ALLOW_ALL",
    "COPILOT_GITHUB_TOKEN",
    "COPILOT_MODEL",
    "CURSOR_AGENT",
    "CURSOR_EXTENSION_HOST_ROLE",
    "CURSOR_TRACE_ID",
    "GEMINI_CLI",
    "REPL_ID",
    "CI",
    "GITHUB_ACTIONS",
    "GITLAB_CI",
    "CIRCLECI",
    "TRAVIS",
    "BUILDKITE",
    "JENKINS_URL",
    "TEAMCITY_VERSION",
];

pub fn ambient_agent_env_keys(env: &HashMap<String, String>) -> Vec<String> {
    env.keys()
        .filter(|name| {
            let upper = name.to_uppercase();
            AMBIENT_AGENT_ENV_VARS.contains(&upper.as_str())
                || upper.starts_with("OPENCODE")
                || upper.starts_with("CLAUDE")
                || upper.starts_with("CODEX")
                || upper.starts_with("CURSOR")
                || upper.starts_with("COPILOT")
        })
        .cloned()
        .collect()
}

pub fn create_cli_test_environment(
    overrides: Option<&HashMap<String, String>>,
) -> HashMap<String, String> {
    let mut env: HashMap<String, String> = std::env::vars()
        .filter(|(name, _)| PASSTHROUGH.contains(&name.to_uppercase().as_str()))
        .collect();
    if let Some(overrides) = overrides {
        env.extend(overrides.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    env
}

pub fn create_test_home_environment(home: &Path) -> HashMap<String, String> {
    let h = home.to_string_lossy().into_owned();
    let j = |parts: &[&str]| {
        let mut p = home.to_path_buf();
        for part in parts {
            p.push(part);
        }
        p.to_string_lossy().into_owned()
    };
    let mut m = HashMap::new();
    let insert = |m: &mut HashMap<String, String>, k: &str, v: String| {
        m.insert(k.to_string(), v);
    };
    insert(&mut m, "HOME", h.clone());
    insert(&mut m, "USERPROFILE", h);
    insert(&mut m, "XDG_CONFIG_HOME", j(&[".config"]));
    insert(&mut m, "XDG_DATA_HOME", j(&[".local", "share"]));
    insert(&mut m, "XDG_STATE_HOME", j(&[".local", "state"]));
    insert(&mut m, "XDG_CACHE_HOME", j(&[".cache"]));
    insert(&mut m, "APPDATA", j(&["AppData", "Roaming"]));
    insert(&mut m, "LOCALAPPDATA", j(&["AppData", "Local"]));
    insert(&mut m, "CODEX_HOME", j(&[".codex"]));
    insert(&mut m, "CLAUDE_CONFIG_DIR", j(&[".claude"]));
    insert(&mut m, "VIBE_HOME", j(&[".vibe"]));
    insert(&mut m, "HERMES_HOME", j(&[".hermes"]));
    insert(&mut m, "AUTOHAND_HOME", j(&[".autohand"]));
    insert(&mut m, "GROK_HOME", j(&[".grok"]));
    insert(&mut m, "SARVAM_HOME", j(&[".sarvam"]));
    insert(&mut m, "FLATPAK_XDG_CONFIG_HOME", j(&[".var", "app"]));
    // System gitconfig on Windows sets core.autocrlf=true, which would
    // rewrite cloned fixture files to CRLF; upstream mocks returned the
    // literal LF content tests assert.
    insert(&mut m, "GIT_CONFIG_COUNT", "1".to_string());
    insert(&mut m, "GIT_CONFIG_KEY_0", "core.autocrlf".to_string());
    insert(&mut m, "GIT_CONFIG_VALUE_0", "false".to_string());
    m
}

/// Prepend `dir` to a PATH string with the platform separator (`;` on
/// Windows, `:` elsewhere); joining with a literal `:` breaks on Windows.
pub fn path_prepended(dir: &Path, orig: &str) -> String {
    let mut paths = vec![dir.to_path_buf()];
    paths.extend(std::env::split_paths(orig));
    std::env::join_paths(paths)
        .expect("join PATH")
        .to_string_lossy()
        .into_owned()
}

/// Strip ANSI escapes (CSI sequences), mirroring `stripTerminalEscapes` subset
/// used by the harness. The library function itself is tested separately.
pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            match chars.peek() {
                Some('[') => {
                    chars.next();
                    for n in chars.by_ref() {
                        if ('@'..='~').contains(&n) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    for n in chars.by_ref() {
                        if n == '\u{7}' {
                            break;
                        }
                        if n == '\u{1b}' {
                            let _ = chars.next();
                            break;
                        }
                    }
                }
                _ => {}
            }
            continue;
        }
        out.push(c);
    }
    out
}

pub fn strip_logo(s: &str) -> String {
    s.split_inclusive('\n')
        .filter(|line| {
            !line.contains('\u{2588}') && !line.contains('\u{2554}') && !line.contains('\u{255a}')
        })
        .collect::<String>()
        .trim_start_matches(['\r', '\n'])
        .to_string()
}

pub fn has_logo(s: &str) -> bool {
    s.contains('\u{2588}') || s.contains('\u{2554}') || s.contains('\u{255a}')
}

fn isolated_env(
    overrides: Option<&HashMap<String, String>>,
) -> (HashMap<String, String>, tempfile::TempDir) {
    let temporary_home = tempfile::tempdir().expect("temp home");
    let home: PathBuf = overrides
        .and_then(|o| o.get("HOME").or_else(|| o.get("USERPROFILE")))
        .map(PathBuf::from)
        .unwrap_or_else(|| temporary_home.path().to_path_buf());
    let mut env = create_cli_test_environment(None);
    env.extend(create_test_home_environment(&home));
    if let Some(overrides) = overrides {
        env.extend(overrides.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    (env, temporary_home)
}

/// Synchronous CLI run. Tests that need a live local HTTP server keep the
/// server on another thread; CLI output here is small, so pipe buffering
/// is not a concern (same shape as upstream `runCli`).
pub fn run_cli(
    args: &[&str],
    cwd: Option<&Path>,
    env: Option<&HashMap<String, String>>,
    timeout_ms: Option<u64>,
    input: Option<&str>,
) -> CliResult {
    let _ = timeout_ms; // enforced in step 2 via wait-with-timeout if needed
    let (test_env, _home) = isolated_env(env);
    let mut cmd = Command::new(cli_bin());
    cmd.args(args)
        .env_clear()
        .envs(&test_env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(cwd) = cwd {
        cmd.current_dir(cwd);
    }
    let mut child = cmd.spawn().expect("spawn skills cli");
    if let Some(input) = input {
        let stdin = child.stdin.as_mut().expect("stdin");
        let _ = stdin.write_all(input.as_bytes());
        let _ = stdin.write_all(b"\n");
    }
    let output = child.wait_with_output().expect("wait skills cli");
    CliResult {
        stdout: strip_ansi(&String::from_utf8_lossy(&output.stdout)),
        stderr: strip_ansi(&String::from_utf8_lossy(&output.stderr)),
        exit_code: output.status.code().unwrap_or(1),
    }
}

/// Same as `run_cli` but named for tests ported from upstream `runCliAsync`
/// (local-server tests). Sync spawn is sufficient there.
pub fn run_cli_async(
    args: &[&str],
    cwd: Option<&Path>,
    env: Option<&HashMap<String, String>>,
    timeout_ms: Option<u64>,
) -> CliResult {
    run_cli(args, cwd, env, timeout_ms, None)
}

pub fn run_cli_output(args: &[&str], cwd: Option<&Path>) -> String {
    let result = run_cli(args, cwd, None, None, None);
    if !result.stdout.is_empty() {
        result.stdout
    } else {
        result.stderr
    }
}

pub fn run_cli_with_input(
    args: &[&str],
    input: &str,
    cwd: Option<&Path>,
    env: Option<&HashMap<String, String>>,
) -> CliResult {
    run_cli(args, cwd, env, None, Some(input))
}

pub fn write_file(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("mkdir parent");
    }
    std::fs::write(path, content).expect("write file");
}

pub fn set_file_readonly(path: &Path, readonly: bool) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if readonly { 0o444 } else { 0o644 };
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }
    #[cfg(not(unix))]
    {
        let mut permissions = std::fs::metadata(path).unwrap().permissions();
        permissions.set_readonly(readonly);
        std::fs::set_permissions(path, permissions).unwrap();
    }
}

/// Create `<dir>/SKILL.md` with frontmatter name+description.
pub fn make_skill(dir: &Path, name: &str, description: &str) -> PathBuf {
    std::fs::create_dir_all(dir).expect("mkdir skill dir");
    let path = dir.join("SKILL.md");
    write_file(
        &path,
        &format!("---\nname: {name}\ndescription: {description}\n---\n\n# {name}\n\nBody.\n"),
    );
    path
}

pub fn env_of(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}
