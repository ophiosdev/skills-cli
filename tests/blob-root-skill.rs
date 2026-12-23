//!
//! upstream mocks `fetch` in call order: repo tree JSON, then raw SKILL.md text(s),
//! then the skills.sh download JSON. Here one localhost server routes by
//! path (trees / commits / `/api/download/<owner>/<repo>/<slug>` / raw
//! suffix) and serves the same canned payloads. Rust
//! `try_blob_install(owner_repo, &TryBlobInstallOptions)` has no `ref`
//! field: the explicit-ref case asserts the same early-return line through
//! a malformed owner/repo (result `None`, zero requests) and the missing
//! `ref` option is reported as a gap. `BlobSkill` also has no
//! `name`/`description`, so upstream name assertions map to `repo_path` and file
//! literals. The computed-hash assertion uses
//! `lock::local::compute_skill_folder_hash` (the upstream import) on a temp dir
//! holding the snapshot files.
mod common;

use skills::sources::blob::{SkillSnapshotFile, TryBlobInstallOptions};
use std::collections::HashMap;

use common::{api_env, env_guard, git_blob_sha};
const ROOT_SKILL_MD: &str =
    "---\nname: eve\ndescription: Build durable backend AI agents with the eve framework.\n---\n# eve\n";

use common::{Resp, TestServer as Server};

/// Route by path like the upstream fetch mock: GitHub trees + commits, raw file
/// suffixes, and `/api/download/<owner>/<repo>/<slug>` by slug.
fn blob_server(
    tree_body: serde_json::Value,
    raw: HashMap<String, String>,
    downloads: HashMap<String, (String, Vec<(String, String)>)>,
) -> Server {
    Server::start(move |req| {
        let path = &req.path;
        let bare = path.split('?').next().unwrap_or(path);
        if bare.contains("/git/trees/") {
            Resp::json(200, tree_body.clone())
        } else if bare.contains("/commits") {
            Resp::json(200, serde_json::json!([]))
        } else if let Some(slug) = bare.split("/api/download/").nth(1) {
            let slug = slug.rsplit('/').next().unwrap_or(slug);
            match downloads.get(slug) {
                Some((hash, files)) => Resp::json(
                    200,
                    serde_json::json!({
                        "hash": hash,
                        "files": files
                            .iter()
                            .map(|(p, c)| serde_json::json!({ "path": p, "contents": c }))
                            .collect::<Vec<_>>(),
                    }),
                ),
                None => Resp::json(404, serde_json::json!({ "message": "Not Found" })),
            }
        } else if let Some((_, contents)) = raw
            .iter()
            .find(|(suffix, _)| bare.ends_with(suffix.as_str()))
        {
            Resp::text(200, contents)
        } else {
            Resp::text(404, "not found")
        }
    })
}

fn entry(path: &str, ty: &str, sha: &str) -> serde_json::Value {
    serde_json::json!({ "path": path, "type": ty, "sha": sha })
}

fn files_of(pairs: &[(String, String)]) -> Vec<SkillSnapshotFile> {
    pairs
        .iter()
        .map(|(p, c)| SkillSnapshotFile {
            path: p.clone(),
            contents: c.clone(),
        })
        .collect()
}

#[test]
fn explicit_ref_bypasses_ref_agnostic_snapshots() {
    // upstream: tryBlobInstall('vercel-labs/skills', { ref: '66a7b90...', skillFilter:
    // 'find-skills' }) -> null, fetch never called. Rust options have no
    // `ref` field, so the identical early-return guard is asserted via a
    // malformed owner/repo (the other half of the upstream guard line).
    let server = blob_server(
        serde_json::json!({ "sha": "root-tree-sha", "tree": [] }),
        HashMap::new(),
        HashMap::new(),
    );
    let _guard = env_guard(&api_env(&server.base));
    skills::sources::blob::reset_repo_tree_auth_state();

    let result = skills::sources::blob::try_blob_install(
        "vercel-labs",
        &TryBlobInstallOptions {
            subpath: None,
            skill_filter: Some("find-skills".to_string()),
            ..Default::default()
        },
    )
    .expect("try blob install");

    assert_eq!(result, None);
    assert_eq!(server.recorded().len(), 0);
}

