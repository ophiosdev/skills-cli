use skills::agents::definitions::{detect_installed_agents, get_agent};
use skills::agents::installer::{install_skill_for_agent, InstallOptions};
use skills::types::{AgentType, InstallMode, Skill};
use std::ffi::OsString;
use std::path::Path;
#[cfg(not(windows))]
use std::path::MAIN_SEPARATOR;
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

fn lossy(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

// upstream injects platform via vi.mock('os'); the Rust stub has no platform seam.
// The non-Windows branch is asserted on every non-Windows host (linux and
// darwin share it); Windows-only branches are cfg(windows), not simulated.
#[cfg(not(windows))]
#[test]
fn uses_reasonix_home_path_on_linux_and_darwin_with_appdata_set() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let roaming = root.path().join("roaming");
    let _env = EnvGuard::set(&[
        ("HOME", Some(lossy(&home))),
        ("USERPROFILE", Some(lossy(&home))),
        ("REASONIX_HOME", Some(String::new())),
        ("APPDATA", Some(lossy(&roaming))),
    ]);
    let agent = get_agent(AgentType::Reasonix).unwrap();
    assert_eq!(
        Path::new(&agent.skills_dir),
        Path::new(&format!(".reasonix{MAIN_SEPARATOR}skills"))
    );
    assert_eq!(
        agent.global_skills_dir,
        Some(lossy(&home.join(".reasonix").join("skills")))
    );
}

#[cfg(windows)]
#[test]
fn uses_windows_roaming_directory_and_detects_installation() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let roaming = root.path().join("roaming");
    std::fs::create_dir_all(roaming.join("reasonix")).unwrap();
    let _env = EnvGuard::set(&[
        ("HOME", Some(lossy(&home))),
        ("USERPROFILE", Some(lossy(&home))),
        ("REASONIX_HOME", Some(String::new())),
        ("APPDATA", Some(lossy(&roaming))),
    ]);
    let agent = get_agent(AgentType::Reasonix).unwrap();
    assert_eq!(
        agent.global_skills_dir,
        Some(lossy(&roaming.join("reasonix").join("skills")))
    );
    assert!(detect_installed_agents(None)
        .unwrap()
        .contains(&AgentType::Reasonix));
}

#[cfg(windows)]
#[test]
fn falls_back_to_appdata_roaming_when_appdata_blank_on_windows() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let _env = EnvGuard::set(&[
        ("HOME", Some(lossy(&home))),
        ("USERPROFILE", Some(lossy(&home))),
        ("REASONIX_HOME", Some(String::new())),
        ("APPDATA", Some("   ".to_string())),
    ]);
    let agent = get_agent(AgentType::Reasonix).unwrap();
    assert_eq!(
        agent.global_skills_dir,
        Some(lossy(
            &home
                .join("AppData")
                .join("Roaming")
                .join("reasonix")
                .join("skills")
        ))
    );
}

fn installs_into_reasonix_home() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let custom = root.path().join("custom-reasonix");
    let roaming = root.path().join("roaming");
    let source = root.path().join("source");
    std::fs::create_dir_all(&source).unwrap();
    let content = "---\nname: review\ndescription: Review changes.\n---\n\n# Review\n";
    std::fs::write(source.join("SKILL.md"), content).unwrap();
    let skill = Skill {
        name: "review".into(),
        description: "Review changes.".into(),
        path: source.to_string_lossy().into_owned(),
        ..Skill::default()
    };
    let _env = EnvGuard::set(&[
        ("HOME", Some(lossy(&home))),
        ("USERPROFILE", Some(lossy(&home))),
        ("REASONIX_HOME", Some(lossy(&custom))),
        ("APPDATA", Some(lossy(&roaming))),
    ]);
    let agent = get_agent(AgentType::Reasonix).unwrap();
    assert_eq!(agent.global_skills_dir, Some(lossy(&custom.join("skills"))));
    assert!(!detect_installed_agents(None)
        .unwrap()
        .contains(&AgentType::Reasonix));
    let installed = install_skill_for_agent(
        &skill,
        AgentType::Reasonix,
        &InstallOptions {
            global: true,
            mode: Some(InstallMode::Copy),
            ..InstallOptions::default()
        },
    )
    .unwrap();
    assert_eq!(installed, custom.join("skills").join("review"));
    assert_eq!(
        std::fs::read_to_string(installed.join("SKILL.md")).unwrap(),
        content
    );
    assert!(detect_installed_agents(None)
        .unwrap()
        .contains(&AgentType::Reasonix));
}

#[test]
fn installs_into_reasonix_home_on_linux() {
    installs_into_reasonix_home();
}

#[test]
fn installs_into_reasonix_home_on_windows() {
    installs_into_reasonix_home();
}
