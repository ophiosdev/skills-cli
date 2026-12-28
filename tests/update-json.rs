//! Port of upstream #3220 `tests/update.test.ts` update `--json` cases as
//! real stub-server CLI tests.

mod common;

use common::*;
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
            "commit.gpgsign=false",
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
    catalog: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("temp root");
        let root_path = root.path().to_path_buf();
        let home = root_path.join("home");
        let project = root_path.join("project");
        let catalog = root_path.join("catalog");
        for dir in [&home, &project, &catalog] {
            fs::create_dir_all(dir).unwrap();
        }
        Fixture {
            root: root_path,
            home,
            project,
            catalog,
            _root: root,
        }
    }

    fn git(&self, dir: &Path, args: &[&str]) -> String {
        git(dir, &self.home, args)
    }

    fn make_catalog(&self, files: &[(&str, &str)]) {
        self.git(&self.catalog, &["init", "-q", "-b", "main"]);
        for (path, content) in files {
            let file_path = self.catalog.join(path);
            if let Some(parent) = file_path.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(&file_path, content).unwrap();
        }
        self.git(&self.catalog, &["add", "."]);
        self.git(&self.catalog, &["commit", "-q", "-m", "catalog"]);
    }

    fn env(&self, api_url: &str, instead_target: &str) -> HashMap<String, String> {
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
            ("GIT_CONFIG_COUNT", "1"),
            (
                "GIT_CONFIG_KEY_0",
                &format!("url.{instead_target}.insteadOf"),
            ),
            ("GIT_CONFIG_VALUE_0", "https://github.com/owner/repo.git"),
        ])
    }

    fn run(&self, args: &[&str], api_url: &str, instead_target: &str) -> CliResult {
        let env = self.env(api_url, instead_target);
        run_cli(args, Some(&self.project), Some(&env), None, None)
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

    fn install_canonical(&self, name: &str, content: &str) {
        write_file(
            &self.home.join(format!(".agents/skills/{name}/SKILL.md")),
            content,
        );
    }
}

fn parse_stdout_json(result: &CliResult) -> serde_json::Value {
    serde_json::from_str(&result.stdout).unwrap_or_else(|e| {
        panic!(
            "stdout is not pure JSON ({e}):\nstdout={} stderr={}",
            result.stdout, result.stderr
        )
    })
}

#[test]
fn json_entries_up_to_date_skipped_and_updated() {
    let fx = Fixture::new();
    let a_content = skill_md("skill-a", "A");
    let c_v2 = skill_md("skill-c", "C v2");
    fx.make_catalog(&[
        ("skills/skill-a/SKILL.md", &a_content),
        ("skills/skill-c/SKILL.md", &c_v2),
    ]);
    fx.install_canonical("skill-a", &a_content);
    fx.install_canonical("skill-c", &skill_md("skill-c", "C v1"));

    let hash_a = "a".repeat(40);
    let hash_c = "c".repeat(40);
    fx.write_lock(serde_json::json!({
        "skill-a": {
            "source": "owner/repo",
            "sourceUrl": "https://github.com/owner/repo.git",
            "sourceType": "github",
            "skillPath": "skills/skill-a/SKILL.md",
            "skillFolderHash": hash_a,
        },
        "skill-b": {
            "source": "other/repo",
            "sourceUrl": "https://github.com/other/repo.git",
            "sourceType": "github",
            "skillFolderHash": "b".repeat(40),
        },
        "skill-c": {
            "source": "owner/repo",
            "sourceUrl": "https://github.com/owner/repo.git",
            "sourceType": "github",
            "skillPath": "skills/skill-c/SKILL.md",
            "skillFolderHash": "0".repeat(40),
        },
    }));

    let tree_json = serde_json::json!({
        "sha": "rootsha",
        "tree": [
            { "path": "skills", "type": "tree", "sha": "d".repeat(40), "mode": "040000" },
            { "path": "skills/skill-a", "type": "tree", "sha": hash_a, "mode": "040000" },
            { "path": "skills/skill-a/SKILL.md", "type": "blob", "sha": "a1".repeat(20), "mode": "100644" },
            { "path": "skills/skill-c", "type": "tree", "sha": hash_c, "mode": "040000" },
            { "path": "skills/skill-c/SKILL.md", "type": "blob", "sha": "c1".repeat(20), "mode": "100644" },
        ],
    })
    .to_string();
    let api = common::TestServer::routes_with(move |_req| {
        Some(
            common::Resp::bytes(200, tree_json.clone().into_bytes())
                .with_header("content-type", "application/json"),
        )
    });

    let catalog_url = file_url(&fx.catalog);
    let result = fx.run(&["update", "-g", "-y", "--json"], &api.url, &catalog_url);
    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    let entries = parse_stdout_json(&result);
    let by_name = |name: &str| {
        entries
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["name"] == name)
            .cloned()
            .unwrap_or_else(|| panic!("no entry for {name}: {entries}"))
    };
    assert_eq!(
        by_name("skill-a"),
        serde_json::json!({
            "name": "skill-a",
            "scope": "global",
            "source": "owner/repo",
            "status": "up_to_date",
            "hash": hash_a,
        })
    );
    assert_eq!(
        by_name("skill-b"),
        serde_json::json!({
            "name": "skill-b",
            "scope": "global",
            "source": "other/repo",
            "status": "skipped",
            "hash": null,
            "reason": "No skill path recorded",
        })
    );
    assert_eq!(
        by_name("skill-c"),
        serde_json::json!({
            "name": "skill-c",
            "scope": "global",
            "source": "owner/repo",
            "status": "updated",
            "hash": hash_c,
        })
    );
    // The update was actually applied from the clone.
    assert!(
        fs::read_to_string(fx.home.join(".agents/skills/skill-c/SKILL.md"))
            .unwrap()
            .contains("C v2")
    );
}

