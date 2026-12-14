//! Ported from referenences/vendor/skills/tests/posit-assistant-agent.test.ts
use skills::agents::definitions::{get_agent, is_posit_assistant_installed};
use skills::skills::discovery::{discover_skills, DiscoverSkillsOptions};
use skills::sources::blob::{find_skill_md_paths, RepoTree, TreeEntry};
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
fn uses_documented_project_and_global_directories() {
    let home = tempfile::tempdir().unwrap();
    let home_str = home.path().to_string_lossy().into_owned();
    let _env = EnvGuard::set(&[
        ("HOME", Some(home_str.clone())),
        ("USERPROFILE", Some(home_str)),
        ("XDG_CONFIG_HOME", None),
    ]);
    let agent = get_agent(AgentType::PositAssistant).unwrap();
    assert_eq!(agent.name, "posit-assistant");
    assert_eq!(agent.display_name, "Posit Assistant");
    assert_eq!(agent.skills_dir, ".posit/assistant/skills");
    assert_eq!(
        agent.global_skills_dir,
        Some(
            home.path()
                .join(".posit")
                .join("assistant")
                .join("skills")
                .to_string_lossy()
                .into_owned()
        )
    );
}

#[test]
fn detects_posit_assistant_from_config_directory() {
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(home.path().join(".posit/assistant")).unwrap();
    assert!(is_posit_assistant_installed(Some(home.path())));
}

#[test]
fn detects_posit_assistant_from_legacy_config_directory() {
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(home.path().join(".positai")).unwrap();
    assert!(is_posit_assistant_installed(Some(home.path())));
}

#[test]
fn returns_false_when_no_known_path_exists() {
    let home = tempfile::tempdir().unwrap();
    assert!(!is_posit_assistant_installed(Some(home.path())));
}

#[test]
fn discovers_posit_and_standard_project_skills() {
    let project = tempfile::tempdir().unwrap();
    for (dir, name, description) in [
        (
            ".posit/assistant/skills/posit-skill",
            "posit-skill",
            "posit-skill test skill",
        ),
        (
            "skills/standard-skill",
            "standard-skill",
            "standard-skill test skill",
        ),
    ] {
        let path = project.path().join(dir);
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(
            path.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: {description}\n---\n\n# {name}\n"),
        )
        .unwrap();
    }
    let found = discover_skills(project.path(), None, &DiscoverSkillsOptions::default()).unwrap();
    let mut names = found
        .iter()
        .map(|skill| skill.name.as_str())
        .collect::<Vec<_>>();
    names.sort();
    assert_eq!(names, vec!["posit-skill", "standard-skill"]);
}

#[test]
fn discovers_posit_skill_from_github_tree() {
    let paths = find_skill_md_paths(
        &RepoTree {
            sha: "root-sha".into(),
            branch: "main".into(),
            tree: vec![
                TreeEntry {
                    path: ".claude/skills/standard-skill/SKILL.md".into(),
                    ty: "blob".into(),
                    sha: "standard-sha".into(),
                    ..TreeEntry::default()
                },
                TreeEntry {
                    path: ".posit/assistant/skills/posit-skill/SKILL.md".into(),
                    ty: "blob".into(),
                    sha: "posit-sha".into(),
                    ..TreeEntry::default()
                },
            ],
        },
        None,
        &[],
    );
    assert!(paths.contains(&".posit/assistant/skills/posit-skill/SKILL.md".to_string()));
}
