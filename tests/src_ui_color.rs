//!
//! upstream `runRaw` spawns the CLI with a pipe (never a TTY) and the raw,
//! unstripped stdout. `common::run_cli` strips ANSI, so this file uses
//! its own raw `Command` helper built on `common::cli_bin()` WITHOUT
//! `strip_ansi`, and deletes the detection env vars
//! (`NO_COLOR`/`FORCE_COLOR`/`CI`/`TERM`) via `env_remove` to get the
//! upstream baseline before applying per-case overrides. The pure
//! `color_enabled()` cases run in-process under a static Mutex with
//! env save/restore, since they mutate process env.
//!
//! Hygiene scans mirror upstream: Rust sources are `.rs` files under `src/`,
//! the upstream allowed set maps `ui/color`->`ui/color.rs`,
//! `skills/sanitize`->`skills/sanitize.rs`,
//! `commands/find`->`commands/find.rs`,
//! `ui/search-multiselect`->`ui/search_multiselect.rs`, and upstream
//! `utils/test-utils` maps to `utils/test_utils.rs`.
mod common;
use common::cli_bin;
use skills::ui::color::color_enabled;
use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf, MAIN_SEPARATOR};
use std::process::{Command, Stdio};
use std::sync::{Mutex, MutexGuard};

const DETECTION_VARS: [&str; 4] = ["NO_COLOR", "FORCE_COLOR", "CI", "TERM"];

/// Raw (never ANSI-stripped) CLI run, upstream `runRaw` equivalent.
fn run_raw(args: &[&str], overrides: &[(&str, &str)]) -> String {
    let home = tempfile::tempdir().expect("temp home");
    let cwd = tempfile::tempdir().expect("temp cwd");
    let mut cmd = Command::new(cli_bin());
    cmd.args(args)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", home.path().as_os_str())
        .env("USERPROFILE", home.path().as_os_str())
        .current_dir(cwd.path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Detection contract is defined entirely by the overrides below.
    for key in DETECTION_VARS {
        cmd.env_remove(key);
    }
    for (k, v) in overrides {
        cmd.env(k, v);
    }
    let output = cmd.output().expect("spawn skills cli");
    assert!(
        output.status.success(),
        "args={args:?} status={} stderr={}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn emits_no_ansi_codes_when_piped_for_list_and_help() {
    for args in [&["list"][..], &["--help"][..]] {
        let output = run_raw(args, &[]);
        assert!(!output.trim().is_empty(), "args={args:?}");
        assert!(
            !output.contains("\u{1b}["),
            "args={args:?} output={output:?}"
        );
    }
}

#[test]
fn emits_color_when_force_color_or_ci_is_set() {
    for (k, v) in [("FORCE_COLOR", "1"), ("CI", "true")] {
        let output = run_raw(&["list"], &[(k, v)]);
        assert!(output.contains("\u{1b}["), "{k}={v} output={output:?}");
    }
}

#[test]
fn honors_color_flag() {
    let output = run_raw(&["list", "--color"], &[]);
    assert!(output.contains("\u{1b}["), "output={output:?}");
}

#[test]
fn no_color_wins_over_force_color_and_ci() {
    for overrides in [
        vec![("NO_COLOR", "1"), ("FORCE_COLOR", "1")],
        vec![("NO_COLOR", "1"), ("CI", "true")],
    ] {
        let output = run_raw(&["list"], &overrides);
        assert!(
            !output.contains("\u{1b}["),
            "overrides={overrides:?} output={output:?}"
        );
    }
}

#[test]
fn no_color_flag_wins_over_force_color() {
    let output = run_raw(&["list", "--no-color"], &[("FORCE_COLOR", "1")]);
    assert!(!output.contains("\u{1b}["), "output={output:?}");
}

// ---------- pure color_enabled() under env lock ----------

static ENV_LOCK: Mutex<()> = Mutex::new(());
fn lock_env() -> MutexGuard<'static, ()> {
    ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}
struct EnvRestore {
    _guard: MutexGuard<'static, ()>,
    saved: Vec<(String, Option<OsString>)>,
}
impl EnvRestore {
    fn new() -> Self {
        let guard = lock_env();
        let saved = DETECTION_VARS
            .iter()
            .map(|k| ((*k).to_string(), std::env::var_os(k)))
            .collect();
        Self {
            _guard: guard,
            saved,
        }
    }
    fn clear(&self) {
        for k in DETECTION_VARS {
            std::env::remove_var(k);
        }
    }
}
impl Drop for EnvRestore {
    fn drop(&mut self) {
        for (k, v) in self.saved.drain(..) {
            match v {
                Some(v) => std::env::set_var(&k, v),
                None => std::env::remove_var(&k),
            }
        }
    }
}

#[test]
fn color_detection_uses_process_environment() {
    let env = EnvRestore::new();
    // Baseline: no force/CI/NO_COLOR and TERM=dumb -> off (also off on a
    // TTY, because TERM=dumb blocks the TTY branch).
    env.clear();
    std::env::set_var("TERM", "dumb");
    assert!(!color_enabled());

    std::env::set_var("FORCE_COLOR", "1");
    assert!(color_enabled(), "FORCE_COLOR=1 must enable");

    std::env::remove_var("FORCE_COLOR");
    std::env::set_var("CI", "true");
    assert!(color_enabled(), "CI=true must enable");

    std::env::set_var("NO_COLOR", "1");
    assert!(!color_enabled(), "NO_COLOR must win over CI");

    std::env::set_var("FORCE_COLOR", "1");
    assert!(!color_enabled(), "NO_COLOR must win over FORCE_COLOR");

    // upstream: `env.NO_COLOR` empty string is falsy, so FORCE_COLOR applies.
    std::env::set_var("NO_COLOR", "");
    assert!(color_enabled(), "empty NO_COLOR must not disable");

    std::env::remove_var("NO_COLOR");
    std::env::remove_var("FORCE_COLOR");
    std::env::remove_var("CI");
    assert!(!color_enabled(), "TERM=dumb baseline must be off");
}

// ---------- source-tree hygiene ----------

fn source_files() -> Vec<(String, PathBuf)> {
    let src_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut out = Vec::new();
    let mut stack = vec![src_dir];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("read src dir") {
            let entry = entry.expect("dir entry");
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().map(|e| e == "rs").unwrap_or(false) {
                let rel = path
                    .strip_prefix(Path::new(env!("CARGO_MANIFEST_DIR")).join("src"))
                    .expect("under src")
                    .to_string_lossy()
                    .into_owned();
                if rel == format!("utils{MAIN_SEPARATOR}test_utils.rs") {
                    continue;
                }
                out.push((rel, path));
            }
        }
    }
    out.sort();
    out
}

