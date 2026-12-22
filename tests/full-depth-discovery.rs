use skills::skills::discovery::{discover_skills, DiscoverSkillsOptions};
use std::fs;
use std::path::MAIN_SEPARATOR;
fn write_skill(p: &std::path::Path, name: &str, desc: &str) {
    fs::create_dir_all(p).unwrap();
    fs::write(
        p.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: {desc}\n---\n\n# {name}\n"),
    )
    .unwrap();
}
#[test]
fn returns_root_only_without_full_depth() {
    let d = tempfile::tempdir().unwrap();
    write_skill(d.path(), "root-skill", "Root level skill");
    write_skill(
        &d.path().join(format!("skills{MAIN_SEPARATOR}nested-skill")),
        "nested-skill",
        "Nested skill",
    );
    let got = discover_skills(d.path(), None, &DiscoverSkillsOptions::default()).unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].name, "root-skill");
}
#[test]
fn returns_all_with_full_depth() {
    let d = tempfile::tempdir().unwrap();
    write_skill(d.path(), "root-skill", "Root level skill");
    write_skill(
        &d.path()
            .join(format!("skills{MAIN_SEPARATOR}nested-skill-1")),
        "nested-skill-1",
        "Nested skill 1",
    );
    write_skill(
        &d.path()
            .join(format!("skills{MAIN_SEPARATOR}nested-skill-2")),
        "nested-skill-2",
        "Nested skill 2",
    );
    let got = discover_skills(
        d.path(),
        None,
        &DiscoverSkillsOptions {
            full_depth: true,
            ..Default::default()
        },
    )
    .unwrap();
    let mut names = got.iter().map(|s| s.name.as_str()).collect::<Vec<_>>();
    names.sort();
    assert_eq!(names, ["nested-skill-1", "nested-skill-2", "root-skill"]);
}
#[test]
fn defaults_to_early_return() {
    let d = tempfile::tempdir().unwrap();
    write_skill(d.path(), "root-skill", "Root level skill");
    write_skill(
        &d.path().join(format!("skills{MAIN_SEPARATOR}nested-skill")),
        "nested-skill",
        "Nested skill",
    );
    let got = discover_skills(d.path(), None, &DiscoverSkillsOptions::default()).unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].name, "root-skill");
}
#[test]
fn finds_nested_without_root_regardless_of_option() {
    let d = tempfile::tempdir().unwrap();
    write_skill(
        &d.path().join(format!("skills{MAIN_SEPARATOR}skill-1")),
        "skill-1",
        "Skill 1",
    );
    write_skill(
        &d.path().join(format!("skills{MAIN_SEPARATOR}skill-2")),
        "skill-2",
        "Skill 2",
    );
    for full in [false, true] {
        let got = discover_skills(
            d.path(),
            None,
            &DiscoverSkillsOptions {
                full_depth: full,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(got.len(), 2);
    }
}

#[test]
fn discovers_skills_from_an_absolute_path() {
    let d = tempfile::tempdir().unwrap();
    let repo = d.path().join("source");
    let skill = repo.join(format!("skills{MAIN_SEPARATOR}alpha"));
    write_skill(&skill, "alpha", "Alpha skill");

    let found = discover_skills(&repo, None, &Default::default()).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(std::path::Path::new(&found[0].path), skill);

    let root = d.path().join("single");
    write_skill(&root, "single", "Root skill");
    let found = discover_skills(&root, None, &Default::default()).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(std::path::Path::new(&found[0].path), root);
}

#[test]
fn deduplicates_same_root_and_nested_name() {
    let d = tempfile::tempdir().unwrap();
    write_skill(d.path(), "my-skill", "Root level skill");
    write_skill(
        &d.path().join(format!("skills{MAIN_SEPARATOR}my-skill")),
        "my-skill",
        "Nested skill with same name",
    );
    let got = discover_skills(
        d.path(),
        None,
        &DiscoverSkillsOptions {
            full_depth: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].name, "my-skill");
}
#[test]
fn can_preserve_duplicate_names() {
    let d = tempfile::tempdir().unwrap();
    write_skill(
        &d.path().join(format!("skills{MAIN_SEPARATOR}first")),
        "shared-name",
        "First location",
    );
    write_skill(
        &d.path().join(format!("skills{MAIN_SEPARATOR}second")),
        "shared-name",
        "Second location",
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
    assert_eq!(
        got.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        ["shared-name", "shared-name"]
    );
}
#[test]
fn checks_known_skill_dirs_outside_walk() {
    let d = tempfile::tempdir().unwrap();
    let deep = d.path().join(format!("a{MAIN_SEPARATOR}b{MAIN_SEPARATOR}c{MAIN_SEPARATOR}d{MAIN_SEPARATOR}e{MAIN_SEPARATOR}deep-skill"));
    write_skill(&deep, "deep-skill", "Six levels down");
    let outside = d
        .path()
        .parent()
        .unwrap()
        .join("skills-full-depth-outside-test");
    write_skill(&outside, "outside-skill", "Not in the repo");
    let default = discover_skills(
        d.path(),
        None,
        &DiscoverSkillsOptions {
            full_depth: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(default.is_empty());
    let known = discover_skills(
        d.path(),
        None,
        &DiscoverSkillsOptions {
            full_depth: true,
            known_skill_dirs: vec![
                format!("a{MAIN_SEPARATOR}b{MAIN_SEPARATOR}c{MAIN_SEPARATOR}d{MAIN_SEPARATOR}e{MAIN_SEPARATOR}deep-skill"),
                format!("a{MAIN_SEPARATOR}b{MAIN_SEPARATOR}c{MAIN_SEPARATOR}d{MAIN_SEPARATOR}e{MAIN_SEPARATOR}deep-skill"),
                "missing".into(),
                format!("..{MAIN_SEPARATOR}skills-full-depth-outside-test"),
            ],
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        known.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        ["deep-skill"]
    );
    fs::remove_dir_all(outside).unwrap();
}
