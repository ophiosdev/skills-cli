use skills::agents::installer::{
    install_blob_skill_for_agent, install_skill_for_agent, install_well_known_skill_for_agent,
    paths_overlap, should_skip_project_agent_dir, InstallOptions,
};
use skills::sources::blob::{BlobSkill, SkillSnapshotFile};
use skills::sources::wellknown::{WellKnownFileContent, WellKnownSkill, WellKnownSkillEntry};
use skills::types::{AgentType, InstallMode, Skill};
use std::collections::HashMap;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf, MAIN_SEPARATOR};
use std::sync::{Mutex, MutexGuard};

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
        mode: Some(InstallMode::Symlink),
        create_missing_agent_root: create_missing,
        ..InstallOptions::default()
    }
}

fn blob(name: &str) -> BlobSkill {
    BlobSkill {
        files: vec![SkillSnapshotFile {
            path: "SKILL.md".into(),
            contents: format!("---\nname: {name}\ndescription: test\n---\n"),
        }],
        ..BlobSkill::default()
    }
}

/// upstream `vi.stubEnv('ASTRBOT_ROOT', ...)`; serialised so parallel tests in this
/// binary cannot observe (or leak) another test's stub.
static ASTRBOT_ENV_LOCK: Mutex<()> = Mutex::new(());

struct AstrbotEnvGuard {
    _lock: MutexGuard<'static, ()>,
    saved: Option<String>,
}

fn stub_astrbot_root() -> AstrbotEnvGuard {
    let lock = ASTRBOT_ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let saved = std::env::var("ASTRBOT_ROOT").ok();
    std::env::set_var(
        "ASTRBOT_ROOT",
        format!("{MAIN_SEPARATOR}opt{MAIN_SEPARATOR}astrbot"),
    );
    AstrbotEnvGuard { _lock: lock, saved }
}

impl Drop for AstrbotEnvGuard {
    fn drop(&mut self) {
        match &self.saved {
            Some(value) => std::env::set_var("ASTRBOT_ROOT", value),
            None => std::env::remove_var("ASTRBOT_ROOT"),
        }
    }
}

#[test]
fn does_not_create_self_loop_when_canonical_and_agent_paths_match() {
    let root = tempfile::tempdir().expect("temp root");
    let project = root.path().join("project");
    fs::create_dir_all(&project).expect("mkdir project");
    let skill_name = "self-loop-skill";
    let skill_dir = make_skill_source(root.path(), skill_name);

    let result = install_skill_for_agent(
        &skill(skill_name, &skill_dir),
        AgentType::Amp,
        &opts(&project, false),
    )
    .expect("install succeeds");

    let installed = project
        .join(format!(".agents{MAIN_SEPARATOR}skills"))
        .join(skill_name);
    assert_eq!(result, installed);
    let md = fs::symlink_metadata(&installed).expect("lstat installed");
    assert!(!md.file_type().is_symlink());
    assert!(md.is_dir());
    let contents = fs::read_to_string(installed.join("SKILL.md")).expect("read SKILL.md");
    assert!(contents.contains(&format!("name: {skill_name}")));
}

#[test]
fn skips_agent_installs_that_would_overwrite_the_source_directory() {
    let root = tempfile::tempdir().expect("temp root");
    let project = root.path().join("project");
    fs::create_dir_all(&project).expect("mkdir project");
    let skill_name = "source-overlap-skill";
    let skill_dir = project.join("skills").join(skill_name);
    fs::create_dir_all(&skill_dir).expect("mkdir skill");
    fs::write(
        skill_dir.join("SKILL.md"),
        format!("---\nname: {skill_name}\ndescription: test\n---\n"),
    )
    .expect("write SKILL.md");
    fs::write(skill_dir.join("extra.txt"), "preserve me\n").expect("write extra");

    let agent_dir = project.join("skills").join(skill_name);
    assert!(paths_overlap(&skill_dir, &agent_dir));
    let result = install_skill_for_agent(
        &skill(skill_name, &skill_dir),
        AgentType::Openclaw,
        &opts(&project, false),
    )
    .expect("install succeeds");

    assert_eq!(result, agent_dir);
    let md = fs::symlink_metadata(&skill_dir).expect("lstat source");
    assert!(md.is_dir());
    assert!(!md.file_type().is_symlink());
    assert!(fs::read_to_string(skill_dir.join("SKILL.md"))
        .expect("read SKILL.md")
        .contains(&format!("name: {skill_name}")));
    assert_eq!(
        fs::read_to_string(skill_dir.join("extra.txt")).expect("read extra"),
        "preserve me\n"
    );
}

