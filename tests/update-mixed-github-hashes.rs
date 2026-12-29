//! Port of upstream #3212 cases from `tests/update.test.ts` (mixed GitHub
//! hash formats) and `tests/update-global-agent.test.ts` (locked-path
//! recheck for symlink aliases / internal skills), as real-repo CLI tests
//! instead of upstream's mock-based ones.

mod common;

use common::*;
use skills::skills::hash::compute_skill_folder_hash;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

fn git(dir: &Path, home: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "protocol.file.allow=always",
        ])
        .args(args)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", home)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .current_dir(dir)
        .output()
        .expect("spawn git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn skill_md(name: &str, description: &str) -> String {
    format!("---\nname: {name}\ndescription: {description}\n---\n")
}

struct Fixture {
    _root: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
    project: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("temp root");
        let root_path = root.path().to_path_buf();
        let home = root_path.join("home");
        let project = root_path.join("project");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&project).unwrap();
        Fixture {
            root: root_path,
            home,
            project,
            _root: root,
        }
    }

    fn git(&self, dir: &Path, args: &[&str]) -> String {
        git(dir, &self.home, args)
    }

    fn make_repo(&self, name: &str, files: &[(&str, &str)]) -> PathBuf {
        let dir = self.root.join(name);
        fs::create_dir_all(&dir).unwrap();
        self.git(&dir, &["init", "-q", "-b", "main"]);
        for (path, content) in files {
            let file_path = dir.join(path);
            if let Some(parent) = file_path.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(&file_path, content).unwrap();
        }
        self.git(&dir, &["add", "."]);
        self.git(&dir, &["commit", "-q", "-m", name]);
        dir
    }

    fn env(&self, extra: &[(&str, &str)]) -> HashMap<String, String> {
        let mut map = HashMap::from([
            ("HOME".to_string(), self.home.to_string_lossy().into_owned()),
            (
                "USERPROFILE".to_string(),
                self.home.to_string_lossy().into_owned(),
            ),
            (
                "XDG_STATE_HOME".to_string(),
                self.home
                    .join(".local/state")
                    .to_string_lossy()
                    .into_owned(),
            ),
            (
                "XDG_CONFIG_HOME".to_string(),
                self.home.join(".config").to_string_lossy().into_owned(),
            ),
            ("GIT_CONFIG_NOSYSTEM".to_string(), "1".to_string()),
        ]);
        for (key, value) in extra {
            map.insert(key.to_string(), value.to_string());
        }
        map
    }

    fn lock_path(&self) -> PathBuf {
        self.home.join(".local/state/skills/.skill-lock.json")
    }

    fn write_lock(&self, skills: serde_json::Value) {
        write_file(
            &self.lock_path(),
            &serde_json::json!({ "version": 3, "skills": skills }).to_string(),
        );
    }

    fn read_lock(&self) -> serde_json::Value {
        serde_json::from_str(&fs::read_to_string(self.lock_path()).unwrap()).unwrap()
    }

    fn install_canonical(&self, name: &str, content: &str) {
        write_file(
            &self.home.join(format!(".agents/skills/{name}/SKILL.md")),
            content,
        );
    }

    fn run(&self, args: &[&str], extra_env: &[(&str, &str)]) -> CliResult {
        let env = self.env(extra_env);
        run_cli(args, Some(&self.project), Some(&env), None, None)
    }
}

