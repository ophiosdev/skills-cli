mod common;
use common::create_test_home_environment;
use skills::agents::installer::{list_installed_skills, InstalledSkill, ListInstalledOptions};
use skills::types::AgentType;
use std::collections::HashMap;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf, MAIN_SEPARATOR};
use std::sync::{Mutex, MutexGuard};

/// upstream stubs the test-home environment for the whole suite and mocks
/// `detectInstalledAgents` per test. The Rust `ListInstalledOptions` has no
/// detection injection, so tests stub HOME in-process (serialised) and, where
/// upstream mocked a detection result, create the agent's real marker directory.
static ENV_LOCK: Mutex<()> = Mutex::new(());

struct EnvGuard {
    _lock: MutexGuard<'static, ()>,
    saved: Vec<(String, Option<String>)>,
}

impl EnvGuard {
    fn set(vars: &HashMap<String, String>) -> Self {
        let lock = ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let mut saved = Vec::new();
        for (key, value) in vars {
            saved.push((key.clone(), std::env::var(key).ok()));
            std::env::set_var(key, value);
        }
        Self { _lock: lock, saved }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (key, value) in &self.saved {
            match value {
                Some(v) => std::env::set_var(key, v),
                None => std::env::remove_var(key),
            }
        }
    }
}

struct Fixture {
    _env: EnvGuard,
    _home: tempfile::TempDir,
    _project: tempfile::TempDir,
    home: PathBuf,
    project: PathBuf,
}

fn fixture() -> Fixture {
    let home = tempfile::tempdir().expect("temp home");
    let env = EnvGuard::set(&create_test_home_environment(home.path()));
    let project = tempfile::tempdir().expect("temp project");
    Fixture {
        home: home.path().to_path_buf(),
        project: project.path().to_path_buf(),
        _env: env,
        _home: home,
        _project: project,
    }
}

fn list(fx: &Fixture, global: bool, agent_filter: Vec<AgentType>) -> Vec<InstalledSkill> {
    list_installed_skills(&ListInstalledOptions {
        global,
        cwd: Some(fx.project.clone()),
        agent_filter,
    })
}

fn create_skill_dir(base: &Path, dir_name: &str, name: &str, description: &str) -> PathBuf {
    let skill_dir = base
        .join(format!(".agents{MAIN_SEPARATOR}skills"))
        .join(dir_name);
    fs::create_dir_all(&skill_dir).expect("mkdir skill dir");
    fs::write(
        skill_dir.join("SKILL.md"),
        format!(
            "---\nname: {name}\ndescription: {description}\n---\n\n# {name}\n\n{description}\n"
        ),
    )
    .expect("write SKILL.md");
    skill_dir
}

fn sorted_names(skills: &[InstalledSkill]) -> Vec<&str> {
    let mut names: Vec<&str> = skills.iter().map(|s| s.name.as_str()).collect();
    names.sort();
    names
}

#[test]
fn should_return_empty_array_for_empty_directory() {
    let fx = fixture();
    let skills = list(&fx, false, vec![]);
    assert_eq!(skills, Vec::<InstalledSkill>::new());
}

#[test]
fn should_find_single_skill_in_project_directory() {
    let fx = fixture();
    create_skill_dir(&fx.project, "test-skill", "test-skill", "A test skill");

    let skills = list(&fx, false, vec![]);

    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].name, "test-skill");
    assert_eq!(skills[0].description, "A test skill");
    assert_eq!(skills[0].scope, "project");
}

#[test]
fn should_find_multiple_skills() {
    let fx = fixture();
    create_skill_dir(&fx.project, "skill-1", "skill-1", "First skill");
    create_skill_dir(&fx.project, "skill-2", "skill-2", "Second skill");

    let skills = list(&fx, false, vec![]);

    assert_eq!(skills.len(), 2);
    assert_eq!(sorted_names(&skills), vec!["skill-1", "skill-2"]);
}

#[test]
fn should_ignore_directories_without_skill_md() {
    let fx = fixture();
    create_skill_dir(&fx.project, "valid-skill", "valid-skill", "Valid skill");
    let invalid = fx.project.join(format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}invalid-skill"
    ));
    fs::create_dir_all(&invalid).expect("mkdir invalid dir");
    fs::write(invalid.join("other-file.txt"), "content").expect("write other file");

    let skills = list(&fx, false, vec![]);

    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].name, "valid-skill");
}