#[test]
fn json_requires_yes_only_for_update_and_reports_clone_failures() {
    let fx = Fixture::new();
    fx.make_catalog(&[("skills/skill-a/SKILL.md", &skill_md("skill-a", "A"))]);
    fx.install_canonical("skill-a", &skill_md("skill-a", "A"));
    fx.write_lock(serde_json::json!({
        "skill-a": {
            "source": "owner/repo",
            "sourceUrl": "https://github.com/owner/repo.git",
            "sourceType": "github",
            "skillPath": "skills/skill-a/SKILL.md",
            "skillFolderHash": "a".repeat(40),
        },
    }));

    // No --yes: single failed entry, exit 1, no prompts.
    let api = common::TestServer::routes();
    let no_yes = fx.run(&["update", "--json"], &api.url, &file_url(&fx.catalog));
    assert_eq!(
        no_yes.exit_code, 1,
        "stdout={} stderr={}",
        no_yes.stdout, no_yes.stderr
    );
    assert_eq!(
        parse_stdout_json(&no_yes),
        serde_json::json!([{
            "status": "failed",
            "error": "The --json flag requires --yes to run non-interactively.",
        }])
    );
    assert!(no_yes
        .stderr
        .contains("The --json flag requires --yes to run non-interactively."));

    // Clone failure (API down + insteadOf → nonexistent local path): failed entry.
    let offline_url = file_url(&fx.root.join("offline-catalog"));
    let failed = fx.run(&["update", "-g", "-y", "--json"], &api.url, &offline_url);
    assert_eq!(
        failed.exit_code, 1,
        "stdout={} stderr={}",
        failed.stdout, failed.stderr
    );
    assert_eq!(
        parse_stdout_json(&failed),
        serde_json::json!([{
            "name": "skill-a",
            "scope": "global",
            "source": "owner/repo",
            "status": "failed",
            "hash": null,
            "error": "Failed to check skills from owner/repo",
        }])
    );

    // `check` needs no --yes and reports the same failure.
    let check = fx.run(&["check", "-g", "--json"], &api.url, &offline_url);
    assert_eq!(check.exit_code, 1, "{}", out(&check));
    assert_eq!(parse_stdout_json(&check), parse_stdout_json(&failed));
}

fn tracked(source: &str, path: Option<&str>, hash: &str) -> serde_json::Value {
    let mut entry = serde_json::json!({
        "source": source,
        "sourceUrl": format!("https://github.com/{source}.git"),
        "sourceType": "github",
        "skillFolderHash": hash,
    });
    if let Some(path) = path {
        entry["skillPath"] = path.into();
    }
    entry
}

/// GitHub trees API stub: each `(folder, sha)` holds one SKILL.md.
fn tree_server(folders: &[(&str, &str)]) -> common::TestServer {
    let mut tree = Vec::new();
    for (folder, sha) in folders {
        tree.push(serde_json::json!({
            "path": folder, "type": "tree", "sha": sha, "mode": "040000"
        }));
        tree.push(serde_json::json!({
            "path": format!("{folder}/SKILL.md"), "type": "blob",
            "sha": "e".repeat(40), "mode": "100644"
        }));
    }
    let body = serde_json::json!({ "sha": "rootsha", "tree": tree });
    common::TestServer::routes_with(move |_req| Some(common::Resp::json(200, body.clone())))
}

