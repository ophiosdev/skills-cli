//! Ported from referenences/vendor/skills/tests/installer-nested-symlink.test
use skills::agents::installer::{install_skill_for_agent, InstallOptions};
use skills::commands::use_::{materialize_use_skill, UseSkill};
use skills::types::{AgentType, InstallMode, Skill};
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

const SECRET: &str = "PRIVATE-HOST-KEY-MATERIAL";
const SKILL_NAME: &str = "nested-symlink-skill";

/// Builds a skill whose top-level links all point inside the skill, but where an
/// internal directory reached through an alias contains links to host files.
#[cfg(unix)]
fn make_fixture(root: &Path) -> PathBuf {
    let outside = root.join("outside");
    fs::create_dir_all(outside.join("dir")).expect("mkdir outside/dir");
    fs::write(outside.join("id_ed25519"), SECRET).expect("write secret key");
    fs::write(outside.join("dir/config"), SECRET).expect("write secret config");

    let skill = root.join("skill");
    fs::create_dir_all(skill.join("internal")).expect("mkdir internal");
    fs::create_dir_all(skill.join("docs/deep")).expect("mkdir docs/deep");
    fs::create_dir_all(skill.join("loop")).expect("mkdir loop");
    fs::write(
        skill.join("SKILL.md"),
        format!("---\nname: {SKILL_NAME}\ndescription: test\n---\n"),
    )
    .expect("write SKILL.md");

    // (a) internal dir alias whose target contains links that escape the skill
    fs::write(skill.join("internal/readme.md"), "internal readme").expect("write readme");
    symlink(outside.join("id_ed25519"), skill.join("internal/leak")).expect("symlink leak");
    symlink("../../outside/dir", skill.join("internal/leakdir")).expect("symlink leakdir");
    symlink("internal", skill.join("alias")).expect("symlink alias");

    // (b) symlink cycles back to the skill root and to the containing directory
    symlink("..", skill.join("loop/root")).expect("symlink loop root");
    symlink("../loop", skill.join("loop/self")).expect("symlink loop self");

    // (c) legitimate internal directory and file links
    fs::write(skill.join("docs/guide.md"), "guide").expect("write guide");
    fs::write(skill.join("docs/deep/nested.md"), "nested").expect("write nested");
    symlink("docs", skill.join("docs-link")).expect("symlink docs-link");
    symlink("docs/guide.md", skill.join("guide-link.md")).expect("symlink guide-link");

    skill
}

#[cfg(unix)]
fn list_tree(dir: &Path, base: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).expect("read dir") {
        let entry = entry.expect("dir entry");
        let full = entry.path();
        if fs::symlink_metadata(&full).expect("lstat").is_dir() {
            out.extend(list_tree(&full, base));
        } else {
            out.push(
                full.strip_prefix(base)
                    .expect("path under base")
                    .to_string_lossy()
                    .replace('\\', "/"),
            );
        }
    }
    out.sort();
    out
}

#[cfg(unix)]
fn expect_confined_copy(installed: &Path) {
    // The copy itself is real files only, with no links left to follow.
    let md = fs::symlink_metadata(installed).expect("lstat installed");
    assert!(md.is_dir());
    assert!(!md.file_type().is_symlink());
    let files = list_tree(installed, installed);
    for file in &files {
        let path = installed.join(file);
        assert!(
            !fs::symlink_metadata(&path)
                .expect("lstat file")
                .file_type()
                .is_symlink(),
            "{file} must not be a symlink"
        );
        assert!(
            !fs::read_to_string(&path)
                .expect("read file")
                .contains(SECRET),
            "{file} must not contain the secret"
        );
    }

    // Escaping links are dropped, both directly and through the alias.
    assert!(!files.iter().any(|f| f == "internal/leak"));
    assert!(!files.iter().any(|f| f == "alias/leak"));
    assert!(!files.iter().any(|f| f.contains("leakdir")));

    // Cycles are cut rather than expanded.
    assert!(!files.iter().any(|f| f.starts_with("loop/")));

    // Legitimate internal links are materialized.
    for expected in [
        "SKILL.md",
        "alias/readme.md",
        "internal/readme.md",
        "docs/guide.md",
        "docs/deep/nested.md",
        "docs-link/guide.md",
        "docs-link/deep/nested.md",
        "guide-link.md",
    ] {
        assert!(
            files.iter().any(|f| f == expected),
            "missing {expected} in {files:?}"
        );
    }
    assert_eq!(
        fs::read_to_string(installed.join("alias/readme.md")).expect("read alias readme"),
        "internal readme"
    );
    assert_eq!(
        fs::read_to_string(installed.join("guide-link.md")).expect("read guide link"),
        "guide"
    );
}

#[cfg(unix)]
fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let root = tempfile::tempdir().expect("temp root");
    let skill_dir = make_fixture(root.path());
    let project = root.path().join("project");
    fs::create_dir_all(&project).expect("mkdir project");
    (root, skill_dir, project)
}

#[cfg(unix)]
#[test]
fn copy_mode_does_not_materialize_files_behind_nested_links() {
    let (_root, skill_dir, project) = fixture();

    let result = install_skill_for_agent(
        &Skill {
            name: SKILL_NAME.into(),
            description: "test".into(),
            path: skill_dir.to_string_lossy().into_owned(),
            ..Skill::default()
        },
        AgentType::Codex,
        &InstallOptions {
            global: false,
            cwd: Some(project.clone()),
            mode: Some(InstallMode::Copy),
            ..InstallOptions::default()
        },
    )
    .expect("install succeeds");

    let installed = project.join(".agents/skills").join(SKILL_NAME);
    assert_eq!(result, installed);
    expect_confined_copy(&installed);
}

#[cfg(unix)]
#[test]
fn symlink_mode_does_not_materialize_files_behind_nested_links_in_the_canonical_copy() {
    let (_root, skill_dir, project) = fixture();

    let result = install_skill_for_agent(
        &Skill {
            name: SKILL_NAME.into(),
            description: "test".into(),
            path: skill_dir.to_string_lossy().into_owned(),
            ..Skill::default()
        },
        AgentType::ClaudeCode,
        &InstallOptions {
            global: false,
            cwd: Some(project.clone()),
            mode: Some(InstallMode::Symlink),
            create_missing_agent_root: true,
            ..InstallOptions::default()
        },
    )
    .expect("install succeeds");

    let installed = project.join(".agents/skills").join(SKILL_NAME);
    assert_eq!(result, project.join(".claude/skills").join(SKILL_NAME));
    expect_confined_copy(&installed);
    assert_eq!(
        fs::read_to_string(
            project
                .join(".claude/skills")
                .join(SKILL_NAME)
                .join("alias/readme.md")
        )
        .expect("read readme via claude link"),
        "internal readme"
    );
}

#[cfg(unix)]
#[test]
fn skills_use_does_not_materialize_files_behind_nested_links() {
    let (_root, skill_dir, _project) = fixture();

    // upstream input {kind:'disk', name, directoryName, path}; the Rust UseSkill has
    // no kind/path fields, so the disk path maps to support_dir plus the
    // SKILL.md contents in skill_md.
    let use_skill = UseSkill {
        name: SKILL_NAME.into(),
        skill_md: fs::read_to_string(skill_dir.join("SKILL.md")).expect("read SKILL.md"),
        support_dir: Some(skill_dir.clone()),
        has_supporting_files: true,
    };
    let materialized = materialize_use_skill(&use_skill).expect("materialize succeeds");

    expect_confined_copy(&materialized.skill_dir);
    let _ = fs::remove_dir_all(&materialized.temp_root);
}