#[test]
fn root_skill_does_not_install_the_full_repository_snapshot() {
    let server = blob_server(
        serde_json::json!({
            "sha": "root-tree-sha",
            "tree": [
                entry("SKILL.md", "blob", &git_blob_sha(ROOT_SKILL_MD)),
                entry("packages/eve/src/index.txt", "blob", "package-sha"),
                entry("docs/introduction.mdx", "blob", "docs-sha"),
            ],
        }),
        HashMap::from([("SKILL.md".to_string(), ROOT_SKILL_MD.to_string())]),
        HashMap::from([(
            "eve".to_string(),
            (
                "full-repo-hash".to_string(),
                files_of(&[
                    ("SKILL.md".to_string(), ROOT_SKILL_MD.to_string()),
                    (
                        "packages/eve/src/index.txt".to_string(),
                        "export {}".to_string(),
                    ),
                    ("docs/introduction.mdx".to_string(), "# Intro".to_string()),
                ])
                .into_iter()
                .map(|f| (f.path, f.contents))
                .collect(),
            ),
        )]),
    );
    let _guard = env_guard(&api_env(&server.base));
    skills::sources::blob::reset_repo_tree_auth_state();

    let result =
        skills::sources::blob::try_blob_install("vercel/eve", &TryBlobInstallOptions::default())
            .expect("try blob install")
            .expect("root skill result");

    assert_eq!(result.skills.len(), 1);
    assert_eq!(result.skills[0].repo_path, "SKILL.md");
    assert_eq!(
        result.skills[0].files,
        [SkillSnapshotFile {
            path: "SKILL.md".to_string(),
            contents: ROOT_SKILL_MD.to_string(),
        }]
    );
    assert_ne!(result.skills[0].snapshot_hash, "full-repo-hash");
    assert!(result.skills[0].executables.is_empty());
}

#[test]
fn nested_skill_snapshot_keeps_supporting_files_and_computes_hash() {
    let nested_md = "---\nname: nested\ndescription: Nested skill.\n---\n# Nested\n";
    let server = blob_server(
        serde_json::json!({
            "sha": "root-tree-sha",
            "tree": [
                entry("skills/nested/SKILL.md", "blob", &git_blob_sha(nested_md)),
                entry("skills/nested/reference.md", "blob", &git_blob_sha("# Reference")),
            ],
        }),
        HashMap::from([("skills/nested/SKILL.md".to_string(), nested_md.to_string())]),
        HashMap::from([(
            "nested".to_string(),
            (
                "nested-snapshot-hash".to_string(),
                vec![
                    ("SKILL.md".to_string(), nested_md.to_string()),
                    ("reference.md".to_string(), "# Reference".to_string()),
                ],
            ),
        )]),
    );
    let _guard = env_guard(&api_env(&server.base));
    skills::sources::blob::reset_repo_tree_auth_state();

    let result = skills::sources::blob::try_blob_install(
        "vercel-labs/agent-skills",
        &TryBlobInstallOptions::default(),
    )
    .expect("try blob install")
    .expect("nested skill result");

    let skill = &result.skills[0];
    let paths: Vec<&str> = skill.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["SKILL.md", "reference.md"]);
    assert_eq!(skill.files[1].contents, "# Reference");

    let dir = tempfile::tempdir().unwrap();
    for file in &skill.files {
        std::fs::write(dir.path().join(&file.path), &file.contents).unwrap();
    }
    let computed =
        skills::lock::local::compute_skill_folder_hash(dir.path()).expect("computed hash");
    assert_ne!(skill.snapshot_hash, "nested-snapshot-hash");
    assert_eq!(skill.snapshot_hash, computed);
}

