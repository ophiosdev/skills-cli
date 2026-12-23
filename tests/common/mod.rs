//! Shared harness for `tests/*.rs`, ported from `src/utils/test-utils`.
//!
//! CLI subprocesses only inherit OS/runtime essentials (allowlist below).
//! Everything else (agent markers, CI flags, proxies, tokens, XDG and agent
//! home overrides) is dropped. Per-test vars pass via `env` overrides.
//! Each run gets an isolated temp HOME, removed on drop of the tempdir
//! scope inside the call (mirrors upstream `createIsolatedTestEnvironment`).
#![allow(dead_code)]

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf, MAIN_SEPARATOR};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};

/// Backwards-compatible alias for the harness that used to live in
/// `tests/common/test_utils.rs`; `src_utils_test-utils.rs` exercises it
/// as `stub`.
pub mod test_utils {
    #[allow(unused_imports)]
    pub use super::{
        ambient_agent_env_keys, create_cli_test_environment, create_test_home_environment, run_cli,
        run_cli_async, run_cli_output, run_cli_with_input, CliResult,
    };
}

pub mod server;

#[allow(unused_imports)]
pub use server::{
    capture_server, capture_server_paths, capture_server_routed, DelayServer, Interval,
    RecordedRequest, Resp, Route, TestServer,
};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct CliResult {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: i32,
}

