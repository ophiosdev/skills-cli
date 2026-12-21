//! Ported from referenences/vendor/skills/tests/skill-md-casing.test - step 1: tests only, lib is todo!() stubs.
use skills::agents::installer::{
    install_skill_for_agent, list_installed_skills, set_installed_skill_name, InstallOptions,
    ListInstalledOptions,
};
use skills::commands::add::pipeline::{get_skill_repo_paths, source_skill_hash, ResolvedSkills};
use skills::lock::local::LocalSkillLockEntry;
use skills::skills::discovery::{discover_skills, find_skill_md_file, has_skill_md};
use skills::types::{AgentType, InstallMode};
use std::fs;
const LOWERCASE_SKILL: &str =
    "---\nname: logs-support\ndescription: Support logs skill\n---\n# Logs\n";
#[test]
fn discovers_lowercase_skill_md_and_preserves_path_case() {
    let d = tempfile::tempdir().unwrap();
    let repo = d.path().join("repo");
    let dir = repo.join("logs-support");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("skill.md"), LOWERCASE_SKILL).unwrap();
    assert!(has_skill_md(&dir));
    assert_eq!(find_skill_md_file(&dir), Some(dir.join("skill.md")));
    let got = discover_skills(&repo, None, &Default::default()).unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].name, "logs-support");
    assert_eq!(got[0].skill_md_file.as_deref(), Some("skill.md"));
    let repo_paths = get_skill_repo_paths(
        &ResolvedSkills {
            skills: got.clone(),
            temp_dir: Some(repo.clone()),
            ..Default::default()
        },
        &got,
    );
    assert!(repo_paths.iter().any(|p| p == "logs-support/skill.md"));
}
#[test]
fn preserves_lowercase_root_skill_md() {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("skill.md"), LOWERCASE_SKILL).unwrap();
    let got = discover_skills(d.path(), None, &Default::default()).unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].skill_md_file.as_deref(), Some("skill.md"));
}
#[test]
fn installs_and_lists_lowercase_entrypoint() {
    let d = tempfile::tempdir().unwrap();
    let repo = d.path().join("repo");
    let project = d.path().join("project");
    let dir = repo.join("logs-support");
    fs::create_dir_all(&dir).unwrap();
    fs::create_dir_all(project.join(".claude")).unwrap();
    fs::write(dir.join("skill.md"), LOWERCASE_SKILL).unwrap();
    let found = discover_skills(&repo, None, &Default::default()).unwrap();
    assert_eq!(found[0].skill_md_file.as_deref(), Some("skill.md"));
    let installed = install_skill_for_agent(
        &found[0],
        AgentType::ClaudeCode,
        &InstallOptions {
            global: false,
            cwd: Some(project.clone()),
            mode: Some(InstallMode::Copy),
            ..Default::default()
        },
    )
    .unwrap();
    let listed = list_installed_skills(&ListInstalledOptions {
        global: false,
        cwd: Some(project),
        ..Default::default()
    });
    assert!(listed.iter().any(|s| s.name == "logs-support"));
    assert!(installed.join("skill.md").exists());
}
#[test]
fn tracks_renamed_lowercase_entrypoint_hash() {
    let d = tempfile::tempdir().unwrap();
    let repo = d.path().join("repo");
    let project = d.path().join("project");
    let dir = repo.join("logs-support");
    fs::create_dir_all(&dir).unwrap();
    fs::create_dir_all(project.join(".claude")).unwrap();
    fs::write(dir.join("skill.md"), LOWERCASE_SKILL).unwrap();
    let found = discover_skills(&repo, None, &Default::default()).unwrap();
    let mut renamed = found[0].clone();
    renamed.name = "renamed-logs".into();
    renamed.renamed_from = Some("logs-support".into());
    let installed = install_skill_for_agent(
        &renamed,
        AgentType::ClaudeCode,
        &InstallOptions {
            global: false,
            cwd: Some(project.clone()),
            mode: Some(InstallMode::Copy),
            ..Default::default()
        },
    )
    .unwrap();
    set_installed_skill_name(&installed, &renamed.name).unwrap();
    let computed_hash = source_skill_hash(&renamed, None);
    // upstream passes result.canonicalPath ?? result.path as the dir argument.
    let state = skills::lock::local::get_locked_skill_state_at(
        &LocalSkillLockEntry {
            source: "owner/repo".into(),
            source_type: "github".into(),
            computed_hash,
            ..Default::default()
        },
        &installed,
    )
    .unwrap();
    assert_eq!(state, "tracked");
}
#[test]
fn secondary_lowercase_entrypoint_changes_hash_on_case_sensitive_filesystems() {
    let d = tempfile::tempdir().unwrap();
    let repo = d.path().join("repo");
    let dir = repo.join("logs-support");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("SKILL.md"), LOWERCASE_SKILL).unwrap();
    fs::write(dir.join("skill.md"), LOWERCASE_SKILL).unwrap();
    let entries = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    // Preserve upstream skip condition: return when SKILL.md and skill.md cannot both exist (case-insensitive filesystem).
    if !entries.iter().any(|s| s == "SKILL.md") || !entries.iter().any(|s| s == "skill.md") {
        return;
    }
    let found = discover_skills(&repo, None, &Default::default()).unwrap();
    assert_eq!(found.len(), 1);
    let renamed = skills::commands::add::pipeline::rename_skill(&found[0], "renamed-logs");
    let locked_hash = source_skill_hash(&renamed, None);
    let project = d.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let lock_path = project.join("skills-lock.json");
    fs::write(&lock_path,serde_json::json!({"version":2,"skills":{"renamed-logs":{"source":"owner/repo","sourceType":"github","computedHash":locked_hash}}}).to_string()).unwrap();
    fs::write(dir.join("skill.md"), "---\nname: >-\n  injected-name\n  extra-line\ndescription: Support logs skill\n---\n# Logs\n").unwrap();
    let updated_hash = source_skill_hash(&renamed, None);
    assert_ne!(updated_hash, locked_hash);
    let changed = skills::lock::local::lock_change_reason(
        &skills::lock::local::LocalSkillLockFile {
            version: 2,
            skills: Default::default(),
        },
        "renamed-logs",
        &LocalSkillLockEntry {
            source: "owner/repo".into(),
            source_type: "github".into(),
            computed_hash: updated_hash,
            ..Default::default()
        },
    );
    assert!(changed.is_some());
}
