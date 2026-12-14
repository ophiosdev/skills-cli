use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct CliResult {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: i32,
}

const LOGO_CHARS: &[&str] = &["\u{2588}", "\u{2554}", "\u{255a}"];

pub fn strip_ansi(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for n in chars.by_ref() {
                    if ('@'..='~').contains(&n) {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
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

pub fn ambient_agent_env_keys(env: &HashMap<String, String>) -> Vec<String> {
    todo!("port: utils::test_utils::ambient_agent_env_keys")
}

pub fn create_cli_test_environment(
    overrides: Option<&HashMap<String, String>>,
) -> HashMap<String, String> {
    todo!("port: utils::test_utils::create_cli_test_environment")
}

pub fn create_test_home_environment(home: &Path) -> HashMap<String, String> {
    todo!("port: utils::test_utils::create_test_home_environment")
}

fn cli_path() -> PathBuf {
    std::env::var("SKILLS_TEST_CLI_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("skills"))
}

pub fn run_cli(
    args: &[&str],
    cwd: Option<&Path>,
    env: Option<&HashMap<String, String>>,
    _timeout_ms: Option<u64>,
    input: Option<&str>,
) -> CliResult {
    todo!("port: utils::test_utils::run_cli (harness in tests/common is authoritative)")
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
    run_cli(args, cwd, env, None, Some(input))
}
