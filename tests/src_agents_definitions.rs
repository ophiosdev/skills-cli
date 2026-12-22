use skills::agents::definitions::*;
use skills::types::AgentType;
use std::path::{Path, MAIN_SEPARATOR};
use std::sync::Mutex;

static ENV_LOCK: Mutex<()> = Mutex::new(());

#[test]
fn imports_registry_without_eager_filesystem_observable_contract() {
    let ids = get_agent_ids();
    assert_eq!(agents().len(), ids.len());
    assert!(ids.contains(&AgentType::Openclaw));
    let openclaw = get_agent(AgentType::Openclaw).unwrap();
    assert_eq!(openclaw.display_name, "OpenClaw");
    assert_eq!(openclaw.skills_dir, "skills");
    let home = tempfile::tempdir().unwrap();
    assert_eq!(
        get_openclaw_global_skills_dir(Some(home.path())),
        home.path().join(format!(".openclaw{MAIN_SEPARATOR}skills"))
    );
}

#[test]
fn supports_registry_lookup_contract() {
    let ids = get_agent_ids();
    assert_eq!(
        agents()
            .iter()
            .map(|agent| AgentType::from_str_id(&agent.name).unwrap())
            .collect::<Vec<_>>(),
        ids
    );
    assert_eq!(
        agents()
            .iter()
            .map(|agent| agent.name.as_str())
            .collect::<Vec<_>>(),
        ids.iter().map(AgentType::as_str).collect::<Vec<_>>()
    );
    assert!(is_valid_agent_id("claude-code"));
    assert!(!is_valid_agent_id("nonexistent-agent"));
    assert_eq!(AgentType::from_str_id("nonexistent-agent"), None);
    assert!(get_agent(AgentType::ClaudeCode).is_some());
    assert_eq!(
        get_agent(AgentType::ClaudeCode),
        get_agent(AgentType::ClaudeCode)
    );
}

#[test]
fn resolves_environment_dependent_global_directories() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let old_claude = std::env::var_os("CLAUDE_CONFIG_DIR");
    let old_xdg = std::env::var_os("XDG_CONFIG_HOME");
    let first = std::env::temp_dir().join("dynamic-claude-1");
    let second = std::env::temp_dir().join("dynamic-claude-2");
    std::env::set_var("CLAUDE_CONFIG_DIR", &first);
    assert_eq!(
        get_agent(AgentType::ClaudeCode)
            .unwrap()
            .global_skills_dir
            .as_deref(),
        Some(first.join("skills").to_str().unwrap())
    );
    assert_eq!(
        get_agent_skills_dir_map(true, None).get(&AgentType::ClaudeCode),
        Some(&first.join("skills").to_string_lossy().into_owned())
    );
    std::env::set_var("CLAUDE_CONFIG_DIR", &second);
    assert_eq!(
        get_agent(AgentType::ClaudeCode)
            .unwrap()
            .global_skills_dir
            .as_deref(),
        Some(second.join("skills").to_str().unwrap())
    );
    assert_eq!(
        get_agent_skills_dir_map(true, None).get(&AgentType::ClaudeCode),
        Some(&second.join("skills").to_string_lossy().into_owned())
    );
    let xdg = std::env::temp_dir().join("dynamic-xdg");
    std::env::set_var("XDG_CONFIG_HOME", &xdg);
    assert_eq!(
        get_agent(AgentType::Opencode)
            .unwrap()
            .global_skills_dir
            .as_deref()
            .map(Path::new),
        Some(xdg.join(format!("opencode{MAIN_SEPARATOR}skills"))).as_deref()
    );
    assert_eq!(
        get_agent_skills_dir_map(true, None)
            .get(&AgentType::Opencode)
            .map(Path::new),
        Some(xdg.join(format!("opencode{MAIN_SEPARATOR}skills"))).as_deref()
    );
    for (key, value) in [
        ("CLAUDE_CONFIG_DIR", old_claude),
        ("XDG_CONFIG_HOME", old_xdg),
    ] {
        if let Some(value) = value {
            std::env::set_var(key, value);
        } else {
            std::env::remove_var(key);
        }
    }
}

#[test]
fn exposes_agent_capability_helpers() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    assert!(supports_global_install(AgentType::ClaudeCode));
    assert!(!supports_global_install(AgentType::Eve));
    assert!(!supports_global_install(AgentType::Promptscript));
    let claude_global = get_agent(AgentType::ClaudeCode)
        .unwrap()
        .global_skills_dir
        .unwrap();
    assert_eq!(
        get_agent_skills_dir_map(true, None).get(&AgentType::ClaudeCode),
        Some(&claude_global)
    );
    assert_eq!(
        get_agent_skills_dir_map(true, None).get(&AgentType::Eve),
        None
    );
    assert!(get_subagent_agents().contains(&AgentType::Eve));
    assert!(get_own_canonical_agents().contains(&AgentType::Eve));
    assert_eq!(
        get_use_supported_agents(),
        vec![
            AgentType::ClaudeCode,
            AgentType::Codex,
            AgentType::SarvamCode
        ]
    );
    assert_eq!(
        get_agent(AgentType::ClaudeCode)
            .unwrap()
            .use_command
            .as_deref(),
        Some("claude")
    );
    assert_eq!(
        get_agent(AgentType::Replit)
            .unwrap()
            .exclude_from_find_skills,
        Some(true)
    );
    let project = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(project.path().join(format!(
        "agent{MAIN_SEPARATOR}subagents{MAIN_SEPARATOR}helper"
    )))
    .unwrap();
    assert_eq!(
        get_all_subagent_skills_dirs(Some(project.path())),
        vec![(
            AgentType::Eve,
            project.path().join(format!(
                "agent{MAIN_SEPARATOR}subagents{MAIN_SEPARATOR}helper{MAIN_SEPARATOR}skills"
            ))
        )]
    );
}
