mod common;
use skills::agents::definitions::{
    get_agent, is_universal_agent, reads_canonical_globally, AGENT_PROJECT_SKILL_DIRS,
};
use skills::types::AgentType;
use std::path::{Path, MAIN_SEPARATOR};

use common::EnvGuard;
#[test]
fn installs_into_universal_agents_skills_directory() {
    let home = tempfile::tempdir().unwrap();
    let home_str = home.path().to_string_lossy().into_owned();
    let _env = EnvGuard::set(&[
        ("HOME", Some(home_str.clone())),
        ("USERPROFILE", Some(home_str)),
        ("XDG_CONFIG_HOME", None),
    ]);
    let agent = get_agent(AgentType::Zencoder).unwrap();
    assert_eq!(
        Path::new(&agent.skills_dir),
        Path::new(&format!(".agents{MAIN_SEPARATOR}skills"))
    );
    assert_eq!(
        agent.global_skills_dir.as_deref().map(Path::new),
        Some(home.path().join(".agents").join("skills")).as_deref()
    );
    assert!(is_universal_agent(AgentType::Zencoder));
    assert!(reads_canonical_globally(AgentType::Zencoder));
}

#[test]
fn keeps_legacy_project_discovery_path() {
    assert!(AGENT_PROJECT_SKILL_DIRS.contains(&".zencoder/skills"));
}
