use skills::skills::discovery::{discover_skills, DiscoverSkillsOptions};
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::symlink;
#[cfg(windows)]
use std::os::windows::fs::symlink_dir;
use std::path::MAIN_SEPARATOR;
fn write_skill(root: &std::path::Path, p: &str, name: &str) {
    let d = root.join(p);
    fs::create_dir_all(&d).unwrap();
    fs::write(
        d.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: {name} skill\n---\n\n# {name}\n"),
    )
    .unwrap();
}
#[test]
fn reports_symlinked_tree_skill_once() {
    let d = tempfile::tempdir().unwrap();
    write_skill(
        d.path(),
        &format!(".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}demo-skill"),
        "demo-skill",
    );
    #[cfg(unix)]
    symlink(std::path::Path::new(".agents"), d.path().join(".claude")).unwrap();
    #[cfg(windows)]
    symlink_dir(d.path().join(".agents"), d.path().join(".claude")).unwrap();
    let got = discover_skills(
        d.path(),
        None,
        &DiscoverSkillsOptions {
            full_depth: true,
            include_duplicate_names: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].name, "demo-skill");
    assert_eq!(
        got[0].path,
        d.path()
            .join(format!(
                ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}demo-skill"
            ))
            .to_string_lossy()
    );
}
#[test]
fn reports_separate_directories_twice() {
    let d = tempfile::tempdir().unwrap();
    write_skill(
        d.path(),
        &format!(".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}dup-skill"),
        "dup-skill",
    );
    write_skill(
        d.path(),
        &format!("skills{MAIN_SEPARATOR}dup-skill"),
        "dup-skill",
    );
    let got = discover_skills(
        d.path(),
        None,
        &DiscoverSkillsOptions {
            full_depth: true,
            include_duplicate_names: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(got.len(), 2);
}
