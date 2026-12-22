use skills::commands::update::relocation::{
    resolve_skill_locations, DiscoveredSkillLocation, LockSkillLocation,
};
use skills::skills::discovery::{discover_skills, DiscoverSkillsOptions};
use skills::sources::blob::{get_skill_folder_hash_from_tree, RepoTree, TreeEntry};
use std::collections::HashMap;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::path::MAIN_SEPARATOR;
fn write_skill(root: &std::path::Path, container: &str, name: &str) {
    let d = root.join(container).join(name);
    fs::create_dir_all(&d).unwrap();
    fs::write(d.join("SKILL.md"),format!("---\nname: {name}\ndescription: A skill used to verify container casing is preserved.\n---\n\nBody.\n")).unwrap();
}
fn tree() -> RepoTree {
    RepoTree {
        sha: "root-sha".into(),
        branch: "main".into(),
        tree: vec![
            ("Skills", "tree", "container-sha"),
            ("Skills/my-skill", "tree", "skill-sha"),
            ("Skills/my-skill/SKILL.md", "blob", "blob-sha"),
        ]
        .into_iter()
        .map(|(path, ty, sha)| TreeEntry {
            path: path.into(),
            ty: ty.into(),
            sha: sha.into(),
            ..Default::default()
        })
        .collect(),
    }
}
#[test]
fn discovers_capitalized_and_lowercase_container_paths() {
    for (c, n) in [
        ("Skills", "capitalised-container"),
        ("skills", "lowercase-container"),
    ] {
        let d = tempfile::tempdir().unwrap();
        write_skill(d.path(), c, n);
        if c == "Skills" {
            write_skill(
                d.path(),
                &format!(".claude{MAIN_SEPARATOR}skills"),
                "other-skill",
            );
        }
        let got = discover_skills(d.path(), None, &Default::default()).unwrap();
        let s = got.iter().find(|s| s.name == n).unwrap();
        assert!(s.path.ends_with(&format!("{c}{MAIN_SEPARATOR}{n}")));
    }
}
#[test]
fn known_skill_dirs_resolve_on_disk_case() {
    let d = tempfile::tempdir().unwrap();
    write_skill(d.path(), "Skills", "capitalised-container");
    let got = discover_skills(
        d.path(),
        None,
        &DiscoverSkillsOptions {
            full_depth: true,
            known_skill_dirs: vec![format!("skills{MAIN_SEPARATOR}capitalised-container")],
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(got[0].name, "capitalised-container");
    assert!(got[0]
        .path
        .ends_with(&format!("Skills{MAIN_SEPARATOR}capitalised-container")));
}
#[test]
fn rejects_capitalized_container_symlink_escape_unless_windows() {
    if cfg!(windows) {
        return;
    }
    let repo = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    write_skill(outside.path(), "", "escaped-skill");
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.path(), repo.path().join("Skills")).unwrap();
    assert!(discover_skills(repo.path(), None, &Default::default())
        .unwrap()
        .is_empty());
}
#[cfg(unix)]
#[test]
fn rejects_capitalized_container_symlink_escape() {
    let repo = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    write_skill(outside.path(), "", "escaped-skill");
    symlink(outside.path(), repo.path().join("Skills")).unwrap();
    assert!(discover_skills(repo.path(), None, &Default::default())
        .unwrap()
        .is_empty());
}
#[test]
fn resolves_tree_hash_case_insensitively() {
    let t = tree();
    assert_eq!(
        get_skill_folder_hash_from_tree(&t, "skills/my-skill/SKILL.md").as_deref(),
        Some("skill-sha")
    );
    assert_eq!(
        get_skill_folder_hash_from_tree(&t, "Skills/my-skill/SKILL.md").as_deref(),
        Some("skill-sha")
    );
}
#[test]
fn fails_closed_on_case_collisions_and_absent_path() {
    let t = RepoTree {
        sha: "root-sha".into(),
        branch: "main".into(),
        tree: vec![("Skills/my-skill", "sha-1"), ("SKILLS/my-skill", "sha-2")]
            .into_iter()
            .map(|(path, sha)| TreeEntry {
                path: path.into(),
                ty: "tree".into(),
                sha: sha.into(),
                ..Default::default()
            })
            .collect(),
    };
    assert_eq!(
        get_skill_folder_hash_from_tree(&t, "skills/my-skill/SKILL.md"),
        None
    );
    assert_eq!(
        get_skill_folder_hash_from_tree(&tree(), "Skills/gone/SKILL.md"),
        None
    );
}
fn disc(name: &str, skill_path: &str) -> DiscoveredSkillLocation {
    DiscoveredSkillLocation {
        name: name.into(),
        skill_path: skill_path.into(),
    }
}
fn lock(name: &str, skill_path: &str) -> HashMap<String, LockSkillLocation> {
    HashMap::from([(
        name.into(),
        LockSkillLocation {
            skill_path: Some(skill_path.into()),
            skill_name: None,
        },
    )])
}
fn discovered_fixture() -> Vec<DiscoveredSkillLocation> {
    vec![
        disc("renamed-in-frontmatter", "Skills/my-skill/SKILL.md"),
        disc("my-skill", "plugins/my-skill/SKILL.md"),
    ]
}
#[test]
fn resolves_casing_only_path_mismatch() {
    let result = resolve_skill_locations(
        &["my-skill".into()],
        &lock("my-skill", "skills/my-skill/SKILL.md"),
        &discovered_fixture(),
    );
    assert_eq!(
        result.resolved_paths.get("my-skill").map(String::as_str),
        Some("Skills/my-skill/SKILL.md")
    );
    assert_eq!(result.deleted_skills, Vec::<String>::new());
    assert_eq!(result.ambiguous_skills, Vec::<String>::new());
}
#[test]
fn case_collisions_are_ambiguous() {
    let result = resolve_skill_locations(
        &["my-skill".into()],
        &lock("my-skill", "skills/my-skill/SKILL.md"),
        &[
            disc("my-skill", "Skills/my-skill/SKILL.md"),
            disc("my-skill", "SKILLS/my-skill/SKILL.md"),
        ],
    );
    assert_eq!(result.ambiguous_skills, ["my-skill"]);
    assert!(result.resolved_paths.is_empty());
    assert_eq!(result.deleted_skills, Vec::<String>::new());
}
#[test]
fn reports_absent_upstream_skill() {
    let result = resolve_skill_locations(
        &["gone".into()],
        &lock("gone", "Skills/gone/SKILL.md"),
        &discovered_fixture(),
    );
    assert_eq!(result.deleted_skills, ["gone"]);
    assert!(result.resolved_paths.is_empty());
    assert_eq!(result.ambiguous_skills, Vec::<String>::new());
}
