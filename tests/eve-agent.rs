use skills::agents::definitions::{
    detect_installed_agents, get_eve_subagent_skills_dir, get_eve_subagents,
};
use skills::agents::installer::{
    get_agent_base_dir, get_canonical_path, install_blob_skill_for_agent, install_skill_for_agent,
    is_skill_installed, list_installed_skills, InstallOptions, ListInstalledOptions,
};
use skills::sources::blob::{BlobSkill, SkillSnapshotFile};
use skills::types::{AgentType, InstallMode, Skill};
use std::path::{Path, PathBuf, MAIN_SEPARATOR};

fn make_eve_project() -> tempfile::TempDir {
    let project = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(project.path().join("agent")).unwrap();
    std::fs::write(
        project.path().join("package.json"),
        r#"{"dependencies":{"eve":"^0.11.5"}}"#,
    )
    .unwrap();
    project
}

fn add_subagent(project: &Path, name: &str) {
    std::fs::create_dir_all(
        project
            .join(format!("agent{MAIN_SEPARATOR}subagents"))
            .join(name),
    )
    .unwrap();
}

fn make_source_skill(root: &Path, name: &str) -> PathBuf {
    let path = root.join(name);
    std::fs::create_dir_all(&path).unwrap();
    // upstream generic helper writes `${name} skill`, but its disk-skill case
    // inlines a fixture with `description: Test skill`.
    let description = match name {
        "test-skill" => "Test skill".to_string(),
        _ => format!("{name} skill"),
    };
    std::fs::write(
        path.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: {description}\n---\n# {name}\n"),
    )
    .unwrap();
    path
}

#[test]
fn detects_eve_project_from_agent_directory_and_dependency() {
    let project = make_eve_project();
    assert!(detect_installed_agents(Some(project.path()))
        .unwrap()
        .contains(&AgentType::Eve));
}

#[test]
fn installs_disk_skill_to_agent_skills_without_losing_frontmatter() {
    let project = make_eve_project();
    let source_root = tempfile::tempdir().unwrap();
    let source = make_source_skill(source_root.path(), "test-skill");
    let skill = Skill {
        name: "test-skill".into(),
        description: "Test skill".into(),
        path: source.to_string_lossy().into_owned(),
        ..Skill::default()
    };
    let options = InstallOptions {
        cwd: Some(project.path().into()),
        mode: Some(InstallMode::Symlink),
        ..InstallOptions::default()
    };
    let installed = install_skill_for_agent(&skill, AgentType::Eve, &options).unwrap();
    assert_eq!(
        installed,
        project.path().join(format!(
            "agent{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}test-skill"
        ))
    );
    // upstream: result.canonicalPath == join(projectDir, 'agent/skills/test-skill')
    let canonical = get_canonical_path("test-skill", &options);
    assert_eq!(canonical, installed);
    assert_eq!(
        canonical,
        project.path().join(format!(
            "agent{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}test-skill"
        ))
    );
    let content = std::fs::read_to_string(installed.join("SKILL.md")).unwrap();
    assert!(content.contains("description: Test skill"));
    assert!(content.contains("name: test-skill"));
}

#[test]
fn installs_blob_skill_without_losing_frontmatter() {
    let project = make_eve_project();
    let skill = BlobSkill {
        files: vec![SkillSnapshotFile {
            path: "SKILL.md".into(),
            contents: "---\nname: blob-skill\ndescription: Blob skill\n---\n# Blob\n".into(),
        }],
        ..BlobSkill::default()
    };
    let options = InstallOptions {
        cwd: Some(project.path().into()),
        mode: Some(InstallMode::Copy),
        ..InstallOptions::default()
    };
    let installed = install_blob_skill_for_agent(&skill, AgentType::Eve, &options).unwrap();
    assert_eq!(
        installed,
        project.path().join(format!(
            "agent{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}blob-skill"
        ))
    );
    let content = std::fs::read_to_string(installed.join("SKILL.md")).unwrap();
    assert!(content.contains("description: Blob skill"));
    assert!(content.contains("name: blob-skill"));
}

#[test]
fn discovers_sorted_subagent_directories() {
    let project = make_eve_project();
    add_subagent(project.path(), "writer");
    add_subagent(project.path(), "research");
    std::fs::write(
        project.path().join(format!(
            "agent{MAIN_SEPARATOR}subagents{MAIN_SEPARATOR}notes.txt"
        )),
        "x",
    )
    .unwrap();
    assert_eq!(
        get_eve_subagents(Some(project.path())),
        vec!["research", "writer"]
    );
}

#[test]
fn returns_empty_when_subagent_directory_is_absent() {
    let project = make_eve_project();
    assert!(get_eve_subagents(Some(project.path())).is_empty());
}

#[test]
fn resolves_subagent_base_directory_or_root() {
    let project = tempfile::tempdir().unwrap();
    let cwd = project.path();
    assert_eq!(
        get_agent_base_dir(AgentType::Eve, false, Some(cwd), Some("research")),
        cwd.join(format!(
            "agent{MAIN_SEPARATOR}subagents{MAIN_SEPARATOR}research{MAIN_SEPARATOR}skills"
        ))
    );
    assert_eq!(
        get_agent_base_dir(AgentType::Eve, false, Some(cwd), None),
        cwd.join(format!("agent{MAIN_SEPARATOR}skills"))
    );
}