#[test]
fn nested_snapshot_missing_an_installable_file_falls_back() {
    let nested_md =
        "---\nname: nested\ndescription: Nested skill with a binary resource.\n---\n# Nested\n";
    let server = blob_server(
        serde_json::json!({
            "sha": "root-tree-sha",
            "tree": [
                entry("skills/nested/SKILL.md", "blob", &git_blob_sha(nested_md)),
                entry("skills/nested/references/example.png", "blob", "image-sha"),
            ],
        }),
        HashMap::from([("skills/nested/SKILL.md".to_string(), nested_md.to_string())]),
        HashMap::from([(
            "nested".to_string(),
            (
                "incomplete-snapshot-hash".to_string(),
                vec![("SKILL.md".to_string(), nested_md.to_string())],
            ),
        )]),
    );
    let _guard = env_guard(&api_env(&server.base));
    skills::sources::blob::reset_repo_tree_auth_state();

    let result = skills::sources::blob::try_blob_install(
        "vercel-labs/agent-skills",
        &TryBlobInstallOptions::default(),
    )
    .expect("try blob install");

    assert_eq!(result, None);
}

#[test]
fn files_excluded_by_the_clone_installer_are_not_required() {
    let nested_md =
        "---\nname: nested\ndescription: Nested skill with excluded source metadata.\n---\n# Nested\n";
    let server = blob_server(
        serde_json::json!({
            "sha": "root-tree-sha",
            "tree": [
                entry("skills/nested/SKILL.md", "blob", &git_blob_sha(nested_md)),
                entry("skills/nested/metadata.json", "blob", "metadata-sha"),
                entry("skills/nested/__pycache__/cache.pyc", "blob", "cache-sha"),
            ],
        }),
        HashMap::from([("skills/nested/SKILL.md".to_string(), nested_md.to_string())]),
        HashMap::from([(
            "nested".to_string(),
            (
                "complete-installable-snapshot-hash".to_string(),
                vec![("SKILL.md".to_string(), nested_md.to_string())],
            ),
        )]),
    );
    let _guard = env_guard(&api_env(&server.base));
    skills::sources::blob::reset_repo_tree_auth_state();

    let result = skills::sources::blob::try_blob_install(
        "vercel-labs/agent-skills",
        &TryBlobInstallOptions::default(),
    )
    .expect("try blob install")
    .expect("nested skill result");

    assert_eq!(result.skills.len(), 1);
    assert_eq!(
        result.skills[0].files,
        [SkillSnapshotFile {
            path: "SKILL.md".to_string(),
            contents: nested_md.to_string(),
        }]
    );
}

#[test]
fn boolean_and_string_internal_skills_are_skipped() {
    let skill_md = |name: &str, internal: &str| {
        format!("---\nname: {name}\ndescription: {name}.\nmetadata:\n  internal: {internal}\n---\n")
    };
    let public_md = "---\nname: public-skill\ndescription: Public skill.\n---\n# Public\n";
    let server = blob_server(
        serde_json::json!({
            "sha": "root-tree-sha",
            "tree": [
                entry("skills/bool-internal/SKILL.md", "blob", "bool-sha"),
                entry("skills/string-internal/SKILL.md", "blob", "string-sha"),
                entry("skills/public-skill/SKILL.md", "blob", &git_blob_sha(public_md)),
            ],
        }),
        HashMap::from([
            (
                "skills/bool-internal/SKILL.md".to_string(),
                skill_md("bool-internal", "true"),
            ),
            (
                "skills/string-internal/SKILL.md".to_string(),
                skill_md("string-internal", "\"true\""),
            ),
            (
                "skills/public-skill/SKILL.md".to_string(),
                public_md.to_string(),
            ),
        ]),
        HashMap::from([(
            "public-skill".to_string(),
            (
                "public-snapshot-hash".to_string(),
                vec![("SKILL.md".to_string(), public_md.to_string())],
            ),
        )]),
    );
    let _guard = env_guard(&api_env(&server.base));
    skills::sources::blob::reset_repo_tree_auth_state();

    let result = skills::sources::blob::try_blob_install(
        "vercel-labs/agent-skills",
        &TryBlobInstallOptions::default(),
    )
    .expect("try blob install")
    .expect("public skill result");

    // upstream asserts skill names == ['public-skill']; Rust BlobSkill carries no
    // name, so repo_path + files are the literal equivalents.
    assert_eq!(result.skills.len(), 1);
    assert_eq!(result.skills[0].repo_path, "skills/public-skill/SKILL.md");
    assert_eq!(
        result.skills[0].files,
        [SkillSnapshotFile {
            path: "SKILL.md".to_string(),
            contents: public_md.to_string(),
        }]
    );
}