#[test]
fn should_handle_invalid_skill_md_gracefully() {
    let fx = fixture();
    create_skill_dir(&fx.project, "valid-skill", "valid-skill", "Valid skill");
    let invalid = fx.project.join(format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}invalid-skill"
    ));
    fs::create_dir_all(&invalid).expect("mkdir invalid dir");
    fs::write(invalid.join("SKILL.md"), "# Invalid\nNo frontmatter")
        .expect("write invalid SKILL.md");

    let skills = list(&fx, false, vec![]);

    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].name, "valid-skill");
}

#[test]
fn should_filter_by_scope_project_only() {
    let fx = fixture();
    create_skill_dir(
        &fx.project,
        "project-skill",
        "project-skill",
        "Project skill",
    );

    let skills = list(&fx, false, vec![]);

    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].scope, "project");
}

#[test]
fn should_handle_global_scope_option() {
    let fx = fixture();

    let skills = list(&fx, true, vec![]);

    assert_eq!(skills, Vec::<InstalledSkill>::new());
}

#[test]
fn attributes_global_canonical_skills_to_universal_agents_with_native_global_dirs() {
    let fx = fixture();
    // upstream mocks detectInstalledAgents -> ['opencode']; create the real marker.
    fs::create_dir_all(fx.home.join(format!(".config{MAIN_SEPARATOR}opencode")))
        .expect("mkdir opencode marker");
    let skill_dir = fx.home.join(format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}opencode-global-attribution-test"
    ));
    fs::create_dir_all(&skill_dir).expect("mkdir skill dir");
    fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: opencode-global-attribution-test\ndescription: Test OpenCode global attribution\n---\n\n# opencode-global-attribution-test\n",
    )
    .expect("write SKILL.md");

    let skills = list_installed_skills(&ListInstalledOptions {
        global: true,
        cwd: None,
        agent_filter: vec![AgentType::Opencode],
    });

    let skill = skills
        .iter()
        .find(|s| s.name == "opencode-global-attribution-test")
        .expect("opencode skill is listed");
    assert!(skill.agents.contains(&AgentType::Opencode));
}

#[test]
fn should_apply_agent_filter() {
    let fx = fixture();
    create_skill_dir(&fx.project, "test-skill", "test-skill", "Test skill");

    let skills = list(&fx, false, vec![AgentType::Cursor]);

    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].name, "test-skill");
}

fn write_named_skill(dir: &Path, name: &str) {
    fs::create_dir_all(dir).expect("mkdir skill dir");
    fs::write(
        dir.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: Agent filter regression\n---\n"),
    )
    .expect("write SKILL.md");
}

fn respects_agent_filters_for_undetected_agent_directories(global: bool) {
    let fx = fixture();
    // claude-code: .claude/skills project and global; augment: .augment/skills both.
    let (claude_base, augment_base) = if global {
        (fx.home.clone(), fx.home.clone())
    } else {
        (fx.project.clone(), fx.project.clone())
    };
    write_named_skill(
        &claude_base.join(format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}claude-code-filter-test"
        )),
        "claude-code-filter-test",
    );
    write_named_skill(
        &augment_base.join(format!(
            ".augment{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}augment-filter-test"
        )),
        "augment-filter-test",
    );
    // codex is universal: .agents/skills in both scopes.
    let codex_base = if global {
        fx.home.clone()
    } else {
        fx.project.clone()
    };
    write_named_skill(
        &codex_base.join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}codex-filter-test"
        )),
        "codex-filter-test",
    );

    let filtered = list(&fx, global, vec![AgentType::ClaudeCode]);
    assert_eq!(
        filtered.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        vec!["claude-code-filter-test"]
    );
    assert_eq!(filtered[0].agents, vec![AgentType::ClaudeCode]);

    // Antigravity reads .agents/skills in projects but uses its own directory globally.
    let shared = list(&fx, global, vec![AgentType::Antigravity]);
    assert_eq!(
        shared.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        if global {
            Vec::<&str>::new()
        } else {
            vec!["codex-filter-test"]
        }
    );

    let all = list(&fx, global, vec![]);
    assert_eq!(
        sorted_names(&all),
        vec![
            "augment-filter-test",
            "claude-code-filter-test",
            "codex-filter-test"
        ]
    );
}