#[test]
fn mixed_github_hash_formats_compare_and_heal_in_locked_formats() {
    let fx = Fixture::new();
    let root_v1 = skill_md("root", "Root");
    let a_content = skill_md("skill-a", "A");
    let b_v1 = skill_md("skill-b", "B");
    let catalog = fx.make_repo(
        "catalog",
        &[
            ("SKILL.md", &root_v1),
            ("skills/skill-a/SKILL.md", &a_content),
            ("skills/skill-b/SKILL.md", &b_v1),
        ],
    );
    let commit1 = fx.git(&catalog, &["rev-parse", "HEAD"]);
    let old_root_tree = fx.git(&catalog, &["rev-parse", "HEAD^{tree}"]);
    let tree_hash_a = fx.git(&catalog, &["rev-parse", "HEAD:skills/skill-a"]);

    fx.install_canonical("root", &root_v1);
    fx.install_canonical("skill-a", &a_content);
    fx.install_canonical("skill-b", &b_v1);
    let content_hash_b = compute_skill_folder_hash(&catalog.join("skills/skill-b")).unwrap();
    let source_url = file_url(&catalog);
    let entry = |skill_path: &str, hash: &str| {
        serde_json::json!({
            "source": "owner/repo",
            "sourceUrl": source_url,
            "sourceType": "github",
            "skillPath": skill_path,
            "skillFolderHash": hash,
        })
    };
    fx.write_lock(serde_json::json!({
        "root": entry("SKILL.md", &commit1),
        "skill-a": entry("skills\\Skill-A\\SKILL.md", &tree_hash_a),
        "skill-b": entry("skills/skill-b/SKILL.md", &content_hash_b),
    }));
    let lock_before = fs::read_to_string(fx.lock_path()).unwrap();

    // Phase 1: check reports nothing and writes nothing (casing heal is
    // suppressed in check mode, mixed hashes compare in locked formats).
    let check = fx.run(&["check", "-g"], &[]);
    assert_eq!(
        check.exit_code, 0,
        "stdout={} stderr={}",
        check.stdout, check.stderr
    );
    assert!(
        !check.stdout.contains("has an update"),
        "stdout={} stderr={}",
        check.stdout,
        check.stderr
    );
    assert_eq!(fs::read_to_string(fx.lock_path()).unwrap(), lock_before);

    // Phase 2: bump root + skill-b upstream; update applies both and heals
    // skill-a's locked path casing without reinstalling it.
    let root_v2 = skill_md("root", "Root v2");
    let b_v2 = skill_md("skill-b", "B v2");
    fs::write(catalog.join("SKILL.md"), &root_v2).unwrap();
    fs::write(catalog.join("skills/skill-b/SKILL.md"), &b_v2).unwrap();
    fx.git(&catalog, &["add", "."]);
    fx.git(&catalog, &["commit", "-q", "-m", "v2"]);
    let commit2 = fx.git(&catalog, &["rev-parse", "HEAD"]);

    // Apply re-fetches via the canonical https://github.com/owner/repo.git
    // URL; redirect it onto the local catalog (insteadOf pattern from
    // tests/update.rs) and stub the blob API to 404 so it clones.
    let api404 = common::TestServer::routes();
    let instead_key = format!("url.{source_url}.insteadOf");
    let update = fx.run(
        &["update", "-g", "-y"],
        &[
            ("GIT_CONFIG_COUNT", "1"),
            ("GIT_CONFIG_KEY_0", &instead_key),
            ("GIT_CONFIG_VALUE_0", "https://github.com/owner/repo.git"),
            ("SKILLS_GITHUB_API_URL", &api404.url),
        ],
    );
    assert_eq!(
        update.exit_code, 0,
        "phase2 stdout={} stderr={}",
        update.stdout, update.stderr
    );
    assert_stdout_contains(&update, "Updated root");
    assert_stdout_contains(&update, "Updated skill-b");
    assert!(
        !update.stdout.contains("Updated skill-a"),
        "{}",
        update.stdout
    );

    let lock = fx.read_lock();
    assert_eq!(lock["skills"]["root"]["skillFolderHash"], commit2);
    assert_eq!(
        lock["skills"]["skill-a"]["skillPath"],
        "skills/skill-a/SKILL.md"
    );
    assert_eq!(lock["skills"]["skill-a"]["skillFolderHash"], tree_hash_a);
    let expected_b_hash = compute_skill_folder_hash(&catalog.join("skills/skill-b")).unwrap();
    assert_eq!(
        lock["skills"]["skill-b"]["skillFolderHash"],
        expected_b_hash
    );

    // Phase 3: named root check with the Trees API down falls back to clone
    // and preserves the root commit hash.
    let named = fx.run(
        &["check", "-g", "root"],
        &[("SKILLS_GITHUB_API_URL", "http://127.0.0.1:1")],
    );
    assert_eq!(
        named.exit_code, 0,
        "phase3 stdout={} stderr={}",
        named.stdout, named.stderr
    );
    assert!(
        !named.stdout.contains("has an update"),
        "stdout={} stderr={}",
        named.stdout,
        named.stderr
    );

    // Phase 4: root lock holding the old tree SHA is rechecked through the
    // Trees API (needsRootTree clone) and reported outdated.
    let mut lock = fx.read_lock();
    lock["skills"]["root"]["skillFolderHash"] = serde_json::Value::String(old_root_tree.clone());
    lock["skills"]["root"]["commit"] = serde_json::Value::String(commit1.clone());
    fx.write_lock(lock["skills"].clone());

    let tree_json = {
        let mut tree_entries = Vec::new();
        for line in fx.git(&catalog, &["ls-tree", "-r", "HEAD"]).lines() {
            // "<mode> blob <sha>\t<path>"
            let Some((meta, path)) = line.split_once('\t') else {
                continue;
            };
            let sha = meta.split_whitespace().nth(2).unwrap_or("").to_string();
            tree_entries.push(serde_json::json!({ "path": path, "type": "blob", "sha": sha }));
        }
        serde_json::json!({ "sha": commit2, "tree": tree_entries }).to_string()
    };
    let body = tree_json.into_bytes();
    let server = common::TestServer::routes_with(move |_req| {
        Some(common::Resp::bytes(200, body.clone()).with_header("content-type", "application/json"))
    });
    let api_url = server.url.clone();
    let api_check = fx.run(
        &["check", "-g", "root"],
        &[("SKILLS_GITHUB_API_URL", &api_url)],
    );
    assert_eq!(
        api_check.exit_code, 1,
        "phase4 stdout={} stderr={}",
        api_check.stdout, api_check.stderr
    );
    assert!(
        api_check.stdout.contains("has an update"),
        "stdout={} stderr={}",
        api_check.stdout,
        api_check.stderr
    );
}