#[test]
fn sanitizes_subagent_name_to_prevent_path_traversal() {
    let project = tempfile::tempdir().unwrap();
    let resolved = get_eve_subagent_skills_dir(
        &format!("..{MAIN_SEPARATOR}..{MAIN_SEPARATOR}etc"),
        Some(project.path()),
    );
    assert!(resolved.starts_with(
        project
            .path()
            .join(format!("agent{MAIN_SEPARATOR}subagents"))
    ));
    assert!(!resolved.to_string_lossy().contains(".."));
}

#[test]
fn installs_disk_skill_into_subagent_skills_directory() {
    let project = make_eve_project();
    add_subagent(project.path(), "research");
    let source_root = tempfile::tempdir().unwrap();
    let source = make_source_skill(source_root.path(), "subagent-skill");
    let skill = Skill {
        name: "subagent-skill".into(),
        description: "subagent-skill skill".into(),
        path: source.to_string_lossy().into_owned(),
        ..Skill::default()
    };
    let options = InstallOptions {
        cwd: Some(project.path().into()),
        subagent: Some("research".into()),
        mode: Some(InstallMode::Copy),
        ..InstallOptions::default()
    };
    let installed = install_skill_for_agent(&skill, AgentType::Eve, &options).unwrap();
    assert_eq!(
        installed,
        project
            .path()
            .join(format!("agent{MAIN_SEPARATOR}subagents{MAIN_SEPARATOR}research{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}subagent-skill"))
    );
    assert!(std::fs::read_to_string(installed.join("SKILL.md"))
        .unwrap()
        .contains("description: subagent-skill skill"));
    assert!(!project
        .path()
        .join(format!(
            "agent{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}subagent-skill"
        ))
        .exists());
}

#[test]
fn installs_blob_skill_into_subagent_skills_directory() {
    let project = make_eve_project();
    add_subagent(project.path(), "research");
    let skill = BlobSkill {
        files: vec![SkillSnapshotFile {
            path: "SKILL.md".into(),
            contents: "---\nname: blob-subagent\ndescription: Blob subagent\n---\n# Blob\n".into(),
        }],
        ..BlobSkill::default()
    };
    let options = InstallOptions {
        cwd: Some(project.path().into()),
        subagent: Some("research".into()),
        mode: Some(InstallMode::Copy),
        ..InstallOptions::default()
    };
    assert_eq!(
        install_blob_skill_for_agent(&skill, AgentType::Eve, &options).unwrap(),
        project
            .path()
            .join(format!("agent{MAIN_SEPARATOR}subagents{MAIN_SEPARATOR}research{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}blob-subagent"))
    );
}

#[test]
fn checks_install_state_per_subagent() {
    let project = make_eve_project();
    add_subagent(project.path(), "research");
    let source_root = tempfile::tempdir().unwrap();
    let source = make_source_skill(source_root.path(), "present");
    let skill = Skill {
        name: "present".into(),
        description: "present skill".into(),
        path: source.to_string_lossy().into_owned(),
        ..Skill::default()
    };
    let options = InstallOptions {
        cwd: Some(project.path().into()),
        subagent: Some("research".into()),
        mode: Some(InstallMode::Copy),
        ..InstallOptions::default()
    };
    install_skill_for_agent(&skill, AgentType::Eve, &options).unwrap();
    assert!(is_skill_installed("present", AgentType::Eve, &options));
    assert!(!is_skill_installed(
        "present",
        AgentType::Eve,
        &InstallOptions {
            cwd: Some(project.path().into()),
            ..InstallOptions::default()
        }
    ));
}

#[test]
fn lists_skills_in_subagent_directories() {
    let project = make_eve_project();
    add_subagent(project.path(), "research");
    let skill_dir =
        get_eve_subagent_skills_dir("research", Some(project.path())).join("listed-skill");
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: listed-skill\ndescription: Listed skill\n---\n# Listed\n",
    )
    .unwrap();
    let listed = list_installed_skills(&ListInstalledOptions {
        cwd: Some(project.path().into()),
        ..ListInstalledOptions::default()
    });
    assert!(listed.iter().any(|skill| skill.name == "listed-skill"));
}

#[test]
fn keeps_name_and_metadata_in_universal_eve_copy() {
    let project = make_eve_project();
    let source_root = tempfile::tempdir().unwrap();
    let source = make_source_skill(source_root.path(), "full-skill");
    let skill = Skill {
        name: "full-skill".into(),
        description: "full-skill skill".into(),
        path: source.to_string_lossy().into_owned(),
        ..Skill::default()
    };
    let options = InstallOptions {
        cwd: Some(project.path().into()),
        mode: Some(InstallMode::Copy),
        ..InstallOptions::default()
    };
    let installed = install_skill_for_agent(&skill, AgentType::Eve, &options).unwrap();
    let content = std::fs::read_to_string(installed.join("SKILL.md")).unwrap();
    assert!(content.contains("name: full-skill"));
    assert!(content.contains("description:"));
    assert!(list_installed_skills(&ListInstalledOptions {
        cwd: Some(project.path().into()),
        ..ListInstalledOptions::default()
    })
    .iter()
    .any(|item| item.name == "full-skill"));
}
