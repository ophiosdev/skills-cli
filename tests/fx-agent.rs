//! Ported from referenences/vendor/skills/tests/fx-agent.test.ts
use skills::agents::definitions::{
    get_non_universal_agents, get_universal_agents, get_visible_universal_agents,
};
use skills::types::AgentType;
use std::ffi::OsString;
use std::sync::{Mutex, MutexGuard};

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct EnvGuard {
    _lock: MutexGuard<'static, ()>,
    saved: Vec<(&'static str, Option<OsString>)>,
}

impl EnvGuard {
    fn set(pairs: &[(&'static str, Option<String>)]) -> Self {
        let lock = ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let mut saved = Vec::with_capacity(pairs.len());
        for (key, value) in pairs {
            saved.push((*key, std::env::var_os(key)));
            match value {
                Some(value) => std::env::set_var(key, value),
                None => std::env::remove_var(key),
            }
        }
        Self { _lock: lock, saved }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (key, value) in &self.saved {
            match value {
                Some(value) => std::env::set_var(key, value),
                None => std::env::remove_var(key),
            }
        }
    }
}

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
    assert_eq!(agent.skills_dir, ".agents/skills");
    assert_eq!(
        agent.global_skills_dir,
        Some(
            home.path()
                .join(".agents")
                .join("skills")
                .to_string_lossy()
                .into_owned()
        )
    );
}

#[test]
fn shows_fx_in_main_universal_section_only() {
    assert!(get_universal_agents().contains(&AgentType::Fx));
    assert!(get_visible_universal_agents().contains(&AgentType::Fx));
    assert!(!get_non_universal_agents().contains(&AgentType::Fx));
}
