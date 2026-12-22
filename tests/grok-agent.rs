use skills::agents::definitions::get_agent;
use skills::skills::discovery::{discover_skills, DiscoverSkillsOptions};
use skills::sources::blob::{find_skill_md_paths, RepoTree, TreeEntry};
use skills::types::AgentType;
use std::ffi::OsString;
use std::path::{Path, MAIN_SEPARATOR};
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
fn uses_grok_project_and_global_skills_paths() {
    let grok_home = tempfile::tempdir().unwrap();
    let _env = EnvGuard::set(&[(
        "GROK_HOME",
        Some(grok_home.path().to_string_lossy().into_owned()),
    )]);
    let agent = get_agent(AgentType::Grok).unwrap();
    assert_eq!(agent.name, "grok");
    assert_eq!(agent.display_name, "Grok Build");
    assert_eq!(
        Path::new(&agent.skills_dir),
        Path::new(&format!(".grok{MAIN_SEPARATOR}skills"))
    );
    assert_eq!(
        agent.global_skills_dir,
        Some(
            grok_home
                .path()
                .join("skills")
                .to_string_lossy()
                .into_owned()
        )
    );
}

#[test]
fn detects_grok_from_resolved_home_directory() {
    let home = tempfile::tempdir().unwrap();
    let _env = EnvGuard::set(&[(
        "GROK_HOME",
        Some(home.path().to_string_lossy().into_owned()),
    )]);
    let detected = skills::agents::definitions::detect_installed_agents(None).unwrap();
    assert!(detected.contains(&AgentType::Grok));
}

#[test]
fn returns_false_when_resolved_grok_home_missing() {
    let home = tempfile::tempdir().unwrap();
    let _env = EnvGuard::set(&[(
        "GROK_HOME",
        Some(home.path().join("missing").to_string_lossy().into_owned()),
    )]);
    let detected = skills::agents::definitions::detect_installed_agents(None).unwrap();
    assert!(!detected.contains(&AgentType::Grok));
}

#[test]
fn discovers_grouped_project_skills_under_grok_directory() {
    let project = tempfile::tempdir().unwrap();
    let skill = project.path().join(format!(".grok{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}team{MAIN_SEPARATOR}review{MAIN_SEPARATOR}SKILL.md"));
    std::fs::create_dir_all(skill.parent().unwrap()).unwrap();
    std::fs::write(
        &skill,
        "---\nname: review\ndescription: Review code changes.\n---\n\n# Review\n",
    )
    .unwrap();
    let source = project.path().join(format!(
        "skills{MAIN_SEPARATOR}source{MAIN_SEPARATOR}SKILL.md"
    ));
    std::fs::create_dir_all(source.parent().unwrap()).unwrap();
    std::fs::write(
        &source,
        "---\nname: source\ndescription: Source skill.\n---\n\n# Source\n",
    )
    .unwrap();
    let found = discover_skills(project.path(), None, &DiscoverSkillsOptions::default()).unwrap();
    let mut names = found
        .iter()
        .map(|skill| skill.name.clone())
        .collect::<Vec<_>>();
    names.sort();
    assert_eq!(names, vec!["review", "source"]);
}

#[test]
fn discovers_grouped_grok_skills_from_remote_tree() {
    let mut paths = find_skill_md_paths(
        &RepoTree {
            sha: "root-sha".into(),
            branch: "main".into(),
            tree: vec![
                TreeEntry {
                    path: "skills/source/SKILL.md".into(),
                    ty: "blob".into(),
                    sha: "source-skill-sha".into(),
                    ..TreeEntry::default()
                },
                TreeEntry {
                    path: ".grok/skills/team/review/SKILL.md".into(),
                    ty: "blob".into(),
                    sha: "skill-sha".into(),
                    ..TreeEntry::default()
                },
            ],
        },
        None,
        &[],
    );
    paths.sort();
    assert_eq!(
        paths,
        vec![
            ".grok/skills/team/review/SKILL.md",
            "skills/source/SKILL.md"
        ]
    );
}