#[cfg(unix)]
#[test]
fn cleans_pre_existing_self_loop_symlink_in_canonical_dir() {
    let root = tempfile::tempdir().expect("temp root");
    let project = root.path().join("project");
    fs::create_dir_all(&project).expect("mkdir project");
    let skill_name = "self-loop-skill";
    let skill_dir = make_skill_source(root.path(), skill_name);
    let canonical = project
        .join(format!(".agents{MAIN_SEPARATOR}skills"))
        .join(skill_name);
    fs::create_dir_all(project.join(format!(".agents{MAIN_SEPARATOR}skills")))
        .expect("mkdir canonical base");
    symlink(skill_name, &canonical).expect("create self-loop");
    assert!(fs::symlink_metadata(&canonical)
        .expect("lstat pre")
        .file_type()
        .is_symlink());

    install_skill_for_agent(
        &skill(skill_name, &skill_dir),
        AgentType::Amp,
        &opts(&project, false),
    )
    .expect("install succeeds");

    let md = fs::symlink_metadata(&canonical).expect("lstat post");
    assert!(!md.file_type().is_symlink());
    assert!(md.is_dir());
}

#[cfg(unix)]
#[test]
fn handles_agent_skills_dir_being_a_symlink_to_canonical_dir() {
    let root = tempfile::tempdir().expect("temp root");
    let project = root.path().join("project");
    fs::create_dir_all(&project).expect("mkdir project");
    let skill_name = "symlinked-dir-skill";
    let skill_dir = make_skill_source(root.path(), skill_name);

    let canonical_base = project.join(format!(".agents{MAIN_SEPARATOR}skills"));
    fs::create_dir_all(&canonical_base).expect("mkdir canonical base");
    let claude_dir = project.join(".claude");
    fs::create_dir_all(&claude_dir).expect("mkdir .claude");
    let claude_skills = claude_dir.join("skills");
    symlink(&canonical_base, &claude_skills).expect("symlink claude skills to canonical");

    let result = install_skill_for_agent(
        &skill(skill_name, &skill_dir),
        AgentType::ClaudeCode,
        &opts(&project, false),
    )
    .expect("install succeeds");

    assert_eq!(result, claude_skills.join(skill_name));
    let canonical_skill = canonical_base.join(skill_name);
    assert!(fs::symlink_metadata(&canonical_skill)
        .expect("lstat canonical")
        .is_dir());
    assert!(fs::read_to_string(canonical_skill.join("SKILL.md"))
        .expect("read canonical")
        .contains(&format!("name: {skill_name}")));
    assert!(
        fs::read_to_string(claude_skills.join(skill_name).join("SKILL.md"))
            .expect("read via claude")
            .contains(&format!("name: {skill_name}"))
    );
    for entry in fs::read_dir(&canonical_base).expect("read canonical base") {
        let entry = entry.expect("entry");
        if entry.file_name().to_string_lossy() == skill_name {
            let md = fs::symlink_metadata(entry.path()).expect("lstat entry");
            assert!(md.is_dir());
            assert!(!md.file_type().is_symlink());
        }
    }
}

