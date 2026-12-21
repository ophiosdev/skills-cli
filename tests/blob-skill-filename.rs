//! Ported from referenences/vendor/skills/tests/blob-skill-filename.test
use skills::sources::blob::{
    find_skill_md_paths, get_skill_folder_hash_from_tree, RepoTree, TreeEntry,
};

fn make_tree(paths: &[&str]) -> RepoTree {
    RepoTree {
        sha: "root-sha".to_string(),
        branch: "main".to_string(),
        tree: paths
            .iter()
            .map(|path| TreeEntry {
                path: (*path).to_string(),
                ty: "blob".to_string(),
                sha: format!("sha-{path}"),
                ..TreeEntry::default()
            })
            .collect(),
    }
}

// upstream: it.each(NOT-SKILL.md, docs/my-skill.md, skills/demo/old-SKILL.md)
// "does not discover %s as a skill through the recursive fallback"
#[test]
fn does_not_discover_lookalike_filenames_through_the_recursive_fallback() {
    for path in [
        "NOT-SKILL.md",
        "docs/my-skill.md",
        "skills/demo/old-SKILL.md",
    ] {
        assert_eq!(
            find_skill_md_paths(&make_tree(&[path]), None, &[]),
            Vec::<String>::new(),
            "lookalike must not be discovered: {path}"
        );
    }
}

// upstream: "keeps genuine case-insensitive entrypoints without including lookalikes"
// Note: docs/example/SkIlL.mD is a genuine entrypoint by casing, but the
// priority-prefix walk only keeps depth-1/depth-2 paths there plus roots and
// skills/demo/skill.md; the upstream expectation is exactly these two.
#[test]
fn keeps_genuine_case_insensitive_entrypoints_without_including_lookalikes() {
    let tree = make_tree(&[
        "SKILL.md",
        "NOT-SKILL.md",
        "skills/demo/skill.md",
        "docs/example/SkIlL.mD",
        "docs/example/old-SKILL.md",
    ]);

    assert_eq!(
        find_skill_md_paths(&tree, None, &[]),
        vec!["SKILL.md".to_string(), "skills/demo/skill.md".to_string()]
    );
}

// upstream: "filters lookalikes inside an explicitly requested subtree"
#[test]
fn filters_lookalikes_inside_an_explicitly_requested_subtree() {
    let tree = make_tree(&["docs/demo/old-SKILL.md", "docs/demo/nested/SKILL.md"]);

    assert_eq!(
        find_skill_md_paths(&tree, Some("docs/demo"), &[]),
        vec!["docs/demo/nested/SKILL.md".to_string()]
    );
}

// upstream: getSkillFolderHashFromTree "resolves folder hash when filename or
// directory casing differs uniquely" (all four lookups).
#[test]
fn resolves_folder_hash_when_filename_or_directory_casing_differs_uniquely() {
    let tree = RepoTree {
        sha: "root-sha".to_string(),
        branch: "main".to_string(),
        tree: vec![
            TreeEntry {
                path: "logs-support".to_string(),
                ty: "tree".to_string(),
                sha: "folder-sha".to_string(),
                ..TreeEntry::default()
            },
            TreeEntry {
                path: "logs-support/skill.md".to_string(),
                ty: "blob".to_string(),
                sha: "blob-sha".to_string(),
                ..TreeEntry::default()
            },
        ],
    };

    assert_eq!(
        get_skill_folder_hash_from_tree(&tree, "logs-support/skill.md").as_deref(),
        Some("folder-sha")
    );
    assert_eq!(
        get_skill_folder_hash_from_tree(&tree, "logs-support/SKILL.md").as_deref(),
        Some("folder-sha")
    );
    assert_eq!(
        get_skill_folder_hash_from_tree(&tree, "Logs-Support/SKILL.md").as_deref(),
        Some("folder-sha")
    );
    assert_eq!(
        get_skill_folder_hash_from_tree(&tree, "skill.md").as_deref(),
        Some("root-sha")
    );
}

// upstream: getSkillFolderHashFromTree "returns null when multiple folders differ
// only by casing and none matches exactly" (ambiguous -> null; exact -> sha).
#[test]
fn returns_none_when_multiple_folders_differ_only_by_casing_and_none_matches_exactly() {
    let tree = RepoTree {
        sha: "root-sha".to_string(),
        branch: "main".to_string(),
        tree: vec![
            TreeEntry {
                path: "logs-support".to_string(),
                ty: "tree".to_string(),
                sha: "lower-sha".to_string(),
                ..TreeEntry::default()
            },
            TreeEntry {
                path: "Logs-Support".to_string(),
                ty: "tree".to_string(),
                sha: "title-sha".to_string(),
                ..TreeEntry::default()
            },
        ],
    };

    assert_eq!(
        get_skill_folder_hash_from_tree(&tree, "LOGS-SUPPORT/SKILL.md"),
        None
    );
    assert_eq!(
        get_skill_folder_hash_from_tree(&tree, "logs-support/SKILL.md").as_deref(),
        Some("lower-sha")
    );
}