#[test]
fn keeps_raw_ansi_literals_out_of_the_rest_of_src() {
    // Files allowed to contain raw escape literals (upstream ALLOWED set):
    // - ui/color.rs: the gated palette itself
    // - ui/prompts.rs: clack frame/spinner rendering (TTY redraw + animation)
    // - skills/sanitize.rs: regexes that strip escapes from untrusted metadata
    // - commands/find.rs, ui/search_multiselect.rs: cursor control for
    //   interactive pickers, which only run on a TTY
    let allowed: HashSet<String> = HashSet::from([
        format!("ui{MAIN_SEPARATOR}color.rs"),
        format!("ui{MAIN_SEPARATOR}prompts.rs"),
        format!("skills{MAIN_SEPARATOR}sanitize.rs"),
        format!("commands{MAIN_SEPARATOR}find.rs"),
        format!("ui{MAIN_SEPARATOR}search_multiselect.rs"),
    ]);
    let needles = [r"\x1b[", r"\u{1b}[", r"\u001b[", r"\033[", r"\e["];
    let mut offenders: Vec<String> = Vec::new();
    for (rel, path) in source_files() {
        if allowed.contains(&rel) {
            continue;
        }
        let text = std::fs::read_to_string(&path).expect("read source");
        if needles.iter().any(|n| text.contains(n)) {
            offenders.push(rel);
        }
    }
    assert_eq!(offenders, Vec::<String>::new());
}

#[test]
fn routes_picocolors_through_ui_color() {
    let mut offenders: Vec<String> = Vec::new();
    for (rel, path) in source_files() {
        if rel == format!("ui{MAIN_SEPARATOR}color.rs") {
            continue;
        }
        let text = std::fs::read_to_string(&path).expect("read source");
        if text.contains("picocolors") {
            offenders.push(rel);
        }
    }
    assert_eq!(offenders, Vec::<String>::new());
}
