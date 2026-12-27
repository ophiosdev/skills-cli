//! Port of upstream #3075 `tests/update.test.ts` tree-tip cases
//! (frontmatter eligibility, internal filtering, candidate cap) as real
//! stub-server CLI tests.

mod common;

use common::*;
use skills::sources::blob::{get_skill_folder_hash_from_tree, RepoTree, TreeEntry};
use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;

fn git_blob_sha_of(content: &str) -> String {
    let mut child = std::process::Command::new("git")
        .args(["hash-object", "--stdin"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("spawn git hash-object");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(content.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn skill_md(name: &str, description: &str) -> String {
    format!("---\nname: {name}\ndescription: {description}\n---\n")
}

fn internal_md(name: &str, description: &str) -> String {
    format!("---\nname: {name}\nmetadata:\n  internal: true\ndescription: {description}\n---\n")
}

struct TipFixture {
    _root: tempfile::TempDir,
    home: PathBuf,
    project: PathBuf,
}

impl TipFixture {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("temp root");
        let root_path = root.path().to_path_buf();
        let home = root_path.join("home");
        let project = root_path.join("project");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        TipFixture {
            home,
            project,
            _root: root,
        }
    }

    fn env(&self, api_url: &str, raw_url: &str) -> HashMap<String, String> {
        env_of(&[
            ("HOME", self.home.to_str().unwrap()),
            ("USERPROFILE", self.home.to_str().unwrap()),
            (
                "XDG_STATE_HOME",
                &self.home.join(".local/state").to_string_lossy(),
            ),
            (
                "XDG_CONFIG_HOME",
                &self.home.join(".config").to_string_lossy(),
            ),
            ("GIT_CONFIG_NOSYSTEM", "1"),
            ("SKILLS_GITHUB_API_URL", api_url),
            ("SKILLS_RAW_URL", raw_url),
            ("SKILLS_GITHUB_RAW_URL", raw_url),
        ])
    }

    fn lock_path(&self) -> PathBuf {
        self.home.join(".local/state/skills/.skill-lock.json")
    }

    /// Write the lock with `skill-a` locked at the hash the fabricated tree
    /// yields for it, so the update itself is a no-op and only the tip prints.
    fn setup_tree(
        &self,
        paths: &[&str],
        contents: &HashMap<String, String>,
    ) -> (common::TestServer, common::TestServer) {
        let mut entries: Vec<TreeEntry> = Vec::new();
        let mut folder_dirs: Vec<String> = Vec::new();
        for (i, path) in paths.iter().enumerate() {
            entries.push(TreeEntry {
                path: path.to_string(),
                ty: "blob".to_string(),
                sha: contents
                    .get(*path)
                    .map(|content| git_blob_sha_of(content))
                    .unwrap_or_else(|| format!("{:040x}", i + 1)),
                size: None,
                mode: Some("100644".to_string()),
            });
            let mut dir = path.rsplit_once('/').map(|(parent, _)| parent.to_string());
            while let Some(parent) = dir {
                if !parent.is_empty() && !folder_dirs.contains(&parent) {
                    folder_dirs.push(parent.clone());
                }
                dir = parent
                    .rsplit_once('/')
                    .map(|(grandparent, _)| grandparent.to_string());
            }
        }
        for (j, dir) in folder_dirs.iter().enumerate() {
            entries.push(TreeEntry {
                path: dir.clone(),
                ty: "tree".to_string(),
                sha: format!("{:040x}", 9000 + j),
                size: None,
                mode: Some("040000".to_string()),
            });
        }
        let tree = RepoTree {
            sha: "rootsha".to_string(),
            branch: "main".to_string(),
            tree: entries,
        };
        let hash_a = get_skill_folder_hash_from_tree(&tree, "skills/skill-a/SKILL.md")
            .expect("skill-a hash from fabricated tree");

        write_file(
            &self.home.join(".agents/skills/skill-a/SKILL.md"),
            &contents["skills/skill-a/SKILL.md"],
        );
        write_file(
            &self.lock_path(),
            &serde_json::json!({
                "version": 3,
                "skills": {
                    "skill-a": {
                        "source": "owner/repo",
                        "sourceUrl": "https://github.com/owner/repo.git",
                        "sourceType": "github",
                        "skillPath": "skills/skill-a/SKILL.md",
                        "skillFolderHash": hash_a,
                    }
                }
            })
            .to_string(),
        );

        // Tree served to the CLI: the same entries the lock hash came from.
        let tree_json = serde_json::json!({
            "sha": "rootsha",
            "tree": tree.tree.iter().map(|entry| {
                serde_json::json!({
                    "path": entry.path,
                    "type": entry.ty,
                    "sha": entry.sha,
                    "mode": "100644",
                })
            }).collect::<Vec<_>>(),
        })
        .to_string();

        let api = common::TestServer::routes_with(move |_req| {
            Some(
                common::Resp::bytes(200, tree_json.clone().into_bytes())
                    .with_header("content-type", "application/json"),
            )
        });
        let contents = Arc::new(contents.clone());
        let raw = common::TestServer::routes_with(move |req| {
            contents
                .iter()
                .find(|(path, _)| req.path.ends_with(path.as_str()))
                .map(|(_, body)| common::Resp::bytes(200, body.as_bytes().to_vec()))
        });
        (api, raw)
    }

    fn run_update(&self, api: &common::TestServer, raw: &common::TestServer) -> CliResult {
        let env = self.env(&api.url, &raw.url);
        run_cli(
            &["update", "-g", "-y"],
            Some(&self.project),
            Some(&env),
            None,
            None,
        )
    }
}

#[test]
fn tree_tip_reads_candidates_omits_internal_unreadable_duplicates_keeps_public_agents_entries() {
    let fx = TipFixture::new();
    let mut contents: HashMap<String, String> = HashMap::new();
    let put = |contents: &mut HashMap<String, String>, path: &str, body: String| {
        contents.insert(path.to_string(), body);
    };
    put(
        &mut contents,
        "skills/skill-a/SKILL.md",
        skill_md("skill-a", "A"),
    );
    put(
        &mut contents,
        "skills/public-folder/SKILL.md",
        skill_md("public-skill", "Public"),
    );
    put(
        &mut contents,
        ".agents/skills/dev-copy/SKILL.md",
        internal_md("dev-copy", "Dev"),
    );
    put(
        &mut contents,
        ".agents/skills/agent-public/SKILL.md",
        skill_md("agent-public", "Agent public"),
    );
    put(
        &mut contents,
        "skills/dup-one/SKILL.md",
        skill_md("ambiguous-skill", "One"),
    );
    put(
        &mut contents,
        "skills/dup-two/SKILL.md",
        skill_md("Ambiguous Skill", "Two"),
    );
    put(
        &mut contents,
        ".agents/skills/internal-same-name/SKILL.md",
        internal_md("public-skill", "Internal same name"),
    );
    // skills/unreadable/SKILL.md intentionally absent: raw stub 404s it.

    let paths = [
        "skills/skill-a/SKILL.md",
        "skills/public-folder/SKILL.md",
        ".agents/skills/dev-copy/SKILL.md",
        ".agents/skills/agent-public/SKILL.md",
        "skills/unreadable/SKILL.md",
        "skills/dup-one/SKILL.md",
        "skills/dup-two/SKILL.md",
        ".agents/skills/internal-same-name/SKILL.md",
    ];
    let (api, raw) = fx.setup_tree(&paths, &contents);
    let result = fx.run_update(&api, &raw);
    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    let output = strip_ansi(&result.stdout);
    assert!(
        output.contains("2 new skills available from owner/repo: agent-public, public-skill"),
        "{output}"
    );
    assert!(!output.contains("dev-copy"), "{output}");
    assert!(!output.contains("unreadable"), "{output}");
    assert!(!output.contains("ambiguous-skill"), "{output}");
    assert!(!output.contains("Ambiguous Skill"), "{output}");
    assert!(
        !raw.recorded()
            .iter()
            .any(|r| r.path.ends_with("skills/skill-a/SKILL.md")),
        "locked path must not be fetched: {:?}",
        raw.recorded()
            .iter()
            .map(|r| r.path.clone())
            .collect::<Vec<_>>()
    );
}

#[test]
fn tree_tip_internal_root_not_suggested_public_root_named_nested_hidden() {
    // Internal root: no suggestion, nested locked skill stays quiet.
    let fx = TipFixture::new();
    let mut contents: HashMap<String, String> = HashMap::new();
    contents.insert("SKILL.md".to_string(), internal_md("internal-root", "Root"));
    contents.insert(
        "skills/skill-a/SKILL.md".to_string(),
        skill_md("skill-a", "A"),
    );
    let (api, raw) = fx.setup_tree(&["SKILL.md", "skills/skill-a/SKILL.md"], &contents);
    let result = fx.run_update(&api, &raw);
    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    let output = strip_ansi(&result.stdout);
    assert!(!output.contains("new skill available"), "{output}");
    assert!(!output.contains("internal-root"), "{output}");

    // Public root: declared name suggested, nested skills hidden.
    let fx = TipFixture::new();
    let mut contents: HashMap<String, String> = HashMap::new();
    contents.insert("SKILL.md".to_string(), skill_md("root-public", "Root"));
    contents.insert(
        "skills/skill-a/SKILL.md".to_string(),
        skill_md("skill-a", "A"),
    );
    contents.insert(
        "skills/nested/SKILL.md".to_string(),
        skill_md("nested", "Nested"),
    );
    let (api, raw) = fx.setup_tree(
        &[
            "SKILL.md",
            "skills/skill-a/SKILL.md",
            "skills/nested/SKILL.md",
        ],
        &contents,
    );
    let result = fx.run_update(&api, &raw);
    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    let output = strip_ansi(&result.stdout);
    assert!(
        output.contains("1 new skill available from owner/repo: root-public"),
        "{output}"
    );
    assert!(!output.contains("nested"), "{output}");
}

#[test]
fn tree_tip_caps_candidate_reads_at_twenty() {
    let fx = TipFixture::new();
    let mut contents: HashMap<String, String> = HashMap::new();
    contents.insert(
        "skills/skill-a/SKILL.md".to_string(),
        skill_md("skill-a", "A"),
    );
    let mut paths: Vec<String> = vec!["skills/skill-a/SKILL.md".to_string()];
    for i in 0..50 {
        let path = format!("skills/extra-{i}/SKILL.md");
        contents.insert(path.clone(), skill_md(&format!("extra-{i}"), "Extra"));
        paths.push(path);
    }
    let path_refs: Vec<&str> = paths.iter().map(|s| s.as_str()).collect();
    let (api, raw) = fx.setup_tree(&path_refs, &contents);
    let result = fx.run_update(&api, &raw);
    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    let output = strip_ansi(&result.stdout);
    // Names are sorted by the tip printer (deterministic order).
    assert!(
        output.contains(
            "20 new skills available from owner/repo: extra-0, extra-1, extra-10, extra-11, extra-12, and 15 more"
        ),
        "{output}"
    );
    assert_eq!(raw.recorded().len(), 20);
}