pub fn cli_bin() -> PathBuf {
    if let Ok(p) = std::env::var("SKILLS_TEST_CLI_PATH") {
        if !p.is_empty() {
            return PathBuf::from(p);
        }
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

static ENV_LOCK: Mutex<()> = Mutex::new(());

/// In-process env mutation guard: serialises on `ENV_LOCK` and restores the
/// previous values on drop. Unifies the per-file `EnvGuard::set` (agent
/// tests) and `env_guard` (blob/download server tests) copies; both saved
/// each key's prior value and restored in order. Duplicate keys keep the
/// first saved value, matching the `env_guard` copy.
pub struct EnvGuard {
    _lock: MutexGuard<'static, ()>,
    saved: Vec<(String, Option<OsString>)>,
}

impl EnvGuard {
    pub fn set(pairs: &[(&str, Option<String>)]) -> Self {
        let lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut saved: Vec<(String, Option<OsString>)> = Vec::new();
        for (key, value) in pairs {
            if !saved.iter().any(|(k, _)| k == key) {
                saved.push((key.to_string(), std::env::var_os(key)));
            }
            match value {
                Some(v) => std::env::set_var(key, v),
                None => std::env::remove_var(key),
            }
        }
        EnvGuard { _lock: lock, saved }
    }
}

impl EnvGuard {
    /// `set` from a whole map (installer/list-installed fixtures).
    pub fn set_map(vars: &HashMap<String, String>) -> Self {
        let pairs: Vec<(&str, Option<String>)> = vars
            .iter()
            .map(|(k, v)| (k.as_str(), Some(v.clone())))
            .collect();
        Self::set(&pairs)
    }
}

/// Free-function spelling used by the blob/download server tests.
pub fn env_guard(pairs: &[(&str, Option<String>)]) -> EnvGuard {
    EnvGuard::set(pairs)
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (key, value) in self.saved.drain(..) {
            match value {
                Some(v) => std::env::set_var(key, v),
                None => std::env::remove_var(key),
            }
        }
    }
}

fn isolated_env(
    overrides: Option<&HashMap<String, String>>,
) -> (HashMap<String, String>, tempfile::TempDir) {
    let temporary_home = tempfile::tempdir().expect("temp home");
    let home: PathBuf = overrides
        .and_then(|o| {
            o.get("HOME")
                .or_else(|| o.get("USERPROFILE"))
                .filter(|v| !v.is_empty())
        })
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
/// server on another thread; stdin/stdout/stderr run on reader threads so a
/// child emitting more than a pipe buffer cannot deadlock the harness.
/// `timeout_ms` is accepted for port compatibility and not enforced,
/// matching the previous `tests/common` harness.
pub fn run_cli(
    args: &[&str],
    cwd: Option<&Path>,
    env: Option<&HashMap<String, String>>,
    timeout_ms: Option<u64>,
    input: Option<&str>,
) -> CliResult {
    let _ = timeout_ms;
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
    let input_bytes = input.map(str::as_bytes);
    let stdin_thread = child.stdin.take().map(|mut stdin| {
        let bytes = input_bytes.map(<[u8]>::to_vec);
        std::thread::spawn(move || {
            if let Some(bytes) = bytes {
                // Child may exit before reading; partial input is acceptable.
                let _ = stdin.write_all(&bytes);
                let _ = stdin.write_all(b"\n");
            }
        })
    });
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
    let status = child.wait().expect("wait skills cli");
    if let Some(handle) = stdin_thread {
        let _ = handle.join();
    }
    let stdout = stdout_thread
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stderr = stderr_thread
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    CliResult {
        stdout: strip_ansi(&String::from_utf8_lossy(&stdout)),
        stderr: strip_ansi(&String::from_utf8_lossy(&stderr)),
        exit_code: status.code().unwrap_or(1),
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

/// `exit_code == 0`, with stderr shown on failure.
pub fn assert_ok(result: &CliResult) {
    assert_eq!(result.exit_code, 0, "stderr={}", result.stderr);
}

/// `exit_code == 1`, with stdout shown on failure.
pub fn assert_exit1(result: &CliResult) {
    assert_eq!(result.exit_code, 1, "{}", result.stdout);
}

/// `exit_code == 0`, with stdout+stderr shown on failure.
pub fn assert_ok_both(result: &CliResult) {
    assert_eq!(
        result.exit_code, 0,
        "stdout={}\nstderr={}",
        result.stdout, result.stderr
    );
}

pub fn assert_stdout_contains(result: &CliResult, needle: &str) {
    assert!(result.stdout.contains(needle), "stdout={}", result.stdout);
}

pub fn assert_stdout_not_contains(result: &CliResult, needle: &str) {
    assert!(!result.stdout.contains(needle), "stdout={}", result.stdout);
}

pub fn assert_stderr_contains(result: &CliResult, needle: &str) {
    assert!(result.stderr.contains(needle), "stderr={}", result.stderr);
}

pub fn assert_stderr_not_contains(result: &CliResult, needle: &str) {
    assert!(!result.stderr.contains(needle), "stderr={}", result.stderr);
}

pub fn assert_output_contains(result: &CliResult, needle: &str) {
    let combined = format!("{}{}", result.stdout, result.stderr);
    assert!(combined.contains(needle), "output={combined}");
}

pub fn assert_output_not_contains(result: &CliResult, needle: &str) {
    let combined = format!("{}{}", result.stdout, result.stderr);
    assert!(!combined.contains(needle), "output={combined}");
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

// --- Fixture helpers formerly copied per test file ---------------------------

/// Run `git` in `repo` with a fixed test identity; panic on failure.
pub fn git(repo: &Path, args: &[&str]) {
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

/// Forward slashes only: backslash file URLs are ambiguous by design
/// (upstream pathToFileURL form), unlike raw Windows path displays.
pub fn file_url(path: &Path) -> String {
    let text = path.display().to_string().replace('\\', "/");
    if text.starts_with('/') {
        format!("file://{text}")
    } else {
        format!("file:///{text}")
    }
}

pub fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// Git blob id (`git hash-object --stdin`) for lockfile hash fixtures.
pub fn git_blob_sha(contents: &str) -> String {
    let mut child = Command::new("git")
        .args(["hash-object", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("git hash-object");
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(contents.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "git hash-object failed");
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

pub fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(b) = u8::from_str_radix(hex, 16) {
                    out.push(b);
                    i += 3;
                    continue;
                }
            }
            out.push(bytes[i]);
            i += 1;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn request_target(request: &str) -> String {
    request.split_whitespace().nth(1).unwrap_or("").to_string()
}

pub fn query_pairs(request: &str) -> Vec<(String, String)> {
    let target = request_target(request);
    let query = target.split_once('?').map(|(_, q)| q).unwrap_or("");
    query
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (percent_decode(k), percent_decode(v))
        })
        .collect()
}

pub fn is_symlink(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

pub fn chmod_755(_path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(_path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

/// Build a `.tgz` in memory via the system `tar` from `(relative path, content)` pairs.
pub fn make_tgz(files: &[(&str, &str)]) -> Vec<u8> {
    let stage = tempfile::tempdir().unwrap();
    for (rel, content) in files {
        write_file(&stage.path().join(rel), content);
    }
    // Archive lives outside the staged tree so tar does not include itself.
    let out_dir = tempfile::tempdir().unwrap();
    let archive = out_dir.path().join("out.tgz");
    let status = Command::new("tar")
        .args([
            "-czf",
            archive.to_str().unwrap(),
            "-C",
            stage.path().to_str().unwrap(),
            ".",
        ])
        .status()
        .unwrap();
    assert!(status.success(), "tar failed");
    std::fs::read(&archive).unwrap()
}

// --- Fixture helpers formerly copied per test file (round 2) -----------

/// Reference to the process-wide env lock shared by `EnvGuard`,
/// `EnvOverride`, and `SavedEnv::capture_locked`.
pub fn env_lock() -> MutexGuard<'static, ()> {
    ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Save-keys-now/mutate/restore-on-drop env guard without the lock
/// (callers serialize themselves, e.g. by holding `env_lock()`), and the
/// locked variant used by the git-env fixtures.
pub struct SavedEnv {
    _lock: Option<MutexGuard<'static, ()>>,
    saved: Vec<(String, Option<OsString>)>,
}

impl SavedEnv {
    pub fn capture(keys: &[&str]) -> Self {
        Self {
            _lock: None,
            saved: keys
                .iter()
                .map(|k| (k.to_string(), std::env::var_os(k)))
                .collect(),
        }
    }

    pub fn capture_locked(keys: &[&str]) -> Self {
        let lock = env_lock();
        Self {
            _lock: Some(lock),
            saved: keys
                .iter()
                .map(|k| (k.to_string(), std::env::var_os(k)))
                .collect(),
        }
    }

    pub fn set(&self, key: &str, value: &str) {
        std::env::set_var(key, value);
    }

    pub fn set_pairs(&self, pairs: &[(&str, &str)]) {
        for (key, value) in pairs {
            self.set(key, value);
        }
    }

    pub fn remove(&self, key: &str) {
        std::env::remove_var(key);
    }
}

impl Drop for SavedEnv {
    fn drop(&mut self) {
        for (key, value) in self.saved.drain(..) {
            match value {
                Some(v) => std::env::set_var(key, v),
                None => std::env::remove_var(key),
            }
        }
    }
}

/// Locking env override applied at construction (pairs of owned values),
/// restored on drop.
pub struct EnvOverride {
    _guard: MutexGuard<'static, ()>,
    saved: Vec<(String, Option<OsString>)>,
}

impl EnvOverride {
    pub fn new(pairs: &[(&str, String)]) -> Self {
        let guard = env_lock();
        let mut saved = Vec::new();
        for (k, v) in pairs {
            saved.push(((*k).to_string(), std::env::var_os(k)));
            std::env::set_var(k, v);
        }
        Self {
            _guard: guard,
            saved,
        }
    }
}

impl Drop for EnvOverride {
    fn drop(&mut self) {
        for (k, v) in self.saved.drain(..) {
            match v {
                Some(v) => std::env::set_var(&k, v),
                None => std::env::remove_var(&k),
            }
        }
    }
}

pub fn api_env(base: &str) -> Vec<(&str, Option<String>)> {
    vec![
        ("SKILLS_GITHUB_API_URL", Some(base.to_string())),
        ("SKILLS_DOWNLOAD_URL", Some(base.to_string())),
        ("SKILLS_RAW_URL", Some(base.to_string())),
        ("SKILLS_GITHUB_RAW_URL", Some(base.to_string())),
        ("GITHUB_TOKEN", None),
        ("GH_TOKEN", None),
        ("GH_HOST", None),
    ]
}
pub fn real_git() -> PathBuf {
    for dir in std::env::var_os("PATH")
        .unwrap_or_default()
        .to_string_lossy()
        .split(':')
    {
        let candidate = Path::new(dir).join("git");
        if candidate.is_file() {
            return candidate;
        }
    }
    PathBuf::from(format!(
        "{MAIN_SEPARATOR}usr{MAIN_SEPARATOR}bin{MAIN_SEPARATOR}git"
    ))
}
pub fn parse_json_entries(stdout: &str) -> serde_json::Value {
    let trimmed = stdout.trim();
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) {
        return value;
    }
    let start = stdout.find('[').expect("json array in stdout");
    let end = stdout.rfind(']').expect("json array in stdout");
    serde_json::from_str(&stdout[start..=end]).expect("parse json entries")
}
pub fn gh_log_lines(log: &std::path::Path) -> Vec<String> {
    std::fs::read_to_string(log)
        .map(|s| s.lines().map(str::to_string).collect())
        .unwrap_or_default()
}
pub fn path_with(bin_dir: &std::path::Path) -> String {
    let orig = std::env::var("PATH").unwrap_or_default();
    format!("{}:{orig}", bin_dir.display())
}
pub fn toggle(query: &str) -> String {
    format!("{} {}", query, "\u{7f}".repeat(query.len()))
}
pub fn out(result: &CliResult) -> String {
    format!("{}{}", result.stdout, result.stderr)
}
pub fn is_hex64(s: &str) -> bool {
    s.len() == 64 && s.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'))
}
pub fn snapshot(requests: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
    requests.lock().unwrap_or_else(|e| e.into_inner()).clone()
}
pub fn gone(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_err()
}
pub fn read_text(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}
pub fn skills_body(skills: &[serde_json::Value]) -> String {
    serde_json::json!({"skills": skills}).to_string()
}
pub fn query_params(target: &str) -> HashMap<String, String> {
    let query = target.split('?').nth(1).unwrap_or("");
    let mut map = HashMap::new();
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let mut it = pair.splitn(2, '=');
        let k = percent_decode(it.next().unwrap_or(""));
        let v = percent_decode(it.next().unwrap_or(""));
        map.insert(k, v);
    }
    map
}
pub fn recorded_targets(requests: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
    requests.lock().unwrap_or_else(|e| e.into_inner()).clone()
}
pub fn recorded_qs(requests: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
    recorded_targets(requests)
        .iter()
        .map(|t| query_params(t).get("q").cloned().unwrap_or_default())
        .collect()
}
pub fn assert_match_object(actual: &serde_json::Value, expected: &serde_json::Value) {
    match (actual, expected) {
        (serde_json::Value::Object(a), serde_json::Value::Object(e)) => {
            for (k, ev) in e {
                let av = a
                    .get(k)
                    .unwrap_or_else(|| panic!("missing key {k} in {actual}"));
                assert_match_object(av, ev);
            }
        }
        (a, e) => assert_eq!(a, e),
    }
}
pub fn assert_err_contains<T: std::fmt::Debug>(
    result: skills::diagnostics::Result<T>,
    needle: &str,
    label: &str,
) {
    let err = result.unwrap_err();
    assert!(err.to_string().contains(needle), "{label}: {err}");
}
pub fn setup_root() -> (tempfile::TempDir, PathBuf) {
    let root = tempfile::tempdir().expect("temp root");
    let root_path = root.path().to_path_buf();
    std::fs::create_dir_all(root_path.join("home")).expect("mkdir home");
    std::fs::write(root_path.join("empty.gitconfig"), "").expect("write empty gitconfig");
    (root, root_path)
}
pub fn env_get<'a>(env: &'a [(String, String)], key: &str) -> Option<&'a str> {
    env.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}
pub fn is_root() -> bool {
    Command::new("id")
        .arg("-u")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "0")
        .unwrap_or(false)
}
pub fn copy_dir(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    for entry in std::fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let target = dst.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}
pub fn current_umask() -> u32 {
    let out = std::process::Command::new("sh")
        .args(["-c", "umask"])
        .output()
        .expect("run umask");
    let text = String::from_utf8_lossy(&out.stdout);
    u32::from_str_radix(text.trim(), 8).expect("parse umask")
}
pub fn zero_digest() -> String {
    format!("sha256:{}", "0".repeat(64))
}
pub fn make_skill_source(root: &Path, name: &str) -> PathBuf {
    let dir = root.join("source-skill");
    std::fs::create_dir_all(&dir).expect("mkdir skill source");
    std::fs::write(
        dir.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: test\n---\n"),
    )
    .expect("write SKILL.md");
    dir
}
pub fn skill(name: &str, dir: &Path) -> skills::types::Skill {
    skills::types::Skill {
        name: name.into(),
        description: "test".into(),
        path: dir.to_string_lossy().into_owned(),
        ..skills::types::Skill::default()
    }
}
