mod common;
use skills::agents::definitions::{get_agent, is_universal_agent};
use skills::types::AgentType;
use std::path::{Path, MAIN_SEPARATOR};

use common::EnvGuard;
#[test]
fn uses_universal_agents_skills_directory() {
    let home = tempfile::tempdir().unwrap();
    let home_str = home.path().to_string_lossy().into_owned();
    let _env = EnvGuard::set(&[
        ("HOME", Some(home_str.clone())),
        ("USERPROFILE", Some(home_str)),
        ("XDG_CONFIG_HOME", None),
    ]);
    let agent = get_agent(AgentType::Pi).unwrap();
    assert_eq!(agent.name, "pi");
    assert_eq!(agent.display_name, "Pi");
    assert_eq!(
        Path::new(&agent.skills_dir),
        Path::new(&format!(".agents{MAIN_SEPARATOR}skills"))
    );
    assert_eq!(
        agent.global_skills_dir.as_deref().map(Path::new),
        Some(home.path().join(".agents").join("skills")).as_deref()
    );
    assert!(is_universal_agent(AgentType::Pi));
}

#[test]
fn accepts_pi_as_use_agent() {
    let parsed = skills::commands::use_::parse_use_options(&[
        "vercel-labs/agent-skills".into(),
        "--agent".into(),
        "pi".into(),
    ])
    .unwrap();
    assert_eq!(parsed.options.agent, Some(vec!["pi".to_string()]));
    assert!(parsed.errors.is_empty());
}