#[test]
fn recognizes_both_github_root_hashes_across_fallback_discovery_and_api_recovery() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    let fx = Fixture::new();
    let scope_v1 = skill_md("scope-skill", "Scope");
    let logs_content = skill_md("logs-support", "Scope");
    let catalog = fx.make_repo(
        "catalog",
        &[
            ("SKILL.md", &scope_v1),
            ("logs-support/SKILL.md", &logs_content),
        ],
    );
    let sha = fx.git(&catalog, &["rev-parse", "HEAD"]);
    let root_tree = fx.git(&catalog, &["rev-parse", "HEAD^{tree}"]);
    let logs_tree = fx.git(&catalog, &["rev-parse", "HEAD:logs-support"]);
    fx.install_canonical("scope-skill", &scope_v1);
    fx.install_canonical("logs-support", &logs_content);

    let tree_json = {
        let mut entries = Vec::new();
        for line in fx.git(&catalog, &["ls-tree", "-r", "-t", "HEAD"]).lines() {
            let Some((meta, path)) = line.split_once('\t') else {
                continue;
            };
            let mut parts = meta.split_whitespace();
            let _mode = parts.next().unwrap_or("");
            let ty = parts.next().unwrap_or("").to_string();
            let entry_sha = parts.next().unwrap_or("").to_string();
            entries.push(serde_json::json!({ "path": path, "type": ty, "sha": entry_sha }));
        }
        serde_json::json!({ "sha": sha, "tree": entries }).to_string()
    };
    let available = Arc::new(AtomicBool::new(false));
    let server = {
        let available = available.clone();
        let body = tree_json.clone().into_bytes();
        common::TestServer::routes_with(move |_req| {
            if available.load(Ordering::SeqCst) {
                Some(
                    common::Resp::bytes(200, body.clone())
                        .with_header("content-type", "application/json"),
                )
            } else {
                Some(common::Resp::bytes(503, Vec::new()))
            }
        })
    };
    let source_url = "https://github.com/example/catalog.git";
    let instead_key = format!("url.{}.insteadOf", file_url(&catalog));
    let offline_url = file_url(&fx.root.join("offline"));

    let runs = |fx: &Fixture, args: &[&str], instead_value: &str| {
        fx.run(
            args,
            &[
                ("SKILLS_GITHUB_API_URL", &server.url),
                ("GIT_CONFIG_COUNT", "1"),
                ("GIT_CONFIG_KEY_0", &instead_key),
                ("GIT_CONFIG_VALUE_0", instead_value),
            ],
        )
    };
    let lock_root = |fx: &Fixture, hash: &str, commit: Option<&str>| {
        let mut lock = if fx.lock_path().exists() {
            fx.read_lock()
        } else {
            serde_json::json!({ "version": 3, "skills": {} })
        };
        let mut entry = serde_json::json!({
            "source": "example/catalog",
            "sourceUrl": source_url,
            "sourceType": "github",
            "skillPath": "SKILL.md",
            "skillFolderHash": hash,
        });
        if let Some(commit) = commit {
            entry["commit"] = serde_json::Value::String(commit.to_string());
        }
        lock["skills"]["scope-skill"] = entry;
        fx.write_lock(lock["skills"].clone());
    };
    let assert_no_update = |result: &CliResult, phase: &str| {
        assert_eq!(
            result.exit_code, 0,
            "{phase} stdout={} stderr={}",
            result.stdout, result.stderr
        );
        assert!(
            !result.stdout.contains("has an update") && !result.stdout.contains("Updated"),
            "{phase} stdout={} stderr={}",
            result.stdout,
            result.stderr
        );
    };

    // API down: clone fallback recognizes the root commit hash.
    lock_root(&fx, &sha, None);
    assert_no_update(&runs(&fx, &["check", "-g"], source_url), "fallback-check");

    // Discovery mode (API up but tree path disabled by discover) clones too.
    available.store(true, Ordering::SeqCst);
    assert_no_update(
        &runs(&fx, &["update", "-g", "-y", "--discover"], source_url),
        "discover",
    );

    // Root locked to the tree SHA: needsRootTree clone verifies it; sibling
    // casing is healed by a non-check update without reinstalling anything.
    lock_root(&fx, &root_tree, None);
    {
        let mut lock = fx.read_lock();
        lock["skills"]["logs-support"] = serde_json::json!({
            "source": "example/catalog",
            "sourceUrl": source_url,
            "sourceType": "github",
            "skillPath": "Logs-Support/SKILL.md",
            "skillFolderHash": logs_tree,
        });
        fx.write_lock(lock["skills"].clone());
    }
    assert_no_update(&runs(&fx, &["check", "-g"], source_url), "tree-check");
    assert_no_update(
        &runs(&fx, &["update", "-g", "-y"], source_url),
        "tree-update",
    );
    assert_eq!(
        fx.read_lock()["skills"]["logs-support"]["skillPath"],
        "logs-support/SKILL.md"
    );

    // Matching commit field: no clone needed at all (insteadOf → offline).
    lock_root(&fx, &root_tree, Some(&sha));
    assert_no_update(&runs(&fx, &["check", "-g"], &offline_url), "offline-check");
    assert_no_update(
        &runs(&fx, &["update", "-g", "-y"], &offline_url),
        "offline-update",
    );
    assert_eq!(
        fx.read_lock()["skills"]["scope-skill"]["skillFolderHash"],
        root_tree
    );

    // Real change with API down: update applies and records the new commit.
    available.store(false, Ordering::SeqCst);
    let scope_v2 = skill_md("scope-skill", "Scope v2");
    fs::write(catalog.join("SKILL.md"), &scope_v2).unwrap();
    fx.git(&catalog, &["add", "."]);
    fx.git(&catalog, &["commit", "-q", "-m", "v2"]);
    let next = fx.git(&catalog, &["rev-parse", "HEAD"]);
    let applied = runs(&fx, &["update", "-g", "-y"], source_url);
    assert_eq!(
        applied.exit_code, 0,
        "apply stdout={} stderr={}",
        applied.stdout, applied.stderr
    );
    assert_stdout_contains(&applied, "Updated scope-skill");
    assert_eq!(
        fx.read_lock()["skills"]["scope-skill"]["skillFolderHash"],
        next
    );
    assert_no_update(
        &runs(&fx, &["check", "-g"], source_url),
        "post-update-check",
    );
}

