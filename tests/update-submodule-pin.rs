//! Port of upstream #3125 `tests/update-global-agent.test.ts` submodule pin
//! cases as a real-repo CLI test (install via CLI instead of the API).

mod common;

use common::*;
use skills::sources::git::get_git_tree_hash;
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

fn skill_content(version: &str) -> String {
    format!("---\nname: scope-skill\ndescription: Scope\n---\n\n# {version}\n")
}

struct Fixture {
    _root: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
    project: PathBuf,
    catalog: PathBuf,
    pack: PathBuf,
}

impl Fixture {
    fn git(&self, dir: &Path, args: &[&str]) -> String {
        git(dir, &self.home, args)
    }

    fn commit(&self, repo: &Path, message: &str) -> String {
        self.git(repo, &["add", "."]);
        self.git(repo, &["commit", "-q", "-m", message]);
        self.git(repo, &["rev-parse", "HEAD"])
    }

    fn publish(&self, version: &str) -> String {
        fs::write(
            self.pack.join("scope-skill/SKILL.md"),
            skill_content(version),
        )
        .unwrap();
        self.commit(&self.pack, version)
    }

    fn pin(&self, sha: &str, message: &str) {
        let submodule = self.catalog.join("skills/pack");
        self.git(&submodule, &["fetch", "-q", "origin", "main"]);
        self.git(&submodule, &["checkout", "-q", sha]);
        self.commit(&self.catalog, message);
    }

    fn env(&self, api_url: &str) -> HashMap<String, String> {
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
            ("GIT_CONFIG_COUNT", "3"),
            (
                "GIT_CONFIG_KEY_0",
                &format!("url.{}.insteadOf", file_url(&self.catalog)),
            ),
            (
                "GIT_CONFIG_VALUE_0",
                "https://github.com/example/catalog.git",
            ),
            (
                "GIT_CONFIG_KEY_1",
                &format!("url.{}.insteadOf", file_url(&self.pack)),
            ),
            ("GIT_CONFIG_VALUE_1", "https://github.com/example/pack.git"),
            ("GIT_CONFIG_KEY_2", "protocol.file.allow"),
            ("GIT_CONFIG_VALUE_2", "always"),
            ("SKILLS_GITHUB_API_URL", api_url),
        ])
    }

    fn run(&self, args: &[&str], api_url: &str) -> CliResult {
        let env = self.env(api_url);
        run_cli(args, Some(&self.project), Some(&env), None, None)
    }

    fn lock_path(&self) -> PathBuf {
        self.home.join(".local/state/skills/.skill-lock.json")
    }

    fn read_lock(&self) -> serde_json::Value {
        serde_json::from_str(&fs::read_to_string(self.lock_path()).unwrap()).unwrap()
    }

    fn write_lock_value(&self, lock: &serde_json::Value) {
        write_file(&self.lock_path(), &lock.to_string());
    }

    fn installed(&self) -> PathBuf {
        self.home.join(".agents/skills/scope-skill/SKILL.md")
    }

    fn read_installed(&self) -> String {
        fs::read_to_string(self.installed())
            .unwrap()
            .replace("\r\n", "\n")
    }
}

