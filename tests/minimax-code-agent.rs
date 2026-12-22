use skills::agents::definitions::{get_agent, is_minimax_code_installed};
use skills::skills::discovery::{discover_skills, DiscoverSkillsOptions};
use skills::sources::blob::{find_skill_md_paths, RepoTree, TreeEntry};
use skills::types::AgentType;
use std::path::{Path, MAIN_SEPARATOR};

#[test]
fn uses_documented_project_and_global_directories() {
    let agent = get_agent(AgentType::MinimaxCode).unwrap();
    assert_eq!(agent.name, "minimax-code");
    assert_eq!(agent.display_name, "MiniMax Code");
    assert_eq!(
        Path::new(&agent.skills_dir),
        Path::new(&format!(".minimax{MAIN_SEPARATOR}skills"))
    );
    let home = std::path::PathBuf::from(std::env::var_os("HOME").expect("HOME set by test runner"));
    assert_eq!(
        agent.global_skills_dir.as_deref().map(Path::new),
        Some(home.join(".minimax").join("skills")).as_deref()
    );
}

#[test]
fn detects_minimax_code_from_home_directory() {
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(home.path().join(".minimax")).unwrap();
    assert!(is_minimax_code_installed(Some(home.path())));
}

#[test]
fn detects_minimax_code_from_macos_app_bundle() {
    // upstream arrangement: bundle path `/Applications/MiniMax Code.app` is the
    // only signal. The Rust stub has no pathExists predicate, so the bundle
    // is created for real under the temp home (Applications/MiniMax Code.app)
    // with no .minimax marker present.
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(home.path().join("Applications").join("MiniMax Code.app")).unwrap();
    assert!(!home.path().join(".minimax").exists());
    assert!(is_minimax_code_installed(Some(home.path())));
}

#[test]
fn returns_false_when_no_known_path_exists() {
    let home = tempfile::tempdir().unwrap();
    assert!(!is_minimax_code_installed(Some(home.path())));
}

#[test]
fn discovers_minimax_and_standard_project_skills() {
    let project = tempfile::tempdir().unwrap();
    for (dir, name, description) in [
        (
            format!(".minimax{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}minimax-skill"),
            "minimax-skill",
            "minimax-skill test skill",
        ),
        (
            format!("skills{MAIN_SEPARATOR}standard-skill"),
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
    assert_eq!(names, vec!["minimax-skill", "standard-skill"]);
}

#[test]
fn discovers_minimax_skill_from_github_tree() {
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
                    path: ".minimax/skills/minimax-skill/SKILL.md".into(),
                    ty: "blob".into(),
                    sha: "minimax-sha".into(),
                    ..TreeEntry::default()
                },
            ],
        },
        None,
        &[],
    );
    assert!(paths.contains(&".minimax/skills/minimax-skill/SKILL.md".to_string()));
}
