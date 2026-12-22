use skills::agents::installer::{
    install_blob_skill_for_agent, install_skill_for_agent, install_well_known_skill_for_agent,
    should_skip_project_agent_dir, InstallOptions,
};
use skills::commands::add::pipeline::{
    collect_installed, install_to_targets, InstallPlacement, ResolvedSkills,
};
use skills::commands::add::targets::InstallTarget;
use skills::sources::blob::{BlobSkill, SkillSnapshotFile};
use skills::sources::wellknown::{WellKnownFileContent, WellKnownSkill, WellKnownSkillEntry};
use skills::types::{AgentType, InstallMode, Skill};
use std::collections::HashMap;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf, MAIN_SEPARATOR};

fn make_skill_source(root: &Path, name: &str) -> PathBuf {
    let dir = root.join("source-skill");
    fs::create_dir_all(&dir).expect("mkdir skill source");
    fs::write(
        dir.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: test\n---\n"),
    )
    .expect("write SKILL.md");
    dir
}

fn skill(name: &str, dir: &Path) -> Skill {
    Skill {
        name: name.into(),
        description: "test".into(),
        path: dir.to_string_lossy().into_owned(),
        ..Skill::default()
    }
}

fn opts(project: &Path, create_missing: bool) -> InstallOptions {
    InstallOptions {
        global: false,
        cwd: Some(project.to_path_buf()),
        mode: Some(InstallMode::Copy),
        create_missing_agent_root: create_missing,
        ..InstallOptions::default()
    }
}

#[test]
fn preserves_dotfiles_while_keeping_explicit_exclusions() {
    let root = tempfile::tempdir().expect("temp root");
    let project = root.path().join("project");
    fs::create_dir_all(&project).expect("mkdir project");
    let skill_name = "copy-dotfile-skill";
    let skill_dir = make_skill_source(root.path(), skill_name);
    fs::write(skill_dir.join(".prettierrc"), "{ \"singleQuote\": true }\n").expect("write dotfile");
    fs::write(skill_dir.join("metadata.json"), "{\"private\":true}\n").expect("write metadata");
    fs::create_dir_all(skill_dir.join(".git")).expect("mkdir .git");
    fs::write(
        skill_dir.join(format!(".git{MAIN_SEPARATOR}config")),
        "[core]\n",
    )
    .expect("write git config");

    let result = install_skill_for_agent(
        &skill(skill_name, &skill_dir),
        AgentType::Codex,
        &opts(&project, false),
    )
    .expect("install succeeds");

    let installed = project
        .join(format!(".agents{MAIN_SEPARATOR}skills"))
        .join(skill_name);
    assert_eq!(result, installed);
    assert_eq!(
        fs::read_to_string(installed.join(".prettierrc")).expect("read dotfile"),
        "{ \"singleQuote\": true }\n"
    );
    assert!(fs::symlink_metadata(installed.join("metadata.json")).is_err());
    assert!(fs::symlink_metadata(installed.join(".git")).is_err());
}

#[cfg(unix)]
#[test]
fn preserves_executable_mode_bits_when_copying_files() {
    let root = tempfile::tempdir().expect("temp root");
    let project = root.path().join("project");
    fs::create_dir_all(&project).expect("mkdir project");
    let skill_name = "copy-executable-skill";
    let skill_dir = make_skill_source(root.path(), skill_name);
    let script = skill_dir.join(format!("scripts{MAIN_SEPARATOR}hello.sh"));
    fs::create_dir_all(skill_dir.join("scripts")).expect("mkdir scripts");
    fs::write(&script, "#!/bin/sh\necho hello\n").expect("write script");
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).expect("chmod script");

    install_skill_for_agent(
        &skill(skill_name, &skill_dir),
        AgentType::Codex,
        &opts(&project, false),
    )
    .expect("install succeeds");

    let installed_script = project
        .join(format!(".agents{MAIN_SEPARATOR}skills"))
        .join(skill_name)
        .join(format!("scripts{MAIN_SEPARATOR}hello.sh"));
    let source_mode = fs::metadata(&script)
        .expect("stat source")
        .permissions()
        .mode()
        & 0o777;
    let installed_mode = fs::metadata(&installed_script)
        .expect("stat installed")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(installed_mode, source_mode);
}

#[test]
fn skips_a_project_agent_whose_directory_is_missing() {
    let root = tempfile::tempdir().expect("temp root");
    let project = root.path().join("project");
    fs::create_dir_all(&project).expect("mkdir project");
    let skill_dir = make_skill_source(root.path(), "copy-skip-skill");

    let result = install_skill_for_agent(
        &skill("copy-skip-skill", &skill_dir),
        AgentType::KiroCli,
        &opts(&project, false),
    )
    .expect("install succeeds");

    assert_eq!(
        result,
        project.join(format!(
            ".kiro{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}copy-skip-skill"
        ))
    );
    assert!(should_skip_project_agent_dir(
        AgentType::KiroCli,
        false,
        &project,
        false
    ));
    assert!(fs::symlink_metadata(project.join(".kiro")).is_err());
}

