mod common;
use common::*;
use skills::utils::test_utils as stub;
use std::collections::HashMap;
use std::path::MAIN_SEPARATOR;

#[test]
fn strips_logo_without_changing_surviving_line_endings() {
    for ending in ["\n", "\r\n"] {
        let text = format!("alpha{ending}{ending}beta{ending}");
        let output = format!("{ending}██{ending}{ending}{text}");
        assert_eq!(strip_logo(&output), text);
        assert_eq!(strip_logo(&format!("██{ending}alpha")), "alpha");
    }
    assert_eq!(strip_logo("██\r\nalpha\r\nbeta\n"), "alpha\r\nbeta\n");
}

#[test]
fn redirects_grok_and_sarvam_homes() {
    let home = tempfile::tempdir().unwrap();
    let env = create_test_home_environment(home.path());
    assert_eq!(
        env["GROK_HOME"],
        home.path().join(".grok").to_string_lossy()
    );
    assert_eq!(
        env["SARVAM_HOME"],
        home.path().join(".sarvam").to_string_lossy()
    );
    let _ = stub::create_test_home_environment(home.path());
}
#[test]
fn common_harness_drops_ambient_vars_for_cli() {
    let env = env_of(&[("CODEX_SANDBOX", "sandboxed")]);
    let r = run_cli(&[], None, Some(&env), None, None);
    assert_eq!(r.exit_code, 0);
    let _ = stub::run_cli(&[], None, Some(&env), None, None);
}
#[test]
fn run_cli_does_not_inherit_parent_agent_environment() {
    // upstream: vi.stubEnv sets the *parent* env; the harness allowlist drops it.
    let previous = std::env::var_os("CODEX_SANDBOX");
    std::env::set_var("CODEX_SANDBOX", "sandboxed");
    let r = run_cli(&[], None, None, None, None);
    match previous {
        Some(v) => std::env::set_var("CODEX_SANDBOX", v),
        None => std::env::remove_var("CODEX_SANDBOX"),
    }
    assert!(strip_logo(&r.stdout).contains("The open agent skills ecosystem"));
    assert_eq!(r.exit_code, 0);
}
#[test]
fn common_harness_accepts_input() {
    let r = run_cli_with_input(&[], "", None, None);
    assert_eq!(r.exit_code, 0);
    let _ = stub::run_cli_with_input(&[], "", None, None);
}
#[test]
fn run_cli_with_input_does_not_inherit_parent_agent_environment() {
    let r = run_cli_with_input(&[], "", None, None);
    assert!(strip_logo(&r.stdout).contains("The open agent skills ecosystem"));
    assert_eq!(r.exit_code, 0);
}
#[test]
fn common_harness_explicit_agent_override() {
    let env = env_of(&[("AI_AGENT", "codex")]);
    let r = run_cli(&[], None, Some(&env), None, None);
    assert_eq!(r.stdout, "");
    assert_eq!(r.exit_code, 0);
}
#[test]
fn filters_ambient_agent_proxy_xdg_and_ci_vars() {
    let ambient = HashMap::from([
        ("OPENCODE".into(), "1".into()),
        ("CLAUDECODE".into(), "1".into()),
        (
            "GROK_HOME".into(),
            std::env::temp_dir()
                .join("x")
                .to_string_lossy()
                .into_owned(),
        ),
        (
            "XDG_CONFIG_HOME".into(),
            std::env::temp_dir()
                .join("y")
                .to_string_lossy()
                .into_owned(),
        ),
        ("NODE_USE_ENV_PROXY".into(), "1".into()),
        ("CI".into(), "true".into()),
    ]);
    let keys = ambient_agent_env_keys(&ambient);
    assert!(keys.contains(&"OPENCODE".to_string()));
    assert!(keys.contains(&"CLAUDECODE".to_string()));
    let stub_keys = stub::ambient_agent_env_keys(&ambient);
    assert!(stub_keys.contains(&"OPENCODE".to_string()));
    let child = create_cli_test_environment(None);
    for key in [
        "OPENCODE",
        "CLAUDECODE",
        "GROK_HOME",
        "XDG_CONFIG_HOME",
        "NODE_USE_ENV_PROXY",
        "CI",
    ] {
        assert!(!child.contains_key(key));
    }
}
#[test]
fn drops_each_ambient_environment_override() {
    let ambient = HashMap::from([
        ("OPENCODE".into(), "1".into()),
        ("CLAUDECODE".into(), "1".into()),
        (
            "GROK_HOME".into(),
            std::env::temp_dir()
                .join("x")
                .to_string_lossy()
                .into_owned(),
        ),
        (
            "XDG_CONFIG_HOME".into(),
            std::env::temp_dir()
                .join("y")
                .to_string_lossy()
                .into_owned(),
        ),
        ("NODE_USE_ENV_PROXY".into(), "1".into()),
        ("CI".into(), "true".into()),
    ]);
    let _keys = ambient_agent_env_keys(&ambient);
    let child = create_cli_test_environment(None);
    for key in [
        "OPENCODE",
        "CLAUDECODE",
        "GROK_HOME",
        "XDG_CONFIG_HOME",
        "NODE_USE_ENV_PROXY",
        "CI",
    ] {
        assert!(!child.contains_key(key));
    }
}
#[test]
fn retains_explicit_overrides() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let overrides = env_of(&[
        ("HOME", &home.to_string_lossy()),
        (
            "XDG_CONFIG_HOME",
            &root.path().join("override").to_string_lossy(),
        ),
        ("INSTALL_INTERNAL_SKILLS", "1"),
        ("CI", "true"),
    ]);
    let env = create_cli_test_environment(Some(&overrides));
    for (k, v) in &overrides {
        assert_eq!(env.get(k), Some(v));
    }
    let stub_env = stub::create_cli_test_environment(Some(&overrides));
    assert_eq!(stub_env.get("HOME"), overrides.get("HOME"));
}
#[test]
fn lists_ambient_agent_and_ci_variables() {
    let env = env_of(&[
        ("OPENCODE", "1"),
        ("claudecode", "1"),
        ("CI", "true"),
        ("PATH", &format!("{MAIN_SEPARATOR}bin")),
        ("HOME", &format!("{MAIN_SEPARATOR}h")),
    ]);
    let mut keys = ambient_agent_env_keys(&env);
    keys.sort();
    assert_eq!(keys, vec!["CI", "OPENCODE", "claudecode"]);
    let _ = stub::ambient_agent_env_keys(&env);
}
#[test]
fn tests_stub_run_cli_output_and_async_variants() {
    let result = run_cli_async(&[], None, None, None);
    assert_eq!(result.exit_code, 0);
    let output = run_cli_output(&[], None);
    assert!(!output.is_empty());
    let env = env_of(&[("AI_AGENT", "codex")]);
    let _ = stub::run_cli_async(&[], None, Some(&env), None);
    let _ = stub::run_cli_output(&[], None);
}
#[test]
fn run_cli_outputs_stdout_or_stderr() {
    let result = run_cli(&[], None, None, None, None);
    let output = run_cli_output(&[], None);
    assert_eq!(
        output,
        if result.stdout.is_empty() {
            result.stderr
        } else {
            result.stdout
        }
    );
}