#[cfg(unix)]
#[test]
fn keeps_locked_folder_when_root_aliases_its_skill_md() {
    let fx = Fixture::new();
    let content = skill_md("scope-skill", "Scope");
    let catalog = fx.make_repo("catalog", &[("skills/scope-skill/SKILL.md", &content)]);
    std::os::unix::fs::symlink("skills/scope-skill/SKILL.md", catalog.join("SKILL.md")).unwrap();
    fx.git(&catalog, &["add", "-A"]);
    fx.git(&catalog, &["commit", "-q", "-m", "root alias"]);

    fx.install_canonical("scope-skill", &content);
    let hash = compute_skill_folder_hash(&catalog.join("skills/scope-skill")).unwrap();
    fx.write_lock(serde_json::json!({
        "scope-skill": {
            "source": "example/catalog",
            "sourceUrl": file_url(&catalog),
            "sourceType": "github",
            "skillPath": "skills/scope-skill/SKILL.md",
            "skillFolderHash": hash,
        }
    }));

    let result = fx.run(&["check", "-g"], &[]);
    assert_ok(&result);
    assert!(
        !result.stdout.contains("has an update"),
        "stdout={} stderr={}",
        result.stdout,
        result.stderr
    );
    assert!(fx.home.join(".agents/skills/scope-skill/SKILL.md").exists());
}