#[test]
fn copies_into_a_project_agent_directory_that_already_exists() {
    let root = tempfile::tempdir().expect("temp root");
    let project = root.path().join("project");
    fs::create_dir_all(project.join(".kiro")).expect("mkdir .kiro");
    let skill_dir = make_skill_source(root.path(), "copy-existing-skill");

    let result = install_skill_for_agent(
        &skill("copy-existing-skill", &skill_dir),
        AgentType::KiroCli,
        &opts(&project, false),
    )
    .expect("install succeeds");

    assert_eq!(
        result,
        project.join(format!(
            ".kiro{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}copy-existing-skill"
        ))
    );
    assert!(!should_skip_project_agent_dir(
        AgentType::KiroCli,
        false,
        &project,
        false
    ));
    let content = fs::read_to_string(project.join(format!(
        ".kiro{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}copy-existing-skill{MAIN_SEPARATOR}SKILL.md"
    )))
    .expect("read installed SKILL.md");
    assert!(content.contains("name: copy-existing-skill"));
}

#[test]
fn creates_the_directory_for_an_explicitly_selected_agent() {
    let root = tempfile::tempdir().expect("temp root");
    let project = root.path().join("project");
    fs::create_dir_all(&project).expect("mkdir project");
    let skill_dir = make_skill_source(root.path(), "copy-explicit-skill");

    let result = install_skill_for_agent(
        &skill("copy-explicit-skill", &skill_dir),
        AgentType::KiroCli,
        &opts(&project, true),
    )
    .expect("install succeeds");

    assert_eq!(
        result,
        project.join(format!(
            ".kiro{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}copy-explicit-skill"
        ))
    );
    assert!(!should_skip_project_agent_dir(
        AgentType::KiroCli,
        false,
        &project,
        true
    ));
    let content = fs::read_to_string(project.join(format!(
        ".kiro{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}copy-explicit-skill{MAIN_SEPARATOR}SKILL.md"
    )))
    .expect("read installed SKILL.md");
    assert!(content.contains("name: copy-explicit-skill"));
}

#[test]
fn skips_a_missing_project_agent_directory_for_blob_installs_too() {
    let root = tempfile::tempdir().expect("temp root");
    let project = root.path().join("project");
    fs::create_dir_all(&project).expect("mkdir project");

    let blob = BlobSkill {
        files: vec![SkillSnapshotFile {
            path: "SKILL.md".into(),
            contents: "---\nname: copy-blob-skill\ndescription: test\n---\n".into(),
        }],
        ..BlobSkill::default()
    };
    let result = install_blob_skill_for_agent(&blob, AgentType::KiroCli, &opts(&project, false))
        .expect("install succeeds");

    assert_eq!(
        result,
        project.join(format!(
            ".kiro{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}copy-blob-skill"
        ))
    );
    assert!(should_skip_project_agent_dir(
        AgentType::KiroCli,
        false,
        &project,
        false
    ));
    assert!(fs::symlink_metadata(project.join(".kiro")).is_err());
}

#[test]
fn skips_a_missing_project_agent_directory_for_well_known_installs_and_hashes_a_written_copy() {
    let root = tempfile::tempdir().expect("temp root");
    let project = root.path().join("project");
    fs::create_dir_all(&project).expect("mkdir project");

    let content = "---\nname: copy-well-known-skill\ndescription: test\n---\n";
    let mut files = HashMap::new();
    files.insert(
        "SKILL.md".to_string(),
        WellKnownFileContent {
            content: content.into(),
            executable: false,
        },
    );
    let well_known = WellKnownSkill {
        files,
        index_entry: WellKnownSkillEntry {
            name: "copy-well-known-skill".into(),
            description: "test".into(),
            ..WellKnownSkillEntry::default()
        },
        name: "copy-well-known-skill".into(),
        ..WellKnownSkill::default()
    };

    install_well_known_skill_for_agent(&well_known, AgentType::KiroCli, &opts(&project, false))
        .expect("install succeeds");
    assert!(should_skip_project_agent_dir(
        AgentType::KiroCli,
        false,
        &project,
        false
    ));
    assert!(fs::symlink_metadata(project.join(".kiro")).is_err());

    let skill = Skill {
        name: well_known.name.clone(),
        description: "test".into(),
        path: String::new(),
        raw_content: Some(content.into()),
        ..Skill::default()
    };
    let results = install_to_targets(
        &ResolvedSkills::default(),
        std::slice::from_ref(&skill),
        &InstallPlacement {
            global: false,
            cwd: Some(project.clone()),
            targets: vec![
                InstallTarget {
                    agent: AgentType::KiroCli,
                    subagent: None,
                },
                InstallTarget {
                    agent: AgentType::Amp,
                    subagent: None,
                },
            ],
            mode: InstallMode::Copy,
        },
    )
    .expect("install to targets succeeds");

    assert_eq!(results.len(), 2);
    assert_eq!(results[0].agent, AgentType::KiroCli);
    assert!(results[0].skipped);
    assert_eq!(
        results[0].skip_reason.as_deref(),
        Some("missing-agent-project-directory")
    );
    assert_eq!(results[1].agent, AgentType::Amp);
    assert!(!results[1].skipped);
    assert_eq!(results[1].skip_reason, None);

    let installed = collect_installed(std::slice::from_ref(&skill), &results);
    assert_eq!(installed.len(), 1);
    assert_eq!(installed[0].hash.len(), 64);
    assert!(installed[0]
        .hash
        .chars()
        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
}