#[test]
fn check_json_reports_outdated_and_missing_skills_without_changing_them() {
    let fx = Fixture::new();
    let (same, new, old) = ("a".repeat(40), "c".repeat(40), "0".repeat(40));
    fx.install_canonical("skill-a", &skill_md("skill-a", "A"));
    fx.install_canonical("skill-c", &skill_md("skill-c", "C"));
    fx.write_lock(serde_json::json!({
        "skill-a": tracked("owner/repo", Some("skills/skill-a/SKILL.md"), &same),
        "skill-b": tracked("other/repo", None, &same),
        "skill-c": tracked("owner/repo", Some("skills/skill-c/SKILL.md"), &old),
        "skill-d": tracked("owner/repo", Some("skills/skill-d/SKILL.md"), &same),
    }));
    let before = fs::read_to_string(fx.lock_path()).unwrap();
    let api = tree_server(&[
        ("skills/skill-a", &same),
        ("skills/skill-c", &new),
        ("skills/skill-d", &same),
    ]);

    let result = fx.run(
        &["check", "-g", "--json"],
        &api.url,
        &file_url(&fx.root.join("offline")),
    );

    assert_eq!(result.exit_code, 1, "{}", out(&result));
    assert_eq!(
        parse_stdout_json(&result),
        serde_json::json!([
            {"name": "skill-a", "scope": "global", "source": "owner/repo",
             "status": "up_to_date", "hash": same},
            {"name": "skill-b", "scope": "global", "source": "other/repo",
             "status": "skipped", "hash": null, "reason": "No skill path recorded"},
            {"name": "skill-c", "scope": "global", "source": "owner/repo",
             "status": "outdated", "hash": old, "latestHash": new},
            {"name": "skill-d", "scope": "global", "source": "owner/repo",
             "status": "missing", "hash": same},
        ])
    );
    assert_eq!(fs::read_to_string(fx.lock_path()).unwrap(), before);
    assert!(!fx.home.join(".agents/skills/skill-d").exists());
}

#[test]
fn check_json_never_prints_a_source_that_could_carry_credentials() {
    let fx = Fixture::new();
    let hash = "a".repeat(40);
    let private = fx.root.join("missing-private");
    let mut skills = serde_json::json!({});
    for (name, source) in [
        ("user", "https://user:secret@example.com/private.git"),
        ("query", "https://example.com/private.git?token=secret"),
        ("fragment", "https://example.com/private.git#secret"),
        ("slashes", "https:/user:secret@example.com/private.git"),
    ] {
        skills[name] = serde_json::json!({
            "source": source,
            "sourceType": "git",
            "sourceUrl": file_url(&private),
            "skillPath": "skills/x/SKILL.md",
            "skillFolderHash": hash,
        });
    }
    skills["unselected"] = tracked("owner/repo", Some("skills/x/SKILL.md"), &hash);
    fx.write_lock(skills);
    let api = common::TestServer::routes();

    let result = fx.run(
        &[
            "check", "-g", "--json", "user", "query", "fragment", "slashes",
        ],
        &api.url,
        &file_url(&private),
    );

    assert_eq!(result.exit_code, 1, "{}", out(&result));
    let entries = parse_stdout_json(&result);
    assert_eq!(entries.as_array().unwrap().len(), 4);
    for entry in entries.as_array().unwrap() {
        assert_eq!(entry["source"], serde_json::Value::Null, "{entry}");
        assert_eq!(entry["error"], "Failed to check skill source", "{entry}");
    }
    assert!(!out(&result).contains("secret"), "{}", out(&result));
}

#[test]
fn selects_a_skill_by_its_installed_folder_name_unless_a_name_matches_exactly() {
    let hash = "a".repeat(40);
    let api = tree_server(&[("skills/x", &hash)]);
    let design = || tracked("owner/design", Some("skills/x/SKILL.md"), &hash);
    let other = || tracked("owner/repo", Some("skills/x/SKILL.md"), &hash);
    // Decomposed (NFD) spelling of the folder `코드-리뷰`.
    let nfd = "\u{110f}\u{1169}\u{1103}\u{1173}-\u{1105}\u{1175}\u{1107}\u{1172}";
    for (names, input, expected) in [
        (
            &["Web Design", "skill-a"][..],
            "web-design",
            Some("Web Design"),
        ),
        (&["Web Design", "skill-a"], "web design", Some("Web Design")),
        (&["Web Design", "skill-a"], "web", None),
        (
            &["Web Design", "web-design"],
            "web-design",
            Some("web-design"),
        ),
        // Both install into `web-design`, so the folder name is ambiguous.
        (&["Web Design", "Web:Design"], "web-design", None),
        (&["코드 리뷰"], nfd, Some("코드 리뷰")),
    ] {
        let fx = Fixture::new();
        let mut skills = serde_json::json!({});
        for (index, name) in names.iter().enumerate() {
            skills[*name] = if index == 0 { design() } else { other() };
        }
        fx.write_lock(skills);
        let result = fx.run(
            &["check", input, "-g", "--json"],
            &api.url,
            &file_url(&fx.root.join("offline")),
        );
        let entries = parse_stdout_json(&result);
        let found: Vec<&str> = entries
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            found,
            expected.into_iter().collect::<Vec<_>>(),
            "{input} in {names:?}"
        );
    }
}