#[test]
fn reports_changes_to_explicitly_installed_internal_skills() {
    let fx = Fixture::new();
    let internal = |body: &str| {
        format!(
            "---\nname: scope-skill\nmetadata:\n  internal: true\ndescription: Scope\n---\n\n# {body}\n"
        )
    };
    let v1 = internal("v1");
    let v2 = internal("v2");
    let catalog = fx.make_repo("catalog", &[("skills/scope-skill/SKILL.md", &v2)]);

    fx.install_canonical("scope-skill", &v1);
    let installed_dir = fx.home.join(".agents/skills/scope-skill");
    let hash = compute_skill_folder_hash(&installed_dir).unwrap();
    fx.write_lock(serde_json::json!({
        "scope-skill": {
            "source": "example/catalog",
            "sourceUrl": file_url(&catalog),
            "sourceType": "github",
            "skillPath": "skills/scope-skill/SKILL.md",
            "skillFolderHash": hash,
        }
    }));

    let result = fx.run(&["check", "-g"], &[("INSTALL_INTERNAL_SKILLS", "0")]);
    // `check` exits 1 when updates are available.
    assert_eq!(
        result.exit_code, 1,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(
        result.stdout.contains("scope-skill") && result.stdout.contains("has an update"),
        "stdout={} stderr={}",
        result.stdout,
        result.stderr
    );
}

#[test]
fn syncs_plugin_groups_from_the_source_tree_when_skill_files_are_unchanged() {
    let fx = Fixture::new();
    let names = ["added", "renamed", "current", "removed", "copied"];
    let contents: Vec<(String, String)> = names
        .iter()
        .map(|name| (format!("skills/{name}/SKILL.md"), skill_md(name, name)))
        // `other/removed` shares a folder name with a locked skill, `other/mirror` a skill name.
        .chain([
            ("other/removed/SKILL.md".into(), skill_md("unrelated", "u")),
            ("other/mirror/SKILL.md".into(), skill_md("copied", "m")),
        ])
        .collect();
    let files: Vec<(&str, &str)> = contents
        .iter()
        .map(|(path, content)| (path.as_str(), content.as_str()))
        .collect();
    let catalog = fx.make_repo("catalog", &files);

    let entry = |name: &str, plugin: Option<&str>| {
        fx.install_canonical(name, &skill_md(name, name));
        let mut entry = serde_json::json!({
            "source": "owner/repo",
            "sourceUrl": "https://github.com/owner/repo.git",
            "sourceType": "github",
            "skillPath": format!("skills/{name}/SKILL.md"),
            "skillFolderHash": fx.git(&catalog, &["rev-parse", &format!("HEAD:skills/{name}")]),
            "installedAt": "", "updatedAt": "",
        });
        if let Some(plugin) = plugin {
            entry["pluginName"] = plugin.into();
        }
        entry
    };
    fx.write_lock(serde_json::json!({
        "added": entry("added", None),
        "renamed": entry("renamed", Some("old-name")),
        "current": entry("current", Some("demo")),
        "removed": entry("removed", Some("demo")),
        "copied": entry("copied", Some("demo")),
    }));

    // Serves the Trees API and raw files from the catalog's working tree and index.
    let publish = |manifest_path: &str, manifest: &str| {
        let _ = fs::remove_dir_all(catalog.join(".claude-plugin"));
        write_file(&catalog.join(manifest_path), manifest);
        fx.git(&catalog, &["add", "-A"]);
        fx.git(
            &catalog,
            &["commit", "-q", "--allow-empty", "-m", "manifest"],
        );
        let tree: Vec<serde_json::Value> = fx
            .git(&catalog, &["ls-tree", "-r", "-t", "HEAD"])
            .lines()
            .filter_map(|line| {
                let (meta, path) = line.split_once('\t')?;
                let meta: Vec<&str> = meta.split_whitespace().collect();
                Some(serde_json::json!({
                    "mode": meta[0], "type": meta[1], "sha": meta[2], "path": path,
                }))
            })
            .collect();
        let body = serde_json::json!({
            "sha": fx.git(&catalog, &["rev-parse", "HEAD"]), "tree": tree,
        });
        let root = catalog.clone();
        common::TestServer::routes_with(move |req| {
            use common::Resp;
            if req.path.contains("/git/trees/") {
                return Some(Resp::json(200, body.clone()));
            }
            let (_, path) = req.path.split_once("/owner/repo/HEAD/")?;
            Some(Resp::text(200, &fs::read_to_string(root.join(path)).ok()?))
        })
    };
    let run = |server: &common::TestServer, args: &[&str]| {
        let result = fx.run(
            args,
            &[
                ("SKILLS_GITHUB_API_URL", &server.url),
                ("SKILLS_RAW_URL", &server.url),
                ("SKILLS_DOWNLOAD_URL", &server.url),
            ],
        );
        assert_ok_both(&result);
        assert_output_not_contains(&result, "via Git clone");
    };
    let groups = || {
        let lock = fx.read_lock();
        names.map(|name| {
            lock["skills"][name]["pluginName"]
                .as_str()
                .map(str::to_string)
        })
    };

    let manifest = serde_json::json!({ "name": "demo", "skills": [
        "./skills/added", "./skills/renamed", "./skills/current",
        "./other/removed", "./other/mirror", "./../skills/removed",
    ]})
    .to_string();
    let server = publish(".claude-plugin/plugin.json", &manifest);
    // `check` neither reads manifests nor writes the lock.
    let before = fx.read_lock();
    run(&server, &["check", "-g"]);
    assert!(!server.paths().iter().any(|p| p.contains("plugin.json")));
    assert_eq!(fx.read_lock(), before);

    run(&server, &["update", "-g", "-y"]);
    let synced = [Some("demo"), Some("demo"), Some("demo"), None, Some("demo")]
        .map(|group| group.map(str::to_string));
    assert_eq!(groups(), synced);

    // Groups stay as they are when a manifest exists but cannot be read or is malformed.
    for (path, content) in [
        (".claude-plugin/plugin.json", r#"{ "name": "demo", }"#),
        (
            ".claude-plugin/plugin.json",
            r#"{"name":"demo","skills":[1]}"#,
        ),
        (".claude-plugin", "elsewhere"),
    ] {
        let server = publish(path, content);
        run(&server, &["update", "-g", "-y"]);
        assert_eq!(groups(), synced, "{path} {content}");
        let _ = fs::remove_file(catalog.join(".claude-plugin"));
    }

    // Without a manifest every group is gone.
    let server = publish("README.md", "no plugins");
    run(&server, &["update", "-g", "-y"]);
    assert_eq!(groups(), [None, None, None, None, None]);
}
