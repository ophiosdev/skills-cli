//!
//! Deviations from the upstream mock-based test:
//! - upstream seeds history with `saveSelectedAgents(['claude-code'])` and mocks
//!   `searchMultiselect` to return `['windsurf']`, then asserts the mock was
//!   called with `initialSelected == ['claude-code']` and that
//!   `getLastSelectedAgents()` equals `['windsurf']`.
//! - The CLI port seeds the same history by writing the global lock file at
//!   `$XDG_STATE_HOME/skills/.skill-lock.json` (the file
//!   `saveSelectedAgents` writes) and passes `XDG_STATE_HOME` via `env_of`.
//!   No installed agents exist in the isolated home/project, matching the
//!   upstream `detectInstalledAgents -> []` mock.
//! - Keystrokes drive the real multiselect: type `claude-code`, space to
//!   toggle it, backspace x11 to clear the query, type `windsurf`, space to
//!   toggle it on, enter to submit, then `y` for the sync confirmation.
//!   Toggling `claude-code` off only deselects it if history preselected
//!   it, so its absence from the saved agents proves preselection.
//! - A real submit also saves the locked universal agents, which the upstream
//!   mock bypassed, so the saved list is asserted with `contains` /
//!   `not-contains` instead of exact equality with `['windsurf']`.

mod common;
use common::*;
use std::fs;
use std::path::MAIN_SEPARATOR;

#[test]
fn preselects_the_last_chosen_agents_and_remembers_the_new_choice() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    let state = root.path().join("state");

    // upstream: `await saveSelectedAgents(['claude-code'])`
    let global_lock = state.join(format!("skills{MAIN_SEPARATOR}.skill-lock.json"));
    write_file(
        &global_lock,
        r#"{"lastSelectedAgents":["claude-code"],"skills":{},"version":3}"#,
    );

    write_file(
        &project.join("package.json"),
        r#"{"dependencies":{"lib":"*"}}"#,
    );
    write_file(
        &project.join(format!(
            "node_modules{MAIN_SEPARATOR}lib{MAIN_SEPARATOR}package.json"
        )),
        r#"{"name":"lib"}"#,
    );
    write_file(
        &project.join(format!("node_modules{MAIN_SEPARATOR}lib{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}lib-skill{MAIN_SEPARATOR}SKILL.md")),
        "---\nname: lib-skill\ndescription: d\n---\n",
    );

    // upstream mock returned ['windsurf']; drive the multiselect to the same
    // result: deselect the preselected claude-code, select windsurf,
    // enter to submit, then `y` accepts the sync confirmation.
    let mut input = String::from("claude-code ");
    input.push_str(&"\u{7f}".repeat(11));
    input.push_str("windsurf \ry");

    let env = env_of(&[("XDG_STATE_HOME", state.to_str().unwrap())]);
    let result = run_cli_with_input(&["sync"], &input, Some(&project), Some(&env));

    assert_eq!(
        result.exit_code, 0,
        "stdout={}\nstderr={}",
        result.stdout, result.stderr
    );
    // The preselected history is rendered in the prompt's selected summary.
    assert!(
        result.stdout.contains("Claude Code"),
        "preselected claude-code not shown in prompt frames:\n{}",
        result.stdout
    );

    let lock: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&global_lock).unwrap()).unwrap();
    let saved: Vec<String> = lock["lastSelectedAgents"]
        .as_array()
        .expect("lastSelectedAgents array")
        .iter()
        .filter_map(|v| v.as_str().map(|s| s.to_string()))
        .collect();
    assert!(
        saved.contains(&"windsurf".to_string()),
        "saved agents must remember the new choice: {saved:?}"
    );
    assert!(
        !saved.contains(&"claude-code".to_string()),
        "claude-code was preselected and toggled off, so it must not be saved: {saved:?}"
    );
}