#[test]
fn respects_agent_filters_for_undetected_agent_directories_project() {
    respects_agent_filters_for_undetected_agent_directories(false);
}

#[test]
fn respects_agent_filters_for_undetected_agent_directories_global() {
    respects_agent_filters_for_undetected_agent_directories(true);
}

#[test]
fn should_only_attribute_skills_to_installed_agents() {
    let fx = fixture();
    // upstream mocks detectInstalledAgents -> ['amp']; create the real marker.
    fs::create_dir_all(fx.home.join(format!(".config{MAIN_SEPARATOR}amp")))
        .expect("mkdir amp marker");
    create_skill_dir(&fx.project, "test-skill", "test-skill", "Test skill");

    let skills = list(&fx, false, vec![]);

    assert_eq!(skills.len(), 1);
    assert!(skills[0].agents.contains(&AgentType::Amp));
    assert!(!skills[0].agents.contains(&AgentType::KimiCodeCli));
}

#[cfg(unix)]
#[test]
fn should_find_skill_when_the_skill_directory_is_a_symlink() {
    let fx = fixture();
    let real_skill_dir = fx
        .project
        .join(format!("shared{MAIN_SEPARATOR}linked-skill"));
    fs::create_dir_all(&real_skill_dir).expect("mkdir real skill dir");
    fs::write(
        real_skill_dir.join("SKILL.md"),
        "---\nname: linked-skill\ndescription: Skill reached through a directory symlink\n---\n\n# linked-skill\n",
    )
    .expect("write SKILL.md");
    let agent_skills = fx.project.join(format!(".agents{MAIN_SEPARATOR}skills"));
    fs::create_dir_all(&agent_skills).expect("mkdir agent skills");
    symlink(&real_skill_dir, agent_skills.join("linked-skill")).expect("symlink skill dir");

    let skills = list(&fx, false, vec![]);

    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].name, "linked-skill");
}

#[cfg(unix)]
#[test]
fn should_ignore_dangling_symlinks_without_a_reachable_skill_md() {
    let fx = fixture();
    let agent_skills = fx.project.join(format!(".agents{MAIN_SEPARATOR}skills"));
    fs::create_dir_all(&agent_skills).expect("mkdir agent skills");
    symlink(
        fx.project.join("does-not-exist"),
        agent_skills.join("broken"),
    )
    .expect("symlink broken");

    let skills = list(&fx, false, vec![]);

    assert_eq!(skills, Vec::<InstalledSkill>::new());
}

#[cfg(unix)]
#[test]
fn should_ignore_symlinks_that_point_to_a_regular_file() {
    let fx = fixture();
    let file_path = fx.project.join("not-a-skill.md");
    fs::write(&file_path, "# not a skill").expect("write file");
    let agent_skills = fx.project.join(format!(".agents{MAIN_SEPARATOR}skills"));
    fs::create_dir_all(&agent_skills).expect("mkdir agent skills");
    symlink(&file_path, agent_skills.join("file-link")).expect("symlink file");

    let skills = list(&fx, false, vec![]);

    assert_eq!(skills, Vec::<InstalledSkill>::new());
}

#[cfg(unix)]
#[test]
fn does_not_repeatedly_parse_the_same_real_skill_md_reached_through_multiple_agent_links() {
    let fx = fixture();
    let skill_name = "linked-canonical-skill";
    let canonical_dir = create_skill_dir(
        &fx.project,
        skill_name,
        skill_name,
        "Skill shared through multiple agent links",
    );
    let claude_skills = fx.project.join(format!(".claude{MAIN_SEPARATOR}skills"));
    let windsurf_skills = fx.project.join(format!(".windsurf{MAIN_SEPARATOR}skills"));
    fs::create_dir_all(&claude_skills).expect("mkdir claude skills");
    fs::create_dir_all(&windsurf_skills).expect("mkdir windsurf skills");
    symlink(&canonical_dir, claude_skills.join(skill_name)).expect("symlink claude skill");
    symlink(&canonical_dir, windsurf_skills.join(skill_name)).expect("symlink windsurf skill");

    let skills = list(&fx, false, vec![]);

    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].name, skill_name);
    assert!(skills[0].agents.contains(&AgentType::ClaudeCode));
    assert!(skills[0].agents.contains(&AgentType::Windsurf));
}

