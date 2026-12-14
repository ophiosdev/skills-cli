//! Ported from referenences/vendor/skills/tests/catalog-discovery.test.ts - step 1: tests only, lib is todo!() stubs.
use skills::skills::discovery::discover_skills;
use skills::sources::blob::{find_skill_md_paths, RepoTree, TreeEntry};
use std::fs;
fn write(root: &std::path::Path, p: &str, n: &str) {
    let d = root.join(p);
    fs::create_dir_all(&d).unwrap();
    fs::write(
        d.join("SKILL.md"),
        format!("---\nname: {n}\ndescription: {n} description\n---\n\n# {n}\n"),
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
                path: (*p).into(),
                ty: "blob".into(),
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
fn discovers_catalogs_with_varied_categories() {
    let d = tempfile::tempdir().unwrap();
    for (p, n) in [
        ("skills/build/check", "check"),
        ("skills/dist/release", "release"),
        ("skills/design/review", "review"),
        ("skills/node_modules/pkg/pkg-skill", "pkg-skill"),
    ] {
        write(d.path(), p, n)
    }
    let mut ns = discover_skills(d.path(), None, &Default::default())
        .unwrap()
        .iter()
        .map(|s| s.name.clone())
        .collect::<Vec<_>>();
    ns.sort();
    assert_eq!(ns, ["check", "release", "review"]);
}
#[test]
fn treats_skills_search_path_as_container() {
    let d = tempfile::tempdir().unwrap();
    let c = d.path().join("skills");
    write(&c, "build/check", "check");
    write(&c, "frontend/react/hooks", "react-hooks");
    write(&c, "level-1/level-2/level-3/deep", "too-deep");
    let dot = c.join(".");
    let root = d.path().to_path_buf();
    for path in [&c, &dot, &root] {
        let sub = if path.as_path() == d.path() {
            Some("skills")
        } else {
            None
        };
        let mut ns = discover_skills(&path, sub, &Default::default())
            .unwrap()
            .iter()
            .map(|s| s.name.clone())
            .collect::<Vec<_>>();
        ns.sort();
        assert_eq!(ns, ["check", "react-hooks"]);
    }
}
#[test]
fn preserves_repo_root_behavior() {
    let d = tempfile::tempdir().unwrap();
    let c = d.path().join("skills");
    write(&c, "skills/real", "real");
    write(&c, "examples/demo", "demo");
    let got = discover_skills(&c, None, &Default::default()).unwrap();
    assert_eq!(
        got.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        ["real"]
    );
}
#[test]
fn direct_child_does_not_hide_nested_skills() {
    let d = tempfile::tempdir().unwrap();
    let c = d.path().join("skills");
    write(&c, "aaa-probe", "aaa-probe");
    write(&c, "foundation/scope", "scope");
    write(&c, "production/deploy/deploy-app", "deploy-app");
    let mut ns = discover_skills(&c, None, &Default::default())
        .unwrap()
        .iter()
        .map(|s| s.name.clone())
        .collect::<Vec<_>>();
    ns.sort();
    assert_eq!(ns, ["aaa-probe", "deploy-app", "scope"]);
}
#[test]
fn blob_returns_varied_catalog_skills() {
    let paths = [
        "skills/build/check/SKILL.md",
        "skills/dist/release/SKILL.md",
        "skills/design/review/SKILL.md",
        "skills/node_modules/pkg/pkg-skill/SKILL.md",
    ];
    let mut got = find_skill_md_paths(&tree(&paths), None, &[]);
    got.sort();
    assert_eq!(
        got,
        [
            "skills/build/check/SKILL.md",
            "skills/design/review/SKILL.md",
            "skills/dist/release/SKILL.md"
        ]
    );
}
#[test]
fn blob_catalog_subpath_depth_and_root_prefix() {
    let paths = [
        "skills/aaa-probe/SKILL.md",
        "skills/build/check/SKILL.md",
        "skills/frontend/react/hooks/SKILL.md",
        "skills/level-1/level-2/level-3/deep/SKILL.md",
        "other/category/out-of-scope/SKILL.md",
    ];
    let mut got = find_skill_md_paths(&tree(&paths), Some("skills"), &[]);
    got.sort();
    assert_eq!(
        got,
        [
            "skills/aaa-probe/SKILL.md",
            "skills/build/check/SKILL.md",
            "skills/frontend/react/hooks/SKILL.md"
        ]
    );
    let nested = [
        "packages/app/skills/build/check/SKILL.md",
        "packages/app/skills/frontend/react/hooks/SKILL.md",
    ];
    assert_eq!(
        find_skill_md_paths(&tree(&nested), Some("packages/app/skills"), &[]).len(),
        2
    );
    let root = [
        "skills/skills/real/SKILL.md",
        "skills/examples/demo/SKILL.md",
    ];
    assert_eq!(
        find_skill_md_paths(&tree(&root), Some("skills"), &[]),
        ["skills/skills/real/SKILL.md"]
    );
}
#[test]
fn blob_keeps_root_prefix_behavior_for_skills_subpath() {
    let root = [
        "skills/skills/real/SKILL.md",
        "skills/examples/demo/SKILL.md",
    ];
    assert_eq!(
        find_skill_md_paths(&tree(&root), Some("skills"), &[]),
        ["skills/skills/real/SKILL.md"]
    );
}
