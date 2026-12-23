use common::assert_ok;
mod common;
use skills::agents::definitions::get_agent;
use skills::commands::add::targets::skip_agents_without_global_dir;
use skills::types::AgentType;
use std::fs;
use std::path::MAIN_SEPARATOR;

fn add_inside_agent(
    agent_args: &[&str],
) -> (tempfile::TempDir, std::path::PathBuf, common::CliResult) {
    let root = tempfile::tempdir().expect("temp root");
    let home = root.path().join("home");
    fs::create_dir_all(home.join(".claude")).expect("Claude marker");
    let source = root
        .path()
        .join(format!("source{MAIN_SEPARATOR}probe-skill"));
    common::write_file(
        &source.join("SKILL.md"),
        "---\nname: probe-skill\ndescription: Probe\n---\n",
    );
    let source_path = root.path().join("source");
    let source_s = source_path.to_str().expect("source path");
    let mut args = vec!["add", source_s, "-g", "-y"];
    args.extend_from_slice(agent_args);
    let env = common::env_of(&[
        ("HOME", home.to_str().expect("home path")),
        ("USERPROFILE", home.to_str().expect("home path")),
        ("AI_AGENT", "claude-code"),
    ]);
    let result = common::run_cli(&args, Some(root.path()), Some(&env), None, None);
    (root, home, result)
}

fn combined_output(result: &common::CliResult) -> String {
    format!("{}\n{}", result.stdout, result.stderr)
}

#[test]
fn fixture_agents_differ_in_global_support() {
    assert!(get_agent(AgentType::ClaudeCode)
        .unwrap()
        .global_skills_dir
        .is_some());
    assert!(get_agent(AgentType::Promptscript)
        .unwrap()
        .global_skills_dir
        .is_none());
}

#[test]
fn skips_unsupported_agent_on_global_install() {
    assert_eq!(
        skip_agents_without_global_dir(
            &[AgentType::ClaudeCode, AgentType::Promptscript],
            true,
            false
        ),
        vec![AgentType::ClaudeCode]
    );
}

#[test]
fn leaves_project_installs_alone() {
    assert_eq!(
        skip_agents_without_global_dir(
            &[AgentType::ClaudeCode, AgentType::Promptscript],
            false,
            false
        ),
        vec![AgentType::ClaudeCode, AgentType::Promptscript]
    );
}

// upstream also asserts the mocked log.info was called exactly once with
// 'Skipping Eve: no global skills directory'. The Rust stub has no
// log-capture seam, so that notice is asserted via CLI output instead
// (PromptScript case below); upstream has no Eve CLI case.
#[test]
fn skips_automatic_unsupported_agent_in_mixed_selection() {
    assert_eq!(
        skip_agents_without_global_dir(
            &[
                AgentType::ClaudeCode,
                AgentType::Promptscript,
                AgentType::Eve
            ],
            true,
            true
        ),
        vec![AgentType::ClaudeCode, AgentType::Promptscript]
    );
}

#[test]
fn keeps_selection_when_no_agent_supports_global_install() {
    assert_eq!(
        skip_agents_without_global_dir(&[AgentType::Promptscript], true, false),
        vec![AgentType::Promptscript]
    );
}

#[test]
fn keeps_all_unsupported_fallback_for_partial_explicit_selection() {
    assert_eq!(
        skip_agents_without_global_dir(&[AgentType::Promptscript, AgentType::Eve], true, true),
        vec![AgentType::Promptscript, AgentType::Eve]
    );
}

#[test]
fn global_cli_install_skips_default_promptscript_without_failure() {
    let (_root, home, result) = add_inside_agent(&[]);
    assert_ok(&result);
    assert!(!result.stdout.contains("Failed to install"));
    assert!(!result
        .stdout
        .contains("does not support global skill installation"));
    assert_eq!(
        combined_output(&result)
            .matches("Skipping PromptScript: no global skills directory")
            .count(),
        1
    );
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
}

#[test]
fn global_cli_install_reports_explicit_promptscript_error() {
    let (_root, _home, result) = add_inside_agent(&["-a", "claude-code", "promptscript"]);
    assert!(result
        .stdout
        .contains("PromptScript does not support global skill installation"));
    assert_eq!(
        combined_output(&result)
            .matches("Skipping PromptScript: no global skills directory")
            .count(),
        0
    );
}
