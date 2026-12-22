use skills::agents::definitions::{
    get_agent, is_universal_agent, reads_canonical_globally, AGENT_PROJECT_SKILL_DIRS,
};
use skills::lock::global::get_skill_lock_path;
use skills::types::AgentType;
use std::ffi::OsString;
use std::path::{Path, PathBuf, MAIN_SEPARATOR};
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

fn home_guard(home: &Path) -> EnvGuard {
    let home = home.to_string_lossy().into_owned();
    EnvGuard::set(&[
        ("HOME", Some(home.clone())),
        ("USERPROFILE", Some(home)),
        ("XDG_CONFIG_HOME", None),
    ])
}

fn assert_global(agent: AgentType, expected: PathBuf) {
    let agent = get_agent(agent).unwrap();
    assert_eq!(
        agent.global_skills_dir.as_deref().map(Path::new),
        Some(expected.as_path())
    );
}

fn assert_not_platform_specific(path: &str) {
    for part in ["Library", "Preferences"] {
        assert!(!path.contains(part));
    }
    // Temp homes sit under AppData\Local\Temp on Windows; only the
    // platform Roaming component signals an AppData-based path.
    assert!(!path.contains(&format!("AppData{MAIN_SEPARATOR}Roaming")));
}

#[test]
fn opencode_uses_xdg_global_path() {
    let home = tempfile::tempdir().unwrap();
    let _env = home_guard(home.path());
    assert_global(
        AgentType::Opencode,
        home.path().join(".config").join("opencode").join("skills"),
    );
}

#[test]
fn opencode_global_path_is_not_platform_specific() {
    let home = tempfile::tempdir().unwrap();
    let _env = home_guard(home.path());
    let path = get_agent(AgentType::Opencode)
        .unwrap()
        .global_skills_dir
        .unwrap();
    assert_not_platform_specific(&path);
}

#[test]
fn kimi_uses_current_agent_id() {
    let home = tempfile::tempdir().unwrap();
    let _env = home_guard(home.path());
    assert!(get_agent(AgentType::KimiCodeCli).is_some());
    assert!(get_agent(AgentType::KimiCodeCli).unwrap().name == "kimi-code-cli");
    assert!(AgentType::from_str_id("kimi-cli").is_none());
}

#[test]
fn kimi_uses_agents_global_path() {
    let home = tempfile::tempdir().unwrap();
    let _env = home_guard(home.path());
    assert_global(
        AgentType::KimiCodeCli,
        home.path().join(".agents").join("skills"),
    );
}

#[test]
fn amp_uses_xdg_global_path() {
    let home = tempfile::tempdir().unwrap();
    let _env = home_guard(home.path());
    assert_global(
        AgentType::Amp,
        home.path().join(".config").join("agents").join("skills"),
    );
}

#[test]
fn amp_path_is_not_platform_specific() {
    let home = tempfile::tempdir().unwrap();
    let _env = home_guard(home.path());
    let path = get_agent(AgentType::Amp)
        .unwrap()
        .global_skills_dir
        .unwrap();
    assert_not_platform_specific(&path);
}

#[test]
fn goose_uses_universal_project_path_and_keeps_legacy_discovery() {
    let home = tempfile::tempdir().unwrap();
    let _env = home_guard(home.path());
    let agent = get_agent(AgentType::Goose).unwrap();
    assert_eq!(
        Path::new(&agent.skills_dir),
        Path::new(&format!(".agents{MAIN_SEPARATOR}skills"))
    );
    assert!(is_universal_agent(AgentType::Goose));
    assert!(reads_canonical_globally(AgentType::Goose));
    assert!(AGENT_PROJECT_SKILL_DIRS.contains(&".goose/skills"));
}

#[test]
fn goose_uses_xdg_global_path() {
    let home = tempfile::tempdir().unwrap();
    let _env = home_guard(home.path());
    assert_global(
        AgentType::Goose,
        home.path().join(".config").join("goose").join("skills"),
    );
}

#[test]
fn goose_global_path_is_not_platform_specific() {
    let home = tempfile::tempdir().unwrap();
    let _env = home_guard(home.path());
    let path = get_agent(AgentType::Goose)
        .unwrap()
        .global_skills_dir
        .unwrap();
    assert_not_platform_specific(&path);
}

#[test]
fn antigravity_cli_uses_gemini_config_global_path() {
    let home = tempfile::tempdir().unwrap();
    let _env = home_guard(home.path());
    assert_global(
        AgentType::AntigravityCli,
        home.path().join(".gemini").join("config").join("skills"),
    );
}

#[test]
fn antigravity_cli_shares_global_path_with_antigravity() {
    let home = tempfile::tempdir().unwrap();
    let _env = home_guard(home.path());
    let expected = home
        .path()
        .join(".gemini")
        .join("config")
        .join("skills")
        .to_string_lossy()
        .into_owned();
    let cli = get_agent(AgentType::AntigravityCli)
        .unwrap()
        .global_skills_dir
        .unwrap();
    let app = get_agent(AgentType::Antigravity)
        .unwrap()
        .global_skills_dir
        .unwrap();
    assert_eq!(Path::new(&cli), Path::new(&expected));
    assert_eq!(Path::new(&app), Path::new(&expected));
}

#[test]
fn uses_xdg_state_home_for_skill_lock_path() {
    let home = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let home_str = home.path().to_string_lossy().into_owned();
    let _env = EnvGuard::set(&[
        ("HOME", Some(home_str.clone())),
        ("USERPROFILE", Some(home_str)),
        (
            "XDG_STATE_HOME",
            Some(state.path().to_string_lossy().into_owned()),
        ),
    ]);
    assert_eq!(
        get_skill_lock_path(),
        state.path().join("skills").join(".skill-lock.json")
    );
}

#[test]
fn falls_back_to_home_agents_for_skill_lock_path() {
    let home = tempfile::tempdir().unwrap();
    let home_str = home.path().to_string_lossy().into_owned();
    let _env = EnvGuard::set(&[
        ("HOME", Some(home_str.clone())),
        ("USERPROFILE", Some(home_str)),
        ("XDG_STATE_HOME", None),
    ]);
    assert_eq!(
        get_skill_lock_path(),
        home.path().join(".agents").join(".skill-lock.json")
    );
}

#[test]
fn cursor_uses_home_based_global_path() {
    let home = tempfile::tempdir().unwrap();
    let _env = home_guard(home.path());
    assert_global(
        AgentType::Cursor,
        home.path().join(".cursor").join("skills"),
    );
}

#[test]
fn cline_uses_home_based_global_path() {
    let home = tempfile::tempdir().unwrap();
    let _env = home_guard(home.path());
    assert_global(AgentType::Cline, home.path().join(".agents").join("skills"));
}