#[cfg(unix)]
fn links_to_canonical_when_agent_skills_dir_is_a_symlink(real_segments: &[&str]) {
    let root = tempfile::tempdir().expect("temp root");
    let root_path = fs::canonicalize(root.path()).expect("realpath root");
    let project = root_path.join("project");
    fs::create_dir_all(project.join(".claude")).expect("mkdir .claude");

    let mut real_skills = root_path.clone();
    for segment in real_segments {
        real_skills.push(segment);
    }
    fs::create_dir_all(&real_skills).expect("mkdir real skills");
    symlink(
        &real_skills,
        project.join(format!(".claude{MAIN_SEPARATOR}skills")),
    )
    .expect("symlink agent skills dir");

    let skill_name = "symlinked-agent-dir-skill";
    let skill_dir = make_skill_source(&root_path, skill_name);

    let result = install_skill_for_agent(
        &skill(skill_name, &skill_dir),
        AgentType::ClaudeCode,
        &opts(&project, false),
    )
    .expect("install succeeds");

    let claude_skill = project
        .join(format!(".claude{MAIN_SEPARATOR}skills"))
        .join(skill_name);
    let canonical_skill = project
        .join(format!(".agents{MAIN_SEPARATOR}skills"))
        .join(skill_name);
    assert_eq!(result, claude_skill);
    assert!(fs::symlink_metadata(&claude_skill)
        .expect("lstat claude skill")
        .file_type()
        .is_symlink());
    assert_eq!(
        fs::canonicalize(&claude_skill).expect("realpath claude skill"),
        fs::canonicalize(&canonical_skill).expect("realpath canonical skill")
    );
    assert!(!fs::read_link(&claude_skill)
        .expect("readlink")
        .is_absolute());
}

#[cfg(unix)]
#[test]
fn links_to_the_canonical_dir_when_the_agent_skills_dir_is_a_symlink_to_a_deeper_directory() {
    links_to_canonical_when_agent_skills_dir_is_a_symlink(&[
        "dotfiles", "config", "claude", "skills",
    ]);
}

#[cfg(unix)]
#[test]
fn links_to_the_canonical_dir_when_the_agent_skills_dir_is_a_symlink_to_a_shallower_directory() {
    links_to_canonical_when_agent_skills_dir_is_a_symlink(&["skills"]);
}

#[cfg(unix)]
#[test]
fn keeps_a_working_link_in_a_symlinked_skills_dir_when_the_skill_is_installed_again() {
    let root = tempfile::tempdir().expect("temp root");
    let root_path = fs::canonicalize(root.path()).expect("realpath root");
    let project = root_path.join("project");
    fs::create_dir_all(project.join(".claude")).expect("mkdir .claude");

    let real_skills = root_path.join(format!(
        "dotfiles{MAIN_SEPARATOR}config{MAIN_SEPARATOR}claude{MAIN_SEPARATOR}skills"
    ));
    fs::create_dir_all(&real_skills).expect("mkdir real skills");
    symlink(
        &real_skills,
        project.join(format!(".claude{MAIN_SEPARATOR}skills")),
    )
    .expect("symlink agent skills dir");

    let skill_name = "reinstalled-skill";
    let skill_dir = make_skill_source(&root_path, skill_name);
    let skill = skill(skill_name, &skill_dir);
    let claude_skill = project
        .join(format!(".claude{MAIN_SEPARATOR}skills"))
        .join(skill_name);
    let canonical_skill = project
        .join(format!(".agents{MAIN_SEPARATOR}skills"))
        .join(skill_name);

    install_skill_for_agent(&skill, AgentType::ClaudeCode, &opts(&project, false))
        .expect("first install succeeds");
    fs::remove_file(&claude_skill).expect("remove link");
    symlink(&canonical_skill, &claude_skill).expect("create absolute link");

    install_skill_for_agent(&skill, AgentType::ClaudeCode, &opts(&project, false))
        .expect("second install succeeds");

    assert_eq!(
        fs::read_link(&claude_skill).expect("readlink"),
        canonical_skill
    );
    assert_eq!(
        fs::canonicalize(&claude_skill).expect("realpath claude skill"),
        fs::canonicalize(&canonical_skill).expect("realpath canonical skill")
    );
}

