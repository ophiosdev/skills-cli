use skills::skills::discovery::{discover_skills, DiscoverSkillsOptions};
use skills::sources::blob::{find_skill_md_paths, RepoTree, TreeEntry};
use std::fs;
use std::path::MAIN_SEPARATOR;
fn write_skill(root: &std::path::Path, rel: &str, name: &str) {
    let d = root.join(rel);
    fs::create_dir_all(&d).unwrap();
    fs::write(
        d.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: {name} description\n---\n\n# {name}\n"),
    )
    .unwrap();
}
fn tree(paths: &[&str]) -> RepoTree {
    RepoTree {
        sha: "root-sha".into(),
        branch: "main".into(),
        tree: paths
            .iter()
            .map(|p| TreeEntry {
                path: p.to_string(),
                ty: if p.to_lowercase().ends_with("skill.md") {
                    "blob"
                } else {
                    "tree"
                }
                .into(),
                sha: format!(
                    "sha-{}",
                    p.replace(|c: char| !c.is_ascii_alphanumeric(), "_")
                ),
                ..Default::default()
            })
            .collect(),
    }
}
#[test]
fn discovers_depth_three() {
    let d = tempfile::tempdir().unwrap();
    for (p, n) in [
        (
            format!("skills{MAIN_SEPARATOR}product-a{MAIN_SEPARATOR}skill-one"),
            "skill-one",
        ),
        (
            format!("skills{MAIN_SEPARATOR}product-a{MAIN_SEPARATOR}skill-two"),
            "skill-two",
        ),
        (
            format!("skills{MAIN_SEPARATOR}product-b{MAIN_SEPARATOR}skill-three"),
            "skill-three",
        ),
    ] {
        write_skill(d.path(), &p, n);
    }
    let mut names = discover_skills(d.path(), None, &Default::default())
        .unwrap()
        .iter()
        .map(|s| s.name.clone())
        .collect::<Vec<_>>();
    names.sort();
    assert_eq!(names, ["skill-one", "skill-three", "skill-two"]);
}
#[test]
fn discovers_mixed_flat_nested() {
    let d = tempfile::tempdir().unwrap();
    write_skill(
        d.path(),
        &format!("skills{MAIN_SEPARATOR}flat-skill"),
        "flat-skill",
    );
    write_skill(
        d.path(),
        &format!("skills{MAIN_SEPARATOR}category{MAIN_SEPARATOR}nested-skill"),
        "nested-skill",
    );
    let mut names = discover_skills(d.path(), None, &Default::default())
        .unwrap()
        .iter()
        .map(|s| s.name.clone())
        .collect::<Vec<_>>();
    names.sort();
    assert_eq!(names, ["flat-skill", "nested-skill"]);
}
#[test]
fn does_not_descend_below_skill() {
    let d = tempfile::tempdir().unwrap();
    write_skill(
        d.path(),
        &format!("skills{MAIN_SEPARATOR}foo"),
        "outer-skill",
    );
    write_skill(
        d.path(),
        &format!("skills{MAIN_SEPARATOR}foo{MAIN_SEPARATOR}inner"),
        "inner-skill",
    );
    let got = discover_skills(d.path(), None, &Default::default()).unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].name, "outer-skill");
}
#[test]
fn skips_ignored_container_names() {
    let d = tempfile::tempdir().unwrap();
    write_skill(
        d.path(),
        &format!(
            "skills{MAIN_SEPARATOR}node_modules{MAIN_SEPARATOR}inner{MAIN_SEPARATOR}pkg-skill"
        ),
        "pkg-skill",
    );
    write_skill(
        d.path(),
        &format!("skills{MAIN_SEPARATOR}real-category{MAIN_SEPARATOR}real-skill"),
        "real-skill",
    );
    let got = discover_skills(d.path(), None, &Default::default()).unwrap();
    assert_eq!(
        got.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        ["real-skill"]
    );
}
#[test]
fn finds_priority_container_names_and_blob_paths() {
    for c in [
        ".augment/skills",
        "agent/skills",
        "data/skills",
        ".tabnine/agent/skills",
        ".codex/skills",
    ] {
        let d = tempfile::tempdir().unwrap();
        write_skill(
            d.path(),
            &format!("skills{MAIN_SEPARATOR}standard-skill"),
            "standard-skill",
        );
        let container = std::path::Path::new(c)
            .components()
            .collect::<std::path::PathBuf>();
        write_skill(
            d.path(),
            &format!("{}{MAIN_SEPARATOR}agent-skill", container.display()),
            "agent-skill",
        );
        let got = discover_skills(d.path(), None, &Default::default()).unwrap();
        let mut names = got.iter().map(|s| s.name.clone()).collect::<Vec<_>>();
        names.sort();
        assert_eq!(names, ["agent-skill", "standard-skill"]);
        let paths = [
            "skills/standard-skill/SKILL.md",
            Box::leak(format!("{c}/agent-skill/SKILL.md").into_boxed_str()),
        ];
        assert_eq!(find_skill_md_paths(&tree(&paths), None, &[]).len(), 2);
    }
}
#[test]
fn discovers_nested_agent_container() {
    let d = tempfile::tempdir().unwrap();
    write_skill(
        d.path(),
        &format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}category{MAIN_SEPARATOR}agent-skill"
        ),
        "agent-skill",
    );
    let got = discover_skills(d.path(), None, &Default::default()).unwrap();
    assert_eq!(
        got.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        ["agent-skill"]
    );
}
#[test]
fn ignores_locked_installed_skills() {
    for c in [
        format!(".agents{MAIN_SEPARATOR}skills"),
        format!(".augment{MAIN_SEPARATOR}skills"),
        format!("agent{MAIN_SEPARATOR}skills"),
    ] {
        let d = tempfile::tempdir().unwrap();
        write_skill(
            d.path(),
            &format!("{c}{MAIN_SEPARATOR}installed-skill"),
            "installed-skill",
        );
        write_skill(
            d.path(),
            &format!("skills{MAIN_SEPARATOR}source-skill"),
            "source-skill",
        );
        fs::write(d.path().join("skills-lock.json"),r#"{"version":2,"skills":{"installed-skill":{"source":"owner/repo","sourceType":"github","skillPath":"skills/installed-skill/SKILL.md","computedHash":"hash"}}}"#).unwrap();
        let got = discover_skills(d.path(), None, &Default::default()).unwrap();
        assert_eq!(
            got.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
            ["source-skill"]
        );
    }
}
#[test]
fn keeps_unlocked_agent_skills() {
    let d = tempfile::tempdir().unwrap();
    write_skill(
        d.path(),
        &format!(".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}agent-skill"),
        "agent-skill",
    );
    let got = discover_skills(d.path(), None, &Default::default()).unwrap();
    assert_eq!(
        got.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        ["agent-skill"]
    );
}
#[test]
fn does_not_depth_two_walk_repo_root() {
    let d = tempfile::tempdir().unwrap();
    write_skill(
        d.path(),
        &format!("examples{MAIN_SEPARATOR}category{MAIN_SEPARATOR}example-skill"),
        "example-skill",
    );
    write_skill(
        d.path(),
        &format!("skills{MAIN_SEPARATOR}real-skill"),
        "real-skill",
    );
    let got = discover_skills(d.path(), None, &Default::default()).unwrap();
    assert_eq!(
        got.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        ["real-skill"]
    );
}
#[test]
fn full_depth_finds_beyond_container_limit() {
    let d = tempfile::tempdir().unwrap();
    write_skill(
        d.path(),
        &format!("skills{MAIN_SEPARATOR}level-1{MAIN_SEPARATOR}level-2{MAIN_SEPARATOR}level-3{MAIN_SEPARATOR}deep-skill"),
        "deep-skill",
    );
    write_skill(
        d.path(),
        &format!("skills{MAIN_SEPARATOR}shallow"),
        "shallow-skill",
    );
    let a = discover_skills(d.path(), None, &Default::default()).unwrap();
    assert_eq!(
        a.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        ["shallow-skill"]
    );
    let b = discover_skills(
        d.path(),
        None,
        &DiscoverSkillsOptions {
            full_depth: true,
            ..Default::default()
        },
    )
    .unwrap();
    let mut n = b.iter().map(|s| s.name.clone()).collect::<Vec<_>>();
    n.sort();
    assert_eq!(n, ["deep-skill", "shallow-skill"]);
}
#[test]
fn root_skill_short_circuits_default() {
    let d = tempfile::tempdir().unwrap();
    write_skill(d.path(), "", "root-skill");
    write_skill(
        d.path(),
        &format!("skills{MAIN_SEPARATOR}category{MAIN_SEPARATOR}nested"),
        "nested-skill",
    );
    let got = discover_skills(d.path(), None, &Default::default()).unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].name, "root-skill");
}
#[test]
fn blob_finds_nested_paths_and_shadowing() {
    let cases = [
        (
            vec![
                "skills/product-a/skill-one/SKILL.md",
                "skills/product-a/skill-two/SKILL.md",
                "skills/product-b/skill-three/SKILL.md",
            ],
            3,
        ),
        (
            vec![
                "skills/flat-skill/SKILL.md",
                "skills/category/nested-skill/SKILL.md",
            ],
            2,
        ),
        (
            vec![
                "skills/core-skills/amazon-bedrock/SKILL.md",
                "skills/specialized-skills/database-skills/amazon-dynamodb/SKILL.md",
            ],
            2,
        ),
        (vec!["skills/foo/SKILL.md", "skills/foo/inner/SKILL.md"], 1),
        (vec!["skills/foo/skill.md", "skills/foo/inner/SKILL.md"], 1),
        (
            vec![
                "skills/node_modules/pkg-skill/SKILL.md",
                "skills/real-category/real-skill/SKILL.md",
            ],
            1,
        ),
        (
            vec![
                "examples/category/example-skill/SKILL.md",
                "skills/real-skill/SKILL.md",
            ],
            1,
        ),
    ];
    for (paths, n) in cases {
        assert_eq!(find_skill_md_paths(&tree(&paths), None, &[]).len(), n);
    }
}
#[test]
fn blob_respects_subpath_filter() {
    let paths = [
        "skills/category/in-scope/SKILL.md",
        "other/category/out-of-scope/SKILL.md",
    ];
    let got = find_skill_md_paths(&tree(&paths), Some("skills"), &[]);
    assert_eq!(got, ["skills/category/in-scope/SKILL.md"]);
}
#[test]
fn discovers_augment_container() {
    let d = tempfile::tempdir().unwrap();
    write_skill(
        d.path(),
        &format!(".augment{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}agent-skill"),
        "agent-skill",
    );
    assert_eq!(
        discover_skills(d.path(), None, &Default::default()).unwrap()[0].name,
        "agent-skill"
    );
}
#[test]
fn discovers_agent_container() {
    let d = tempfile::tempdir().unwrap();
    write_skill(
        d.path(),
        &format!("agent{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}agent-skill"),
        "agent-skill",
    );
    assert_eq!(
        discover_skills(d.path(), None, &Default::default()).unwrap()[0].name,
        "agent-skill"
    );
}
#[test]
fn discovers_data_container() {
    let d = tempfile::tempdir().unwrap();
    write_skill(
        d.path(),
        &format!("data{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}agent-skill"),
        "agent-skill",
    );
    assert_eq!(
        discover_skills(d.path(), None, &Default::default()).unwrap()[0].name,
        "agent-skill"
    );
}
#[test]
fn discovers_tabnine_container() {
    let d = tempfile::tempdir().unwrap();
    write_skill(
        d.path(),
        &format!(".tabnine{MAIN_SEPARATOR}agent{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}agent-skill"),
        "agent-skill",
    );
    assert_eq!(
        discover_skills(d.path(), None, &Default::default()).unwrap()[0].name,
        "agent-skill"
    );
}
#[test]
fn discovers_codex_container() {
    let d = tempfile::tempdir().unwrap();
    write_skill(
        d.path(),
        &format!(".codex{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}agent-skill"),
        "agent-skill",
    );
    assert_eq!(
        discover_skills(d.path(), None, &Default::default()).unwrap()[0].name,
        "agent-skill"
    );
}
#[test]
fn filters_locked_skills_from_augment_container() {
    let d = tempfile::tempdir().unwrap();
    write_skill(
        d.path(),
        &format!(".augment{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}installed-skill"),
        "installed-skill",
    );
    write_skill(
        d.path(),
        &format!("skills{MAIN_SEPARATOR}source-skill"),
        "source-skill",
    );
    fs::write(d.path().join("skills-lock.json"),r#"{"version":2,"skills":{"installed-skill":{"source":"owner/repo","sourceType":"github","skillPath":"skills/installed-skill/SKILL.md","computedHash":"hash"}}}"#).unwrap();
    assert_eq!(
        discover_skills(d.path(), None, &Default::default()).unwrap()[0].name,
        "source-skill"
    );
}
#[test]
fn filters_locked_skills_from_agent_container() {
    let d = tempfile::tempdir().unwrap();
    write_skill(
        d.path(),
        &format!("agent{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}installed-skill"),
        "installed-skill",
    );
    write_skill(
        d.path(),
        &format!("skills{MAIN_SEPARATOR}source-skill"),
        "source-skill",
    );
    fs::write(d.path().join("skills-lock.json"),r#"{"version":2,"skills":{"installed-skill":{"source":"owner/repo","sourceType":"github","skillPath":"skills/installed-skill/SKILL.md","computedHash":"hash"}}}"#).unwrap();
    assert_eq!(
        discover_skills(d.path(), None, &Default::default()).unwrap()[0].name,
        "source-skill"
    );
}

fn names_at(root: &std::path::Path, subpath: Option<&str>) -> Vec<String> {
    let mut names: Vec<String> = discover_skills(root, subpath, &Default::default())
        .unwrap()
        .into_iter()
        .map(|skill| skill.name)
        .collect();
    names.sort();
    names
}

#[test]
fn fallback_depth_counts_from_the_selected_subpath_on_disk_and_in_trees() {
    let d = tempfile::tempdir().unwrap();
    let root = "packages/app";
    let dirs = ["custom/near", "custom/a/b/c/limit", "custom/a/b/c/d/deep"];
    let mut paths = Vec::new();
    for dir in dirs {
        let rel = format!("{root}/{dir}");
        write_skill(d.path(), &rel, dir.rsplit('/').next().unwrap());
        paths.push(format!("{rel}/SKILL.md"));
    }
    assert_eq!(names_at(d.path(), Some(root)), ["limit", "near"]);
    let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
    assert_eq!(
        find_skill_md_paths(&tree(&refs), Some(root), &[]),
        paths[..2]
    );
}

#[test]
fn fallback_discovery_skips_dependencies_and_build_output() {
    let d = tempfile::tempdir().unwrap();
    let dirs = [
        "custom/source",
        "node_modules/pkg",
        "app/dist/copy",
        "build/custom/generated",
    ];
    let mut paths = Vec::new();
    for dir in dirs {
        write_skill(d.path(), dir, dir.rsplit('/').next().unwrap());
        paths.push(format!("{dir}/SKILL.md"));
    }
    assert_eq!(names_at(d.path(), None), ["source"]);
    let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
    let tree = tree(&refs);
    assert_eq!(
        find_skill_md_paths(&tree, None, &[]),
        ["custom/source/SKILL.md"]
    );
    assert_eq!(
        find_skill_md_paths(&tree, Some("build"), &[]),
        ["build/custom/generated/SKILL.md"]
    );
}

#[test]
fn only_the_exact_ancestor_directory_hides_nested_tree_skills() {
    assert_eq!(
        find_skill_md_paths(
            &tree(&[
                "skills/Build/Skill.md",
                "skills/Build/example/SKILL.md",
                "skills/build/check/SKILL.md",
            ]),
            None,
            &[]
        ),
        ["skills/Build/Skill.md", "skills/build/check/SKILL.md"]
    );
}
