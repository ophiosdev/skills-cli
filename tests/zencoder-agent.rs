//! Ported from referenences/vendor/skills/tests/zencoder-agent.test.ts
use skills::agents::definitions::{
    get_agent, is_universal_agent, reads_canonical_globally, AGENT_PROJECT_SKILL_DIRS,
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
fn installs_into_universal_agents_skills_directory() {
    let home = tempfile::tempdir().unwrap();
    let home_str = home.path().to_string_lossy().into_owned();
    let _env = EnvGuard::set(&[
        ("HOME", Some(home_str.clone())),
        ("USERPROFILE", Some(home_str)),
        ("XDG_CONFIG_HOME", None),
    ]);
    let agent = get_agent(AgentType::Zencoder).unwrap();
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
    assert!(is_universal_agent(AgentType::Zencoder));
    assert!(reads_canonical_globally(AgentType::Zencoder));
}

#[test]
fn keeps_legacy_project_discovery_path() {
    assert!(AGENT_PROJECT_SKILL_DIRS.contains(&".zencoder/skills"));
}