#[cfg(unix)]
#[test]
fn replaces_a_dangling_link_left_by_an_earlier_install_into_a_symlinked_skills_dir() {
    let root = tempfile::tempdir().expect("temp root");
    let root_path = fs::canonicalize(root.path()).expect("realpath root");
    let project = root_path.join("project");
    fs::create_dir_all(project.join(".claude")).expect("mkdir .claude");

    let real_skills = root_path.join(format!(
        "dotfiles{MAIN_SEPARATOR}config{MAIN_SEPARATOR}claude{MAIN_SEPARATOR}skills"
    ));
    fs::create_dir_all(&real_skills).expect("mkdir real skills");
    let claude_skills = project.join(format!(".claude{MAIN_SEPARATOR}skills"));
    symlink(&real_skills, &claude_skills).expect("symlink agent skills dir");

    let skill_name = "dangling-link-skill";
    let skill_dir = make_skill_source(&root_path, skill_name);
    let claude_skill = claude_skills.join(skill_name);
    let canonical_skill = project
        .join(format!(".agents{MAIN_SEPARATOR}skills"))
        .join(skill_name);

    // The link earlier versions wrote: right from the symlink's path, dangling from the real one.
    symlink(
        Path::new(&format!(
            "..{MAIN_SEPARATOR}..{MAIN_SEPARATOR}.agents{MAIN_SEPARATOR}skills"
        ))
        .join(skill_name),
        &claude_skill,
    )
    .expect("create dangling link");

    let result = install_skill_for_agent(
        &skill(skill_name, &skill_dir),
        AgentType::ClaudeCode,
        &opts(&project, false),
    )
    .expect("install succeeds");

    assert_eq!(result, claude_skill);
    assert_eq!(
        fs::canonicalize(&claude_skill).expect("realpath claude skill"),
        fs::canonicalize(&canonical_skill).expect("realpath canonical skill")
    );
}

#[test]
fn creates_project_local_claude_code_symlinks_when_claude_dir_does_not_exist() {
    let root = tempfile::tempdir().expect("temp root");
    let project = root.path().join("project");
    fs::create_dir_all(&project).expect("mkdir project");
    let skill_name = "fresh-claude-project-skill";
    let skill_dir = make_skill_source(root.path(), skill_name);

    let result = install_skill_for_agent(
        &skill(skill_name, &skill_dir),
        AgentType::ClaudeCode,
        &opts(&project, false),
    )
    .expect("install succeeds");

    let canonical_skill = project
        .join(format!(".agents{MAIN_SEPARATOR}skills"))
        .join(skill_name);
    let claude_skill = project
        .join(format!(".claude{MAIN_SEPARATOR}skills"))
        .join(skill_name);
    assert_eq!(result, claude_skill);
    assert!(!should_skip_project_agent_dir(
        AgentType::ClaudeCode,
        false,
        &project,
        false
    ));
    assert!(fs::symlink_metadata(&canonical_skill)
        .expect("lstat canonical")
        .is_dir());
    assert!(fs::symlink_metadata(&claude_skill)
        .expect("lstat claude skill")
        .file_type()
        .is_symlink());
    assert!(fs::read_to_string(claude_skill.join("SKILL.md"))
        .expect("read via claude")
        .contains(&format!("name: {skill_name}")));
}

#[test]
fn creates_project_local_claude_code_symlinks_for_blob_installs_when_claude_dir_does_not_exist() {
    let root = tempfile::tempdir().expect("temp root");
    let project = root.path().join("project");
    fs::create_dir_all(&project).expect("mkdir project");
    let skill_name = "fresh-claude-blob-skill";

    let result = install_blob_skill_for_agent(
        &blob(skill_name),
        AgentType::ClaudeCode,
        &opts(&project, false),
    )
    .expect("install succeeds");

    let canonical_skill = project
        .join(format!(".agents{MAIN_SEPARATOR}skills"))
        .join(skill_name);
    let claude_skill = project
        .join(format!(".claude{MAIN_SEPARATOR}skills"))
        .join(skill_name);
    assert_eq!(result, claude_skill);
    assert!(!should_skip_project_agent_dir(
        AgentType::ClaudeCode,
        false,
        &project,
        false
    ));
    assert!(fs::symlink_metadata(&canonical_skill)
        .expect("lstat canonical")
        .is_dir());
    assert!(fs::symlink_metadata(&claude_skill)
        .expect("lstat claude skill")
        .file_type()
        .is_symlink());
    assert!(fs::read_to_string(claude_skill.join("SKILL.md"))
        .expect("read via claude")
        .contains(&format!("name: {skill_name}")));
}

