use std::collections::HashMap;
use std::io::{Read as _, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct CliResult {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: i32,
}

const LOGO_CHARS: &[&str] = &["\u{2588}", "\u{2554}", "\u{255a}"];

pub fn strip_ansi(s: &str) -> String {
    skills::skills::sanitize::strip_terminal_escapes(s)
}

pub fn strip_logo(s: &str) -> String {
    s.lines()
        .filter(|l| !LOGO_CHARS.iter().any(|p| l.contains(p)))
        .collect::<Vec<_>>()
        .join("\n")
        .trim_start_matches('\n')
        .to_string()
}

pub fn has_logo(s: &str) -> bool {
    LOGO_CHARS.iter().any(|p| s.contains(p))
}

const CLI_TEST_ENV_PASSTHROUGH: &[&str] = &[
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

const AMBIENT_AGENT_ENV_VARS: &[&str] = &[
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

const AMBIENT_AGENT_ENV_PREFIXES: &[&str] = &["OPENCODE", "CLAUDE", "CODEX", "CURSOR", "COPILOT"];

pub fn ambient_agent_env_keys(env: &HashMap<String, String>) -> Vec<String> {
    env.keys()
        .filter(|name| {
            let upper = name.to_uppercase();
            AMBIENT_AGENT_ENV_VARS.contains(&upper.as_str())
                || AMBIENT_AGENT_ENV_PREFIXES
                    .iter()
                    .any(|prefix| upper.starts_with(prefix))
        })
        .cloned()
        .collect()
}

pub fn create_cli_test_environment(
    overrides: Option<&HashMap<String, String>>,
) -> HashMap<String, String> {
    let mut env: HashMap<String, String> = std::env::vars()
        .filter(|(name, _)| CLI_TEST_ENV_PASSTHROUGH.contains(&name.to_uppercase().as_str()))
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
    // Mirror tests/common: system gitconfig on Windows sets
    // core.autocrlf=true, rewriting cloned fixture files to CRLF.
    insert(&mut m, "GIT_CONFIG_COUNT", "1".to_string());
    insert(&mut m, "GIT_CONFIG_KEY_0", "core.autocrlf".to_string());
    insert(&mut m, "GIT_CONFIG_VALUE_0", "false".to_string());
    insert(&mut m, "DISABLE_TELEMETRY", "1".to_string());
    m
}

fn cli_path() -> PathBuf {
    std::env::var("SKILLS_TEST_CLI_PATH")
        .ok()
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("skills"))
}

fn create_isolated_test_environment(
    overrides: Option<&HashMap<String, String>>,
) -> (HashMap<String, String>, PathBuf) {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let temporary_home = loop {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let candidate = std::env::temp_dir().join(format!(
            "skills-cli-test-home-{}-{nanos}-{n}",
            std::process::id()
        ));
        match std::fs::create_dir(&candidate) {
            Ok(()) => break candidate,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => {
                // Best-effort fallback; later use surfaces any real failure.
                let _ = std::fs::create_dir_all(&candidate);
                break candidate;
            }
        }
    };
    let home: PathBuf = overrides
        .and_then(|o| {
            o.get("HOME")
                .or_else(|| o.get("USERPROFILE"))
                .filter(|v| !v.is_empty())
        })
        .map(PathBuf::from)
        .unwrap_or_else(|| temporary_home.clone());
    let mut env = create_cli_test_environment(None);
    env.extend(create_test_home_environment(&home));
    if let Some(overrides) = overrides {
        env.extend(overrides.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    (env, temporary_home)
}

pub fn run_cli(
    args: &[&str],
    cwd: Option<&Path>,
    env: Option<&HashMap<String, String>>,
    timeout_ms: Option<u64>,
    input: Option<&str>,
) -> CliResult {
    let (test_env, temporary_home) = create_isolated_test_environment(env);
    let result = run_cli_inner(args, cwd, &test_env, timeout_ms, input);
    // Best-effort cleanup: the run result matters, not temp-dir removal.
    let _ = std::fs::remove_dir_all(&temporary_home);
    result
}

fn run_cli_inner(
    args: &[&str],
    cwd: Option<&Path>,
    test_env: &HashMap<String, String>,
    timeout_ms: Option<u64>,
    input: Option<&str>,
) -> CliResult {
    let mut cmd = Command::new(cli_path());
    cmd.args(args)
        .env_clear()
        .envs(test_env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(cwd) = cwd {
        cmd.current_dir(cwd);
    }
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(_) => {
            return CliResult {
                stdout: String::new(),
                stderr: String::new(),
                exit_code: 1,
            };
        }
    };
    let stdin_thread = child.stdin.take().map(|mut stdin| {
        let bytes = input.unwrap_or("").as_bytes().to_vec();
        std::thread::spawn(move || {
            // Child may exit before reading; partial input is acceptable.
            let _ = stdin.write_all(&bytes);
        })
    });
    // Best-effort reads: whatever arrived before EOF/kill is the result.
    let stdout_thread = child.stdout.take().map(|mut stdout| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = stdout.read_to_end(&mut buf);
            buf
        })
    });
    let stderr_thread = child.stderr.take().map(|mut stderr| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = stderr.read_to_end(&mut buf);
            buf
        })
    });
    let deadline = timeout_ms.map(|ms| Instant::now() + Duration::from_millis(ms));
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if deadline.is_some_and(|d| Instant::now() >= d) {
                    // Best-effort kill on timeout; missing status maps to exit 1 below.
                    let _ = child.kill();
                    break child.wait().ok();
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(_) => break None,
        }
    };
    // Reader-thread panics degrade to empty output rather than failing the test.
    if let Some(handle) = stdin_thread {
        let _ = handle.join();
    }
    let stdout = stdout_thread
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stderr = stderr_thread
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stdout = String::from_utf8_lossy(&stdout);
    let stderr = String::from_utf8_lossy(&stderr);
    CliResult {
        stdout: skills::skills::sanitize::strip_terminal_escapes(&stdout),
        stderr: skills::skills::sanitize::strip_terminal_escapes(&stderr),
        exit_code: status.and_then(|s| s.code()).unwrap_or(1),
    }
}

pub fn run_cli_async(
    args: &[&str],
    cwd: Option<&Path>,
    env: Option<&HashMap<String, String>>,
    timeout_ms: Option<u64>,
) -> CliResult {
    run_cli(args, cwd, env, timeout_ms, None)
}

pub fn run_cli_output(args: &[&str], cwd: Option<&Path>) -> String {
    let r = run_cli(args, cwd, None, None, None);
    if !r.stdout.is_empty() {
        r.stdout
    } else {
        r.stderr
    }
}

pub fn run_cli_with_input(
    args: &[&str],
    input: &str,
    cwd: Option<&Path>,
    env: Option<&HashMap<String, String>>,
) -> CliResult {
    let input = format!("{input}\n");
    run_cli(args, cwd, env, None, Some(&input))
}