#[cfg(unix)]
#[test]
fn deduplicates_scans_when_agent_skill_directories_link_to_the_same_physical_directory() {
    let fx = fixture();
    create_skill_dir(
        &fx.project,
        "shared-dir-skill",
        "shared-dir-skill",
        "Skill inside shared physical directory",
    );
    let canonical_skills = fx.project.join(format!(".agents{MAIN_SEPARATOR}skills"));
    fs::create_dir_all(fx.project.join(".claude")).expect("mkdir .claude");
    fs::create_dir_all(fx.project.join(".windsurf")).expect("mkdir .windsurf");
    symlink(
        &canonical_skills,
        fx.project.join(format!(".claude{MAIN_SEPARATOR}skills")),
    )
    .expect("symlink claude skills");
    symlink(
        &canonical_skills,
        fx.project.join(format!(".windsurf{MAIN_SEPARATOR}skills")),
    )
    .expect("symlink windsurf skills");

    let skills = list(&fx, false, vec![]);

    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].name, "shared-dir-skill");
    assert!(skills[0].agents.contains(&AgentType::ClaudeCode));
    assert!(skills[0].agents.contains(&AgentType::Windsurf));
}

#[test]
fn indexes_copied_agent_directories_once_and_ignores_non_skill_entries_without_warnings() {
    let fx = fixture();
    create_skill_dir(
        &fx.project,
        "canonical-only-a",
        "canonical-only-a",
        "Canonical skill A",
    );
    create_skill_dir(
        &fx.project,
        "canonical-only-b",
        "canonical-only-b",
        "Canonical skill B",
    );
    create_skill_dir(
        &fx.project,
        "case-check",
        "case-check",
        "Lowercase canonical skill",
    );

    let claude_skills = fx.project.join(format!(".claude{MAIN_SEPARATOR}skills"));
    let copied = claude_skills.join("custom-dir-name");
    fs::create_dir_all(&copied).expect("mkdir copied skill dir");
    fs::write(
        copied.join("SKILL.md"),
        "---\nname: canonical-only-a\ndescription: Copied under custom dir\n---\n",
    )
    .expect("write copied SKILL.md");

    fs::create_dir_all(claude_skills.join("empty-category")).expect("mkdir empty category");

    let different_case = claude_skills.join("Case-Check");
    fs::create_dir_all(&different_case).expect("mkdir different case dir");
    fs::write(
        different_case.join("SKILL.md"),
        "---\nname: unrelated-other-skill\ndescription: Different skill\n---\n",
    )
    .expect("write different case SKILL.md");

    #[cfg(unix)]
    symlink(
        fx.project.join("missing-target"),
        claude_skills.join("broken-link"),
    )
    .expect("symlink broken");

    let skills = list(&fx, false, vec![]);

    let agents_of = |name: &str| {
        skills
            .iter()
            .find(|s| s.name == name)
            .unwrap_or_else(|| panic!("{name} is listed"))
            .agents
            .clone()
    };
    assert_eq!(agents_of("canonical-only-a"), vec![AgentType::ClaudeCode]);
    assert_eq!(agents_of("canonical-only-b"), Vec::<AgentType>::new());
    assert_eq!(agents_of("case-check"), Vec::<AgentType>::new());
}

#[test]
fn should_find_skills_in_agent_specific_directories() {
    let fx = fixture();
    // upstream mocks detectInstalledAgents -> ['cursor']; create the real marker.
    fs::create_dir_all(fx.home.join(".cursor")).expect("mkdir cursor marker");
    let cursor_skill = fx.project.join(format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}cursor-skill"
    ));
    fs::create_dir_all(&cursor_skill).expect("mkdir cursor skill");
    fs::write(
        cursor_skill.join("SKILL.md"),
        "---\nname: cursor-skill\ndescription: A skill in cursor directory\n---\n\n# cursor-skill\n",
    )
    .expect("write SKILL.md");

    let skills = list(&fx, false, vec![]);

    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].name, "cursor-skill");
    assert!(skills[0].agents.contains(&AgentType::Cursor));
}