#[test]
fn creates_a_blob_symlink_when_the_caller_allows_the_missing_agent_root() {
    let root = tempfile::tempdir().expect("temp root");
    let project = root.path().join("project");
    fs::create_dir_all(&project).expect("mkdir project");
    let skill_name = "explicit-kiro-blob-skill";

    let result =
        install_blob_skill_for_agent(&blob(skill_name), AgentType::KiroCli, &opts(&project, true))
            .expect("install succeeds");

    assert_eq!(
        result,
        project
            .join(format!(".kiro{MAIN_SEPARATOR}skills"))
            .join(skill_name)
    );
    assert!(fs::symlink_metadata(
        project
            .join(format!(".kiro{MAIN_SEPARATOR}skills"))
            .join(skill_name)
    )
    .expect("lstat kiro skill")
    .file_type()
    .is_symlink());
}

#[test]
fn skips_a_well_known_symlink_when_the_agent_project_directory_does_not_exist() {
    let root = tempfile::tempdir().expect("temp root");
    let project = root.path().join("project");
    fs::create_dir_all(&project).expect("mkdir project");
    let skill_name = "missing-kiro-well-known-skill";

    let content = format!("---\nname: {skill_name}\ndescription: test\n---\n");
    let mut files = HashMap::new();
    files.insert(
        "SKILL.md".to_string(),
        WellKnownFileContent {
            content: content.clone(),
            executable: false,
        },
    );
    let well_known = WellKnownSkill {
        files,
        index_entry: WellKnownSkillEntry {
            name: skill_name.into(),
            description: "test".into(),
            ..WellKnownSkillEntry::default()
        },
        name: skill_name.into(),
        ..WellKnownSkill::default()
    };

    let result =
        install_well_known_skill_for_agent(&well_known, AgentType::KiroCli, &opts(&project, false))
            .expect("install succeeds");

    let canonical_skill = project
        .join(format!(".agents{MAIN_SEPARATOR}skills"))
        .join(skill_name);
    assert_eq!(result, canonical_skill);
    assert!(should_skip_project_agent_dir(
        AgentType::KiroCli,
        false,
        &project,
        false
    ));
    assert!(fs::symlink_metadata(&canonical_skill)
        .expect("lstat canonical")
        .is_dir());
    let mut project_entries: Vec<String> = fs::read_dir(&project)
        .expect("read project")
        .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
        .collect();
    project_entries.sort();
    assert_eq!(project_entries, vec![".agents".to_string()]);

    let explicit =
        install_well_known_skill_for_agent(&well_known, AgentType::KiroCli, &opts(&project, true))
            .expect("explicit install succeeds");

    assert_eq!(
        explicit,
        project
            .join(format!(".kiro{MAIN_SEPARATOR}skills"))
            .join(skill_name)
    );
    assert!(fs::symlink_metadata(
        project
            .join(format!(".kiro{MAIN_SEPARATOR}skills"))
            .join(skill_name)
    )
    .expect("lstat kiro skill")
    .file_type()
    .is_symlink());
}

#[test]
fn does_not_create_agent_specific_symlinks_for_universal_agents_on_global_install() {
    let root = tempfile::tempdir().expect("temp root");
    let skill_name = "universal-only-skill";
    let skill_dir = make_skill_source(root.path(), skill_name);
    let project = root.path().join("project");
    fs::create_dir_all(&project).expect("mkdir project");

    let result = install_skill_for_agent(
        &skill(skill_name, &skill_dir),
        AgentType::GithubCopilot,
        &opts(&project, false),
    )
    .expect("install succeeds");

    let installed = project
        .join(format!(".agents{MAIN_SEPARATOR}skills"))
        .join(skill_name);
    assert_eq!(result, installed);
    let md = fs::symlink_metadata(&installed).expect("lstat installed");
    assert!(md.is_dir());
    assert!(!md.file_type().is_symlink());
}