#[test]
fn updates_to_catalog_pin_rather_than_submodule_tip() {
    let root = tempfile::tempdir().expect("temp root");
    let root_path = root.path().to_path_buf();
    let catalog = root_path.join("catalog");
    let pack = root_path.join("pack");
    let project = root_path.join("project");
    let home = root_path.join("home");
    for dir in [&catalog, &pack, &project, &home] {
        fs::create_dir_all(dir).unwrap();
    }
    let fx = Fixture {
        root: root_path.clone(),
        home: home.clone(),
        project: project.clone(),
        catalog: catalog.clone(),
        pack: pack.clone(),
        _root: root,
    };
    for dir in [&catalog, &pack] {
        fx.git(dir, &["init", "-q", "-b", "main"]);
    }
    fs::create_dir_all(pack.join("scope-skill")).unwrap();
    let v1 = fx.publish("v1");
    fx.git(
        &catalog,
        &[
            "submodule",
            "add",
            "-q",
            &pack.to_string_lossy(),
            "skills/pack",
        ],
    );
    fx.git(
        &catalog,
        &[
            "config",
            "-f",
            ".gitmodules",
            "submodule.skills/pack.url",
            "https://github.com/example/pack.git",
        ],
    );
    fx.commit(&catalog, "Pin v1");

    // Trees API stub: catalog tree carries only the gitlink at the pin.
    let catalog_for_api = catalog.clone();
    let home_for_api = home.clone();
    let api = common::TestServer::routes_with(move |req| {
        if req.path.contains("/git/trees/") {
            let head = git(&catalog_for_api, &home_for_api, &["rev-parse", "HEAD"]);
            let pin = git(
                &catalog_for_api,
                &home_for_api,
                &["rev-parse", "HEAD:skills/pack"],
            );
            let body = serde_json::json!({
                "sha": head,
                "tree": [{
                    "path": "skills/pack",
                    "type": "commit",
                    "mode": "160000",
                    "sha": pin,
                }],
            })
            .to_string();
            Some(
                common::Resp::bytes(200, body.into_bytes())
                    .with_header("content-type", "application/json"),
            )
        } else {
            Some(common::Resp::json(
                200,
                serde_json::json!({ "full_name": "example/catalog", "private": false }),
            ))
        }
    });

    let installed_result = fx.run(
        &[
            "add",
            "https://github.com/example/catalog.git",
            "-g",
            "-y",
            "-a",
            "codex",
            "--skill",
            "scope-skill",
        ],
        &api.url,
    );
    assert_eq!(
        installed_result.exit_code, 0,
        "stdout={} stderr={}",
        installed_result.stdout, installed_result.stderr
    );
    assert_eq!(fx.read_installed(), skill_content("v1"));
    let lock = fx.read_lock();
    assert_eq!(lock["skills"]["scope-skill"]["source"], "example/catalog");
    assert_eq!(
        lock["skills"]["scope-skill"]["skillFolderHash"],
        fx.git(&pack, &["rev-parse", &format!("{v1}:scope-skill")])
    );

    // Pin bump that does not touch the skill folder: no update reported.
    fs::write(pack.join("README.md"), "# Pack\n").unwrap();
    let readme_commit = fx.commit(&pack, "Add pack README");
    fx.pin(&readme_commit, "Pin README change");
    let check = fx.run(&["check", "-g", "scope-skill"], &api.url);
    assert_eq!(
        check.exit_code, 0,
        "stdout={} stderr={}",
        check.stdout, check.stderr
    );
    assert!(!check.stdout.contains("has an update"), "{}", check.stdout);

    // v2 published but not pinned: still no update.
    let v2 = fx.publish("v2");
    let check = fx.run(&["check", "-g", "scope-skill"], &api.url);
    assert_eq!(
        check.exit_code, 0,
        "stdout={} stderr={}",
        check.stdout, check.stderr
    );
    assert!(!check.stdout.contains("has an update"), "{}", check.stdout);

    // Pin v2: update reported; installed content stays v1 until applied.
    fx.pin(&v2, "Pin v2");
    let v3 = fx.publish("v3");
    let check = fx.run(&["check", "-g", "scope-skill"], &api.url);
    assert_eq!(
        check.exit_code, 1,
        "stdout={} stderr={}",
        check.stdout, check.stderr
    );
    assert!(check.stdout.contains("has an update"), "{}", check.stdout);
    assert_eq!(fx.read_installed(), skill_content("v1"));

    // Clear the hash and apply the pinned update.
    let mut lock = fx.read_lock();
    lock["skills"]["scope-skill"]["skillFolderHash"] = serde_json::Value::String(String::new());
    fx.write_lock_value(&lock);
    let applied = fx.run(&["update", "-g", "-y", "scope-skill"], &api.url);
    assert_eq!(
        applied.exit_code, 0,
        "stdout={} stderr={}",
        applied.stdout, applied.stderr
    );
    assert_stdout_contains(&applied, "Updated scope-skill");
    assert_eq!(fx.read_installed(), skill_content("v2"));
    let lock = fx.read_lock();
    assert_eq!(
        lock["skills"]["scope-skill"]["skillFolderHash"],
        fx.git(&pack, &["rev-parse", &format!("{v2}:scope-skill")])
    );

    // Second update is a no-op.
    let again = fx.run(&["update", "-g", "-y", "scope-skill"], &api.url);
    assert_eq!(
        again.exit_code, 0,
        "stdout={} stderr={}",
        again.stdout, again.stderr
    );
    assert!(
        !again.stdout.contains("Updated scope-skill"),
        "{}",
        again.stdout
    );

    // getGitTreeHash guards (in-process against the catalog working tree).
    let submodule_dir = catalog.join("skills/pack");
    assert_eq!(
        get_git_tree_hash(&catalog, "skills/pack/SKILL.md")
            .unwrap()
            .as_deref(),
        Some(
            fx.git(&pack, &["rev-parse", &format!("{v2}^{{tree}}")])
                .as_str()
        )
    );
    assert_eq!(
        get_git_tree_hash(&catalog, "../scope-skill/SKILL.md").unwrap(),
        None
    );
    fx.git(&submodule_dir, &["fetch", "-q", "origin", "main"]);
    fx.git(&submodule_dir, &["checkout", "-q", &v3]);
    assert_eq!(
        get_git_tree_hash(&catalog, "skills/pack/scope-skill/SKILL.md").unwrap(),
        None,
        "mismatched pin must not resolve"
    );
    let git_marker = submodule_dir.join(".git");
    if git_marker.is_dir() {
        fs::remove_dir_all(&git_marker).unwrap();
    } else {
        fs::remove_file(&git_marker).unwrap();
    }
    assert_eq!(
        get_git_tree_hash(&catalog, "skills/pack/scope-skill/SKILL.md").unwrap(),
        None,
        "uninitialized submodule must not resolve"
    );
}

#[cfg(unix)]
#[test]
fn symlinked_skill_folder_keeps_git_object_hash() {
    let root = tempfile::tempdir().expect("temp root");
    let root_path = root.path().to_path_buf();
    let home = root_path.join("home");
    fs::create_dir_all(&home).unwrap();
    git(&root_path, &home, &["init", "-q"]);
    fs::create_dir_all(root_path.join("real-skill")).unwrap();
    fs::write(root_path.join("real-skill/SKILL.md"), skill_content("v1")).unwrap();
    std::os::unix::fs::symlink("real-skill", root_path.join("linked-skill")).unwrap();
    git(&root_path, &home, &["add", "."]);
    git(&root_path, &home, &["commit", "-q", "-m", "Add skills"]);

    assert_eq!(
        get_git_tree_hash(&root_path, "linked-skill/SKILL.md")
            .unwrap()
            .as_deref(),
        Some(git(&root_path, &home, &["rev-parse", "HEAD:linked-skill"]).as_str())
    );
}
