mod common;
use common::*;
use serde_json::{json, Value};
use skills::commands::add::well_known::{get_pack_skill_pointer, PackSkillPointer};
use skills::sources::skills_sh::{collect_skills_sh_files, compute_skills_sh_tree_hash};
use skills::sources::wellknown::{WellKnownFileContent, WellKnownSkill, WellKnownSkillEntry};
use std::collections::{HashMap, HashSet};
use std::path::{Path, MAIN_SEPARATOR};

/// upstream `WellKnownSkill` carries description/content/installName/sourceUrl/
/// providerId/sourceIdentifier/files/indexEntry{...,files}. The Rust stub
/// narrows it to name/files/executables/index_entry; the pointer API only
/// reads `index_entry.source`, so fixtures set exactly that (plus the
/// stub's name/description). `indexEntry.files` has no stub field (gap).
fn pack_skill(source: Option<Value>) -> WellKnownSkill {
    WellKnownSkill {
        name: "stageshow".to_string(),
        index_entry: WellKnownSkillEntry {
            source,
            name: "stageshow".to_string(),
            description: "Faux product UI".to_string(),
            ..Default::default()
        },
        files: HashMap::from([(
            "SKILL.md".to_string(),
            WellKnownFileContent {
                content: "---\nname: stageshow\n---\n".to_string(),
                executable: false,
            },
        )]),
        executables: HashSet::new(),
    }
}

fn hash64() -> String {
    "a".repeat(64)
}

#[test]
fn reads_the_original_repo_for_public_pack_skills() {
    let hash = hash64();
    assert_eq!(hash.len(), 64);
    let skill = pack_skill(Some(json!({
        "repo": "benjitaylor/skills",
        "skill": "stageshow",
        "treeHash": hash,
    })));
    assert_eq!(
        get_pack_skill_pointer(&skill),
        Some(PackSkillPointer {
            repo: "benjitaylor/skills".to_string(),
            skill: "stageshow".to_string(),
            tree_hash: hash64(),
        })
    );
}

#[test]
fn treats_entries_without_a_pointer_as_copies() {
    assert_eq!(get_pack_skill_pointer(&pack_skill(None)), None);
    assert_eq!(
        get_pack_skill_pointer(&pack_skill(Some(json!("benjitaylor/skills")))),
        None
    );
    assert_eq!(
        get_pack_skill_pointer(&pack_skill(Some(json!({"repo": "benjitaylor/skills"})))),
        None
    );
    // Unpinned pointers (older packs) are installed from the pack's copy.
    assert_eq!(
        get_pack_skill_pointer(&pack_skill(Some(json!({
            "repo": "benjitaylor/skills",
            "skill": "stageshow",
        })))),
        None
    );
    assert_eq!(
        get_pack_skill_pointer(&pack_skill(Some(json!({
            "repo": "benjitaylor/skills",
            "skill": "stageshow",
            "treeHash": "abc",
        })))),
        None
    );
}

#[test]
fn rejects_pointers_that_are_not_plain_owner_repo_and_skill_ids() {
    let hash = hash64();
    for source in [
        json!({"repo": "https://evil.example/repo", "skill": "x"}),
        json!({"repo": "../etc/passwd", "skill": "x"}),
        json!({"repo": "owner/repo/extra", "skill": "x"}),
        json!({"repo": "owner/..", "skill": "x"}),
        json!({"repo": "owner/repo", "skill": "../x"}),
        json!({"repo": "owner/repo", "skill": "a/b"}),
        json!({"repo": "-flag/repo", "skill": "x"}),
    ] {
        let mut source = source;
        source["treeHash"] = json!(hash.clone());
        assert_eq!(
            get_pack_skill_pointer(&pack_skill(Some(source.clone()))),
            None,
            "source={source}"
        );
    }
}

#[test]
fn reads_text_files_only_skipping_symlinks_and_excluded_dirs() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path();
    write_file(&base.join("SKILL.md"), "---\nname: demo\n---\n");
    write_file(
        &base.join(format!("kit{MAIN_SEPARATOR}a.tsx")),
        "export const a = 1;",
    );
    std::fs::write(base.join("logo.png"), [0x89u8, 0x50]).unwrap();
    write_file(
        &base.join(format!("node_modules{MAIN_SEPARATOR}x.js")),
        "ignored",
    );
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        base.join(format!("kit{MAIN_SEPARATOR}a.tsx")),
        base.join("link.tsx"),
    )
    .unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_file(
        base.join(format!("kit{MAIN_SEPARATOR}a.tsx")),
        base.join("link.tsx"),
    )
    .unwrap();

    // upstream collectSkillsShFiles returns {path, contents}; the Rust stub returns
    // paths only (Vec<PathBuf>). Assert the same literal relative path set.
    let files = collect_skills_sh_files(Path::new(base));
    let mut paths: Vec<String> = files
        .iter()
        .map(|p| {
            p.strip_prefix(base)
                .unwrap_or(p.as_path())
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    paths.sort();
    assert_eq!(
        paths,
        vec!["SKILL.md".to_string(), format!("kit{MAIN_SEPARATOR}a.tsx")],
        "files={files:?}"
    );
}

#[test]
fn matches_the_leaderboard_implementation_lib_pack_tree_hash_ts() {
    // Vector produced by the leaderboard's computeTreeHash for the same files.
    let files: Vec<(String, String)> = vec![
        ("SKILL.md".to_string(), "---\nname: demo\n---\n".to_string()),
        ("kit/a.tsx".to_string(), "export const a = 1;".to_string()),
        ("é.md".to_string(), "ünï\u{0}code".to_string()),
    ];
    assert_eq!(
        compute_skills_sh_tree_hash(&files),
        "bdba12bbdf840b14d7670ebaa0585309bf922a4b0a070f220038cffbd90569cc"
    );
}

#[test]
fn distinguishes_trees_that_a_nul_joined_hash_cannot() {
    let single: Vec<(String, String)> = vec![("a.md".to_string(), "x\u{0}b.md\u{0}y".to_string())];
    let split: Vec<(String, String)> = vec![
        ("a.md".to_string(), "x".to_string()),
        ("b.md".to_string(), "y".to_string()),
    ];
    assert_ne!(
        compute_skills_sh_tree_hash(&single),
        compute_skills_sh_tree_hash(&split)
    );
}