#[test]
fn does_not_install_astrbot_skills_into_bare_data_without_astrbot_markers() {
    let root = tempfile::tempdir().expect("temp root");
    let project = root.path().join("project");
    fs::create_dir_all(project.join("data")).expect("mkdir data");
    let skill_name = "astrbot-generic-data-skill";
    let skill_dir = make_skill_source(root.path(), skill_name);

    install_skill_for_agent(
        &skill(skill_name, &skill_dir),
        AgentType::Astrbot,
        &opts(&project, false),
    )
    .expect("install succeeds");

    assert!(should_skip_project_agent_dir(
        AgentType::Astrbot,
        false,
        &project,
        false
    ));
    assert!(fs::symlink_metadata(
        project
            .join(format!("data{MAIN_SEPARATOR}skills"))
            .join(skill_name)
    )
    .is_err());
}

#[test]
fn still_skips_astrbot_project_install_when_only_global_astrbot_is_present() {
    let _env = stub_astrbot_root();
    let root = tempfile::tempdir().expect("temp root");
    let project = root.path().join("project");
    fs::create_dir_all(project.join("data")).expect("mkdir data");
    let skill_name = "astrbot-global-only-skill";
    let skill_dir = make_skill_source(root.path(), skill_name);

    install_skill_for_agent(
        &skill(skill_name, &skill_dir),
        AgentType::Astrbot,
        &opts(&project, false),
    )
    .expect("install succeeds");

    assert!(should_skip_project_agent_dir(
        AgentType::Astrbot,
        false,
        &project,
        false
    ));
    assert!(fs::symlink_metadata(
        project
            .join(format!("data{MAIN_SEPARATOR}skills"))
            .join(skill_name)
    )
    .is_err());
}

#[test]
fn installs_astrbot_skills_when_cwd_astrbot_marks_an_astrbot_project() {
    let root = tempfile::tempdir().expect("temp root");
    let project = root.path().join("project");
    fs::create_dir_all(project.join("astrbot")).expect("mkdir astrbot marker");
    let skill_name = "astrbot-source-project-skill";
    let skill_dir = make_skill_source(root.path(), skill_name);

    install_skill_for_agent(
        &skill(skill_name, &skill_dir),
        AgentType::Astrbot,
        &opts(&project, false),
    )
    .expect("install succeeds");

    assert!(!should_skip_project_agent_dir(
        AgentType::Astrbot,
        false,
        &project,
        false
    ));
    assert!(fs::symlink_metadata(
        project
            .join(format!("data{MAIN_SEPARATOR}skills"))
            .join(skill_name)
    )
    .expect("lstat astrbot skill")
    .file_type()
    .is_symlink());
}

#[test]
fn installs_astrbot_skills_when_data_plugins_marks_an_astrbot_project() {
    let root = tempfile::tempdir().expect("temp root");
    let project = root.path().join("project");
    fs::create_dir_all(project.join(format!("data{MAIN_SEPARATOR}plugins")))
        .expect("mkdir data/plugins marker");
    let skill_name = "astrbot-marked-project-skill";
    let skill_dir = make_skill_source(root.path(), skill_name);

    install_skill_for_agent(
        &skill(skill_name, &skill_dir),
        AgentType::Astrbot,
        &opts(&project, false),
    )
    .expect("install succeeds");

    assert!(!should_skip_project_agent_dir(
        AgentType::Astrbot,
        false,
        &project,
        false
    ));
    assert!(fs::symlink_metadata(
        project
            .join(format!("data{MAIN_SEPARATOR}skills"))
            .join(skill_name)
    )
    .expect("lstat astrbot skill")
    .file_type()
    .is_symlink());
}

#[test]
fn skips_astrbot_blob_install_into_bare_data_even_when_astrbot_root_is_set() {
    let _env = stub_astrbot_root();
    let root = tempfile::tempdir().expect("temp root");
    let project = root.path().join("project");
    fs::create_dir_all(project.join("data")).expect("mkdir data");
    let skill_name = "astrbot-blob-bare-data-skill";

    let mut copy_opts = opts(&project, false);
    copy_opts.mode = Some(InstallMode::Copy);
    install_blob_skill_for_agent(&blob(skill_name), AgentType::Astrbot, &copy_opts)
        .expect("install succeeds");

    assert!(should_skip_project_agent_dir(
        AgentType::Astrbot,
        false,
        &project,
        false
    ));
    assert!(fs::symlink_metadata(
        project
            .join(format!("data{MAIN_SEPARATOR}skills"))
            .join(skill_name)
    )
    .is_err());
}
