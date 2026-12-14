//! Ported from referenences/vendor/skills/tests/nested-container-discovery.test.ts - step 1: tests only, lib is todo!() stubs.
use skills::skills::discovery::{discover_skills, DiscoverSkillsOptions};
use skills::sources::blob::{find_skill_md_paths, RepoTree, TreeEntry};
use std::fs;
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
        ("skills/product-a/skill-one", "skill-one"),
        ("skills/product-a/skill-two", "skill-two"),
        ("skills/product-b/skill-three", "skill-three"),
    ] {
        write_skill(d.path(), p, n);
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
    write_skill(d.path(), "skills/flat-skill", "flat-skill");
    write_skill(d.path(), "skills/category/nested-skill", "nested-skill");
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
    write_skill(d.path(), "skills/foo", "outer-skill");
    write_skill(d.path(), "skills/foo/inner", "inner-skill");
    let got = discover_skills(d.path(), None, &Default::default()).unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].name, "outer-skill");
}
#[test]
fn skips_ignored_container_names() {
    let d = tempfile::tempdir().unwrap();
    write_skill(d.path(), "skills/node_modules/inner/pkg-skill", "pkg-skill");
    write_skill(d.path(), "skills/real-category/real-skill", "real-skill");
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
        write_skill(d.path(), "skills/standard-skill", "standard-skill");
        write_skill(d.path(), &format!("{c}/agent-skill"), "agent-skill");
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
        ".agents/skills/category/agent-skill",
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
    for c in [".agents/skills", ".augment/skills", "agent/skills"] {
        let d = tempfile::tempdir().unwrap();
        write_skill(d.path(), &format!("{c}/installed-skill"), "installed-skill");
        write_skill(d.path(), "skills/source-skill", "source-skill");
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
    write_skill(d.path(), ".agents/skills/agent-skill", "agent-skill");
    let got = discover_skills(d.path(), None, &Default::default()).unwrap();
    assert_eq!(
        got.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        ["agent-skill"]
    );
}
#[test]
fn does_not_depth_two_walk_repo_root() {
    let d = tempfile::tempdir().unwrap();
    write_skill(d.path(), "examples/category/example-skill", "example-skill");
    write_skill(d.path(), "skills/real-skill", "real-skill");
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
        "skills/level-1/level-2/level-3/deep-skill",
        "deep-skill",
    );
    write_skill(d.path(), "skills/shallow", "shallow-skill");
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
    write_skill(d.path(), "skills/category/nested", "nested-skill");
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
    write_skill(d.path(), ".augment/skills/agent-skill", "agent-skill");
    assert_eq!(
        discover_skills(d.path(), None, &Default::default()).unwrap()[0].name,
        "agent-skill"
    );
}
#[test]
fn discovers_agent_container() {
    let d = tempfile::tempdir().unwrap();
    write_skill(d.path(), "agent/skills/agent-skill", "agent-skill");
    assert_eq!(
        discover_skills(d.path(), None, &Default::default()).unwrap()[0].name,
        "agent-skill"
    );
}
#[test]
fn discovers_data_container() {
    let d = tempfile::tempdir().unwrap();
    write_skill(d.path(), "data/skills/agent-skill", "agent-skill");
    assert_eq!(
        discover_skills(d.path(), None, &Default::default()).unwrap()[0].name,
        "agent-skill"
    );
}
#[test]
fn discovers_tabnine_container() {
    let d = tempfile::tempdir().unwrap();
    write_skill(d.path(), ".tabnine/agent/skills/agent-skill", "agent-skill");
    assert_eq!(
        discover_skills(d.path(), None, &Default::default()).unwrap()[0].name,
        "agent-skill"
    );
}
#[test]
fn discovers_codex_container() {
    let d = tempfile::tempdir().unwrap();
    write_skill(d.path(), ".codex/skills/agent-skill", "agent-skill");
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
        ".augment/skills/installed-skill",
        "installed-skill",
    );
    write_skill(d.path(), "skills/source-skill", "source-skill");
    fs::write(d.path().join("skills-lock.json"),r#"{"version":2,"skills":{"installed-skill":{"source":"owner/repo","sourceType":"github","skillPath":"skills/installed-skill/SKILL.md","computedHash":"hash"}}}"#).unwrap();
    assert_eq!(
        discover_skills(d.path(), None, &Default::default()).unwrap()[0].name,
        "source-skill"
    );
}
#[test]
fn filters_locked_skills_from_agent_container() {
    let d = tempfile::tempdir().unwrap();
    write_skill(d.path(), "agent/skills/installed-skill", "installed-skill");
    write_skill(d.path(), "skills/source-skill", "source-skill");
    fs::write(d.path().join("skills-lock.json"),r#"{"version":2,"skills":{"installed-skill":{"source":"owner/repo","sourceType":"github","skillPath":"skills/installed-skill/SKILL.md","computedHash":"hash"}}}"#).unwrap();
    assert_eq!(
        discover_skills(d.path(), None, &Default::default()).unwrap()[0].name,
        "source-skill"
    );
}
