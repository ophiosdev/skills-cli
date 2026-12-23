mod common;
use skills::agents::definitions::{
    get_non_universal_agents, get_universal_agents, get_visible_universal_agents,
};
use skills::types::AgentType;
use std::path::{Path, MAIN_SEPARATOR};

use common::EnvGuard;
#[test]
fn uses_shared_project_and_global_roots_discovered_natively() {
    let home = tempfile::tempdir().unwrap();
    let home_str = home.path().to_string_lossy().into_owned();
    let _env = EnvGuard::set(&[
        ("HOME", Some(home_str.clone())),
        ("USERPROFILE", Some(home_str)),
        ("XDG_CONFIG_HOME", None),
    ]);
    let agent = skills::agents::definitions::get_agent(AgentType::Fx).unwrap();
    assert_eq!(
        Path::new(&agent.skills_dir),
        Path::new(&format!(".agents{MAIN_SEPARATOR}skills"))
    );
    assert_eq!(
        agent.global_skills_dir.as_deref().map(Path::new),
        Some(home.path().join(".agents").join("skills")).as_deref()
    );
}

#[test]
fn shows_fx_in_main_universal_section_only() {
    assert!(get_universal_agents().contains(&AgentType::Fx));
    assert!(get_visible_universal_agents().contains(&AgentType::Fx));
    assert!(!get_non_universal_agents().contains(&AgentType::Fx));
}
