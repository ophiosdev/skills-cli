mod common;
use common::*;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf, MAIN_SEPARATOR};
use std::process::Command;

// A file:// source cannot carry a #ref, so the fixture is reached through an
// HTTPS Git URL that git rewrites to the local repository.
// The global lock only tracks sources with an owner/repo path.
const SOURCE: &str = "https://git.example.test/owner/skills.git";
const PROXY_ENV_VARS: &[&str] = &[
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "NODE_USE_ENV_PROXY",
];

struct Fx {
    _root: tempfile::TempDir,
    root_path: PathBuf,
    project: PathBuf,
    repo: PathBuf,
    env: HashMap<String, String>,
}

impl Fx {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("tempdir");
        let root_path = root.path().to_path_buf();
        let project = root_path.join("project");
        let repo = root_path.join("repo");
        fs::create_dir_all(repo.join(format!("skills{MAIN_SEPARATOR}alpha"))).unwrap();
        fs::create_dir_all(&project).unwrap();
        assert!(Command::new("git")
            .args(["init", "-q", "-b", "main"])
            .current_dir(&repo)
            .status()
            .unwrap()
            .success());
        let mut env: HashMap<String, String> = HashMap::new();
        env.insert("GIT_CONFIG_COUNT".into(), "1".into());
        env.insert(
            "GIT_CONFIG_KEY_0".into(),
            format!("url.{}.insteadOf", file_url(&repo)),
        );
        env.insert("GIT_CONFIG_VALUE_0".into(), SOURCE.into());
        Self {
            _root: root,
            root_path,
            project,
            repo,
            env,
        }
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .current_dir(&self.repo)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn publish(&self, body: &str, names: &[&str]) -> String {
        for name in names {
            write_file(
                &self.repo.join("skills").join(name).join("SKILL.md"),
                &format!("---\nname: {name}\ndescription: {name}\n---\n{body}\n"),
            );
        }
        self.git(&["add", "."]);
        self.git(&["commit", "-q", "-m", body]);
        self.git(&["rev-parse", "HEAD"])
    }

    fn publish1(&self, body: &str) -> String {
        self.publish(body, &["alpha"])
    }

    fn cli(&self, args: &[&str]) -> CliResult {
        run_cli(args, Some(&self.project), Some(&self.env), None, None)
    }

    fn add(&self) -> CliResult {
        self.cli(&["add", SOURCE, "--skill", "alpha", "-a", "universal", "-y"])
    }

    fn lock_path(&self) -> PathBuf {
        self.project.join("skills-lock.json")
    }

    fn read_lock(&self) -> serde_json::Value {
        serde_json::from_str(&fs::read_to_string(self.lock_path()).unwrap()).unwrap()
    }

    fn lock_entry(&self, name: &str) -> serde_json::Value {
        self.read_lock()["skills"][name].clone()
    }

    fn installed_body(&self, name: &str) -> String {
        fs::read_to_string(
            self.project
                .join(".agents")
                .join("skills")
                .join(name)
                .join("SKILL.md"),
        )
        .unwrap()
    }

    /// Set the global Git age policy (`verified_only: None` leaves it unset).
    fn set_age(&mut self, minutes: u64, verified_only: Option<bool>) {
        let path = self.root_path.join("config.yaml");
        let mut git = serde_json::json!({ "minimumAge": minutes });
        if let Some(verified_only) = verified_only {
            git["verifiedOnly"] = verified_only.into();
        }
        write_file(&path, &serde_json::json!({ "git": git }).to_string());
        self.env
            .insert("SKILLS_CONFIG".into(), path.to_string_lossy().into_owned());
    }

    fn clear_install(&self) {
        let _ = fs::remove_dir_all(self.project.join(".agents"));
    }

    fn install_before_upstream_tracks_skill(&mut self) {
        self.env.insert(
            "GIT_CONFIG_VALUE_0".into(),
            "https://github.com/example/skills.git".into(),
        );
        let skill_dir = self.repo.join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
        ));
        write_file(
            &skill_dir.join("SKILL.md"),
            "---\nname: alpha\ndescription: Alpha\n---\n",
        );
        self.git(&["add", "."]);
        self.git(&["commit", "-qm", "publish alpha"]);
        let lock = serde_json::json!({
            "version": 2,
            "skills": {
                "alpha": {
                    "source": "example/skills",
                    "sourceType": "github",
                    "skillPath": ".agents/skills/alpha/SKILL.md",
                    "computedHash": skills::lock::local::compute_skill_folder_hash(&skill_dir).unwrap(),
                }
            }
        });
        write_file(&self.lock_path(), &lock.to_string());
        assert_eq!(
            self.cli(&["install", "--frozen-lockfile", "-a", "universal"])
                .exit_code,
            0
        );
        write_file(&self.repo.join("skills-lock.json"), &lock.to_string());
        self.git(&["add", "skills-lock.json"]);
        self.git(&["commit", "-qm", "track alpha in the source lock"]);
    }

    fn global_entry(&self, home: &Path, name: &str) -> serde_json::Value {
        let text = fs::read_to_string(
            home.join(".local")
                .join("state")
                .join("skills")
                .join(".skill-lock.json"),
        )
        .unwrap();
        serde_json::from_str::<serde_json::Value>(&text).unwrap()["skills"][name].clone()
    }
}

fn delete_commits(lock: &mut serde_json::Value) {
    let skills = lock["skills"].as_object_mut().unwrap();
    for entry in skills.values_mut() {
        if let Some(obj) = entry.as_object_mut() {
            obj.remove("commit");
        }
    }
}

#[test]
fn records_the_commit_and_restores_it_after_upstream_moves_on() {
    let fx = Fx::new();
    let v1 = fx.publish1("v1");
    assert_eq!(fx.add().exit_code, 0);
    assert_eq!(fx.lock_entry("alpha")["commit"].as_str(), Some(v1.as_str()));
    let before = fs::read_to_string(fx.lock_path()).unwrap();

    fx.publish1("v2");
    fx.clear_install();

    let frozen = fx.cli(&["experimental_install", "--frozen-lockfile"]);
    assert_ok(&frozen);
    assert!(fx.installed_body("alpha").contains("v1"));
    assert_eq!(fs::read_to_string(fx.lock_path()).unwrap(), before);

    fx.clear_install();
    assert_eq!(fx.cli(&["experimental_install"]).exit_code, 0);
    assert!(fx.installed_body("alpha").contains("v1"));
    assert_eq!(fs::read_to_string(fx.lock_path()).unwrap(), before);
}

#[test]
fn moves_the_commit_forward_on_update() {
    let fx = Fx::new();
    fx.publish1("v1");
    assert_eq!(fx.add().exit_code, 0);
    let v2 = fx.publish1("v2");
    assert_eq!(fx.cli(&["update", "-y"]).exit_code, 0);
    assert_eq!(fx.lock_entry("alpha")["commit"].as_str(), Some(v2.as_str()));
    assert!(fx.installed_body("alpha").contains("v2"));
}

#[test]
fn restores_a_prefixed_gitea_repository_behind_a_proxy_at_its_locked_revision() {
    let mut fx = Fx::new();
    let source = "https://git.example.test/forge/acme/skills.git";
    fx.env.insert("GIT_CONFIG_VALUE_0".into(), source.into());
    let v1 = fx.publish("v1", &["alpha", "beta"]);
    let link = format!("gitea:{}", &source[..source.len() - 4]);

    let added = fx.cli(&["add", &link, "--skill", "alpha", "-a", "universal", "-y"]);
    assert_eq!(added.exit_code, 0, "{}{}", added.stdout, added.stderr);
    assert_match_object(
        &fx.lock_entry("alpha"),
        &serde_json::json!({
            "source": source, "sourceUrl": source, "sourceType": "git",
            "commit": v1, "skillPath": "skills/alpha/SKILL.md"
        }),
    );
    assert!(!fx
        .project
        .join(format!(".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}beta"))
        .exists());
    let before = fs::read_to_string(fx.lock_path()).unwrap();

    fx.publish("v2", &["alpha", "beta"]);
    fx.clear_install();
    let restored = fx.cli(&["install", "--frozen-lockfile", "-a", "universal"]);
    assert_eq!(
        restored.exit_code, 0,
        "{}{}",
        restored.stdout, restored.stderr
    );
    assert!(fx.installed_body("alpha").contains("v1"));
    assert_eq!(fs::read_to_string(fx.lock_path()).unwrap(), before);
}

#[test]
fn updates_a_proxy_hosted_gitea_tree_install_from_its_complete_locked_url() {
    let mut fx = Fx::new();
    let home = fx.root_path.join("home");
    fx.env
        .insert("HOME".into(), home.to_string_lossy().into_owned());
    let source = "https://gitea.example.test/forge/acme/skills.git";
    fx.env.insert("GIT_CONFIG_VALUE_0".into(), source.into());
    let v1 = fx.publish1("v1");
    let tree = format!(
        "{}/src/branch/main/skills/alpha",
        &source[..source.len() - 4]
    );
    let added = fx.cli(&["add", &tree, "-g", "-a", "universal", "-y"]);
    assert_eq!(added.exit_code, 0, "{}{}", added.stdout, added.stderr);
    assert_match_object(
        &fx.global_entry(&home, "alpha"),
        &serde_json::json!({"source": source, "sourceUrl": source, "ref": "main", "commit": v1}),
    );

    let v2 = fx.publish1("v2");
    let updated = fx.cli(&["update", "-g", "-y"]);
    assert_eq!(updated.exit_code, 0, "{}{}", updated.stdout, updated.stderr);
    assert_match_object(
        &fx.global_entry(&home, "alpha"),
        &serde_json::json!({"source": source, "sourceUrl": source, "ref": "main", "commit": v2}),
    );
    assert!(fs::read_to_string(home.join(format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
    )))
    .unwrap()
    .contains("v2"));
}

fn output(result: &CliResult) -> String {
    format!("{}{}", result.stdout, result.stderr)
}

#[test]
fn requires_verification_by_default_and_warns_when_explicitly_disabled() {
    let mut fx = Fx::new();
    fx.publish1("unsigned");
    fx.set_age(60, None);
    let blocked = fx.add();
    assert_eq!(blocked.exit_code, 1);
    assert!(output(&blocked).contains("SKILLS_VERIFICATION_UNSUPPORTED"));
    assert!(!fx.lock_path().exists());
    fx.set_age(60, Some(false));
    let fallback = output(&fx.add());
    assert!(
        fallback.contains("SKILLS_UNVERIFIED_COMMIT_AGE"),
        "{fallback}"
    );
    assert!(fallback.contains("SKILLS_COMMIT_AGE_BLOCKED"), "{fallback}");
}

#[test]
fn checks_the_resolved_commit_before_adding_restoring_or_updating_a_git_skill() {
    let mut fx = Fx::new();
    let alpha = fx.project.join(".agents").join("skills").join("alpha");
    let v1 = fx.publish1("v1");
    fx.set_age(1440, Some(false));
    let blocked = fx.add();
    assert_eq!(blocked.exit_code, 1);
    assert!(output(&blocked).contains("SKILLS_COMMIT_AGE_BLOCKED"));
    assert!(!fx.lock_path().exists());
    assert!(!alpha.exists());

    fx.set_age(0, Some(false));
    assert_ok(&fx.add());
    fx.publish1("v2");
    fx.set_age(1440, Some(false));
    let update = fx.cli(&["update", "-y", "--json"]);
    assert_eq!(update.exit_code, 1);
    let rows: serde_json::Value = serde_json::from_str(&update.stdout).unwrap();
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!(rows[0]["status"], "failed");
    assert!(rows[0]["error"]
        .as_str()
        .unwrap()
        .contains("SKILLS_COMMIT_AGE_BLOCKED"));
    assert!(fx.installed_body("alpha").contains("v1"));
    assert_eq!(fx.lock_entry("alpha")["commit"].as_str(), Some(v1.as_str()));

    // A read-only check still reports the update.
    let check = output(&fx.cli(&["check"]));
    assert!(!check.contains("SKILLS_COMMIT_AGE_BLOCKED"), "{check}");
    assert!(check.contains("alpha"), "{check}");

    fx.clear_install();
    let restore = fx.cli(&["install", "--frozen-lockfile"]);
    assert_eq!(restore.exit_code, 1);
    assert!(output(&restore).contains("1440 minutes"));
    assert!(!alpha.exists());
}

#[test]
fn restores_an_old_pin_even_when_the_branch_tip_is_too_recent_to_use() {
    let mut fx = Fx::new();
    write_file(
        &fx.repo.join("skills").join("alpha").join("SKILL.md"),
        "---\nname: alpha\ndescription: alpha\n---\nold pin\n",
    );
    fx.git(&["add", "."]);
    assert!(Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(["commit", "-q", "-m", "old pin"])
        .env("GIT_COMMITTER_DATE", "2020-01-01T00:00:00Z")
        .current_dir(&fx.repo)
        .status()
        .unwrap()
        .success());
    fx.set_age(10_080, Some(false));
    assert_ok(&fx.add());
    fx.publish1("recent tip");
    let used = fx.cli(&["use", SOURCE, "--skill", "alpha"]);
    assert_eq!(used.exit_code, 1);
    assert!(
        used.stderr.contains("SKILLS_COMMIT_AGE_BLOCKED"),
        "{}",
        used.stderr
    );

    fx.clear_install();
    assert_ok(&fx.cli(&["install", "--frozen-lockfile"]));
    assert!(fx.installed_body("alpha").contains("old pin"));
}

#[test]
fn only_backfills_a_missing_commit_when_the_policy_allows_it() {
    let mut fx = Fx::new();
    let commit = fx.publish1("v1");
    assert_ok(&fx.add());
    let mut lock = fx.read_lock();
    delete_commits(&mut lock);
    write_file(&fx.lock_path(), &lock.to_string());

    fx.set_age(60, Some(false));
    let skipped = fx.cli(&["install"]);
    assert_ok(&skipped);
    assert!(output(&skipped).contains("SKILLS_COMMIT_AGE_BLOCKED"));
    assert!(fx.lock_entry("alpha").get("commit").is_none());

    fx.set_age(0, None);
    assert_ok(&fx.cli(&["install"]));
    assert_eq!(
        fx.lock_entry("alpha")["commit"].as_str(),
        Some(commit.as_str())
    );
}

#[test]
fn pins_an_older_lock_entry_without_a_commit_on_update() {
    let fx = Fx::new();
    let v1 = fx.publish1("v1");
    assert_eq!(fx.add().exit_code, 0);
    let mut lock = fx.read_lock();
    delete_commits(&mut lock);
    write_file(&fx.lock_path(), &lock.to_string());

    assert_eq!(fx.cli(&["update", "-y"]).exit_code, 0);
    assert_eq!(fx.lock_entry("alpha")["commit"].as_str(), Some(v1.as_str()));
}

#[test]
fn does_not_backfill_a_commit_when_restore_skips_the_locked_skill_directory() {
    let mut fx = Fx::new();
    fx.install_before_upstream_tracks_skill();
    let before = fs::read_to_string(fx.lock_path()).unwrap();

    assert_eq!(fx.cli(&["update", "-p", "-y"]).exit_code, 0);
    assert_eq!(fs::read_to_string(fx.lock_path()).unwrap(), before);
}

#[test]
fn pins_the_locked_folder_when_a_github_project_lock_also_records_a_clone_url() {
    let mut fx = Fx::new();
    fx.publish1("nested");
    assert_eq!(fx.add().exit_code, 0);
    write_file(
        &fx.repo.join("SKILL.md"),
        "---\nname: alpha\ndescription: root\n---\nroot\n",
    );
    fx.git(&["add", "."]);
    fx.git(&["commit", "-q", "-m", "Add another alpha at the root"]);
    let url = "https://github.com/owner/skills.git";
    let mut lock = fx.read_lock();
    delete_commits(&mut lock);
    let alpha = &mut lock["skills"]["alpha"];
    alpha["sourceType"] = "github".into();
    alpha["source"] = "owner/skills".into();
    alpha["sourceUrl"] = url.into();
    fx.env.insert("GIT_CONFIG_VALUE_0".into(), url.into());
    write_file(&fx.lock_path(), &lock.to_string());

    assert_ok(&fx.cli(&["install", "-a", "universal"]));
    assert_eq!(
        fx.lock_entry("alpha")["commit"].as_str(),
        Some(fx.git(&["rev-parse", "HEAD"]).as_str())
    );
}

#[test]
fn install_records_missing_commits_only_for_matching_skills_and_is_idempotent() {
    let fx = Fx::new();
    fx.publish("v1", &["alpha", "outdated", "edited", "missing", "partial"]);
    fx.git(&["branch", "stable"]);
    fs::create_dir_all(fx.project.join(".claude")).unwrap();
    assert_eq!(
        fx.cli(&[
            "add",
            &format!("{SOURCE}#stable"),
            "-a",
            "universal",
            "claude-code",
            "--copy",
            "-y"
        ])
        .exit_code,
        0
    );
    fx.publish("main changed", &["alpha"]);
    fx.git(&["checkout", "-q", "stable"]);
    let stable = fx.publish("stable changed", &["outdated"]);
    let mut before_lock = fx.read_lock();
    delete_commits(&mut before_lock);
    write_file(&fx.lock_path(), &before_lock.to_string());
    let skill_dir = |name: &str| fx.project.join(".agents").join("skills").join(name);
    let edited_copy = fx.project.join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}edited{MAIN_SEPARATOR}SKILL.md"
    ));
    let edit = fx
        .installed_body("edited")
        .replace("name: edited", "name: locally-renamed");
    write_file(&edited_copy, &edit);
    let _ = fs::remove_dir_all(skill_dir("missing"));
    let _ = fs::remove_dir_all(fx.project.join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}missing"
    )));
    let _ = fs::remove_file(fx.project.join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}partial{MAIN_SEPARATOR}SKILL.md"
    )));
    let before: Vec<String> = ["alpha", "outdated", "edited"]
        .iter()
        .map(|n| fx.installed_body(n))
        .collect();

    let pinned = fx.cli(&["install", "-a", "universal", "claude-code"]);
    assert_eq!(pinned.exit_code, 0, "{}{}", pinned.stdout, pinned.stderr);
    assert!(pinned
        .stdout
        .contains("Recorded the installed commit for 1 skill in skills-lock.json"));
    let mut expected = before_lock.clone();
    expected["skills"]["alpha"]["commit"] = serde_json::json!(stable);
    expected["skills"]["missing"]["commit"] = serde_json::json!(stable);
    assert_eq!(fx.read_lock(), expected);
    let after: Vec<String> = ["alpha", "outdated", "edited"]
        .iter()
        .map(|n| fx.installed_body(n))
        .collect();
    assert_eq!(after, before);
    assert_eq!(fs::read_to_string(&edited_copy).unwrap(), edit);
    assert!(skill_dir("missing").exists());
    let first = fs::read_to_string(fx.lock_path()).unwrap();
    assert_eq!(
        fx.cli(&["install", "-a", "universal", "claude-code"])
            .exit_code,
        0
    );
    assert_eq!(fs::read_to_string(fx.lock_path()).unwrap(), first);
}

#[test]
fn pins_a_skill_the_frozen_restore_finds_through_full_depth_discovery() {
    let fx = Fx::new();
    fx.publish1("v1");
    write_file(
        &fx.repo.join("SKILL.md"),
        "---\nname: root-skill\ndescription: Root skill\n---\n",
    );
    write_file(
        &fx.repo.join(format!(
            "skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}reference.md"
        )),
        "Reference content\n",
    );
    fx.git(&["add", "."]);
    fx.git(&[
        "commit",
        "-qm",
        "publish a distinct root skill and a reference",
    ]);
    let commit = fx.git(&["rev-parse", "HEAD"]);
    assert_eq!(fx.add().exit_code, 0);

    let mut lock = fx.read_lock();
    delete_commits(&mut lock);
    write_file(&fx.lock_path(), &lock.to_string());
    assert_eq!(fx.cli(&["install", "-a", "universal"]).exit_code, 0);
    assert_eq!(
        fx.lock_entry("alpha")["commit"].as_str(),
        Some(commit.as_str())
    );

    fx.publish1("v2");
    let clean = fx.root_path.join("clean");
    fs::create_dir_all(&clean).unwrap();
    let pinned = fs::read(fx.lock_path()).unwrap();
    fs::write(clean.join("skills-lock.json"), &pinned).unwrap();
    let restore = run_cli(
        &["install", "--frozen-lockfile", "-a", "universal"],
        Some(&clean),
        Some(&fx.env),
        None,
        None,
    );
    assert_eq!(restore.exit_code, 0, "{}{}", restore.stdout, restore.stderr);
    for path in ["SKILL.md", "reference.md"] {
        assert_eq!(
            fs::read(
                clean
                    .join(format!(
                        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
                    ))
                    .join(path)
            )
            .unwrap(),
            fs::read(
                fx.project
                    .join(format!(
                        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
                    ))
                    .join(path)
            )
            .unwrap()
        );
    }
    assert_eq!(fs::read(clean.join("skills-lock.json")).unwrap(), pinned);
}

#[test]
fn only_pins_paths_that_remain_visible_to_a_frozen_restore() {
    let mut fx = Fx::new();
    fx.install_before_upstream_tracks_skill();
    let before = fs::read_to_string(fx.lock_path()).unwrap();

    assert_eq!(fx.cli(&["install", "-a", "universal"]).exit_code, 0);
    assert_eq!(fs::read_to_string(fx.lock_path()).unwrap(), before);
}

#[test]
fn does_not_record_missing_commits_with_frozen_lockfile() {
    let fx = Fx::new();
    fx.publish1("v1");
    assert_eq!(fx.add().exit_code, 0);
    let mut lock = fx.read_lock();
    delete_commits(&mut lock);
    let before = lock.to_string();
    write_file(&fx.lock_path(), &before);

    assert_eq!(
        fx.cli(&["install", "--frozen-lockfile", "-a", "universal"])
            .exit_code,
        0
    );
    assert_eq!(fs::read_to_string(fx.lock_path()).unwrap(), before);
}

#[test]
fn pins_installed_skills_and_preserves_other_lock_fields_as_written() {
    let fx = Fx::new();
    let commit = fx.publish("v1", &["alpha", "beta"]);
    assert_eq!(
        fx.cli(&["add", SOURCE, "-a", "universal", "-y"]).exit_code,
        0
    );
    let mut before = fx.read_lock();
    delete_commits(&mut before);
    before["skills"]["legacy"] = serde_json::json!({
        "sourceType": "local", "source": "D:/shared/skills/legacy", "computedHash": ""
    });
    write_file(&fx.lock_path(), &before.to_string());

    assert_eq!(fx.cli(&["install", "-a", "universal"]).exit_code, 1);
    let mut expected = before.clone();
    expected["skills"]["alpha"]["commit"] = serde_json::json!(commit);
    expected["skills"]["beta"]["commit"] = serde_json::json!(commit);
    assert_eq!(fx.read_lock(), expected);
}

#[test]
fn pins_an_explicitly_installed_internal_skill_even_when_a_root_skill_shares_its_name() {
    let fx = Fx::new();
    fx.publish1("v1");
    let skill_md = fx.repo.join(format!(
        "skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
    ));
    let internal = fs::read_to_string(&skill_md).unwrap().replace(
        "description: alpha",
        "description: alpha\nmetadata:\n  internal: true",
    );
    write_file(&skill_md, &internal);
    fx.git(&["commit", "-qam", "mark internal"]);
    let commit = fx.git(&["rev-parse", "HEAD"]);
    assert_eq!(fx.add().exit_code, 0);
    let installed = fx.installed_body("alpha");
    let mut lock = fx.read_lock();
    delete_commits(&mut lock);
    write_file(&fx.lock_path(), &lock.to_string());

    assert_eq!(fx.cli(&["install", "-a", "universal"]).exit_code, 0);
    assert_eq!(
        fx.lock_entry("alpha")["commit"].as_str(),
        Some(commit.as_str())
    );
    fx.clear_install();
    assert_eq!(
        fx.cli(&["experimental_install", "--frozen-lockfile"])
            .exit_code,
        0
    );
    assert_eq!(fx.installed_body("alpha"), installed);

    write_file(
        &fx.repo.join("SKILL.md"),
        &format!("{internal}different root skill\n"),
    );
    fx.git(&["add", "SKILL.md"]);
    fx.git(&["commit", "-qm", "add shadowing root skill"]);
    // The locked subpath keeps selecting skills/alpha (upstream #3268).
    let shadowed = fx.git(&["rev-parse", "HEAD"]);
    write_file(&fx.lock_path(), &lock.to_string());
    assert_eq!(fx.cli(&["install", "-a", "universal"]).exit_code, 0);
    assert_eq!(
        fx.lock_entry("alpha")["commit"].as_str(),
        Some(shadowed.as_str())
    );
    fx.clear_install();
    assert_eq!(
        fx.cli(&["install", "-a", "universal", "--frozen-lockfile"])
            .exit_code,
        0
    );
    assert_eq!(fx.installed_body("alpha"), installed);
}

#[test]
fn records_the_commit_in_the_global_lock_and_moves_it_forward_on_update() {
    let mut fx = Fx::new();
    let home = fx.root_path.join("home");
    fx.env
        .insert("HOME".into(), home.to_string_lossy().into_owned());
    let v1 = fx.publish1("v1");
    assert_eq!(
        fx.cli(&[
            "add",
            SOURCE,
            "--skill",
            "alpha",
            "-g",
            "-a",
            "universal",
            "-y"
        ])
        .exit_code,
        0
    );
    assert_eq!(
        fx.global_entry(&home, "alpha")["commit"].as_str(),
        Some(v1.as_str())
    );

    let v2 = fx.publish1("v2");
    assert_eq!(fx.cli(&["update", "-g", "-y"]).exit_code, 0);
    assert_eq!(
        fx.global_entry(&home, "alpha")["commit"].as_str(),
        Some(v2.as_str())
    );
}

fn only_updates_matching_project_skills(transport: &str) {
    let mut fx = Fx::new();
    let github = "example/skills";
    let ssh = format!("{transport}{github}.git");
    let other = "https://git.example.test/owner/another.git";
    for name in PROXY_ENV_VARS {
        if let Ok(value) = std::env::var(name) {
            fx.env.insert((*name).to_string(), value);
        }
    }
    let key0 = fx.env["GIT_CONFIG_KEY_0"].clone();
    fx.env.insert("GIT_CONFIG_COUNT".into(), "2".into());
    fx.env.insert("GIT_CONFIG_VALUE_0".into(), ssh.clone());
    fx.env.insert("GIT_CONFIG_KEY_1".into(), key0);
    fx.env.insert("GIT_CONFIG_VALUE_1".into(), other.into());
    fx.publish("initial", &["alpha", "beta", "unselected"]);
    fx.git(&["branch", "stable"]);
    assert_eq!(
        fx.cli(&[
            "add",
            &format!("{ssh}#stable"),
            "-s",
            "alpha",
            "beta",
            "-a",
            "universal",
            "-y"
        ])
        .exit_code,
        0
    );
    assert_eq!(
        fx.cli(&[
            "add",
            &format!("{other}#stable"),
            "-s",
            "unselected",
            "-a",
            "universal",
            "-y"
        ])
        .exit_code,
        0
    );
    fx.publish("default branch", &["alpha", "beta", "unselected"]);
    fx.git(&["checkout", "-q", "stable"]);
    let stable = fx.publish("stable branch", &["alpha", "beta", "unselected"]);
    let before = fx.read_lock();

    let invalid = fx.cli(&["update", "-p", "--source", github, "--lockfil-only"]);
    assert_eq!(invalid.exit_code, 1);
    assert!(
        invalid.stderr.contains("--lockfil-only"),
        "{}",
        invalid.stderr
    );
    assert!(
        !invalid
            .stderr
            .lines()
            .skip(1)
            .any(|l| l.trim_start().starts_with("at ")),
        "{}",
        invalid.stderr
    );
    assert_eq!(fx.read_lock(), before);

    let check = fx.cli(&[
        "check",
        "-p",
        "--source",
        &format!("https://github.com/{github}"),
    ]);
    assert_eq!(check.exit_code, 1);
    assert!(check
        .stdout
        .contains("2 skill(s) can be updated; run skills update with the same filters"));
    assert!(!check.stdout.contains("unselected has an update"));
    assert_eq!(fx.read_lock(), before);

    assert_eq!(
        fx.cli(&[
            "update",
            "-p",
            "-y",
            "--source",
            github,
            "alpha",
            "unselected"
        ])
        .exit_code,
        0
    );
    assert!(fx.installed_body("alpha").contains("stable branch"));
    assert!(fx.installed_body("beta").contains("initial"));
    assert!(fx.installed_body("unselected").contains("initial"));

    assert_eq!(
        fx.cli(&["update", "-p", "-y", &format!("--source={github}")])
            .exit_code,
        0
    );
    assert!(fx.installed_body("beta").contains("stable branch"));
    assert!(fx.installed_body("unselected").contains("initial"));
    assert_match_object(
        &fx.read_lock()["skills"],
        &serde_json::json!({
            "alpha": {"sourceUrl": ssh, "ref": "stable", "commit": stable},
            "beta": {"sourceUrl": ssh, "ref": "stable", "commit": stable},
            "unselected": before["skills"]["unselected"]
        }),
    );
}

#[test]
fn only_updates_matching_project_skills_via_git_at_github_com() {
    only_updates_matching_project_skills("git@github.com:");
}

#[test]
fn only_updates_matching_project_skills_via_ssh_github_com_443() {
    only_updates_matching_project_skills("ssh://git@ssh.github.com:443/");
}

#[test]
fn applies_the_source_filter_to_the_global_lock_without_reading_the_project_lock() {
    let mut fx = Fx::new();
    let home = fx.root_path.join("home");
    fx.env
        .insert("HOME".into(), home.to_string_lossy().into_owned());
    let other = "https://git.example.test/owner/another.git";
    let key0 = fx.env["GIT_CONFIG_KEY_0"].clone();
    fx.env.insert("GIT_CONFIG_COUNT".into(), "2".into());
    fx.env.insert("GIT_CONFIG_KEY_1".into(), key0);
    fx.env.insert("GIT_CONFIG_VALUE_1".into(), other.into());
    fx.publish("initial", &["alpha", "beta"]);
    assert_eq!(
        fx.cli(&["add", SOURCE, "-s", "alpha", "-g", "-a", "universal", "-y"])
            .exit_code,
        0
    );
    assert_eq!(
        fx.cli(&["add", other, "-s", "beta", "-g", "-a", "universal", "-y"])
            .exit_code,
        0
    );
    write_file(&fx.lock_path(), "invalid project lock");
    fx.publish("new content", &["alpha", "beta"]);

    assert_eq!(
        fx.cli(&["update", "--global", "--source", SOURCE, "-y"])
            .exit_code,
        0
    );
    let global_body = |name: &str| {
        fs::read_to_string(
            home.join(".agents")
                .join("skills")
                .join(name)
                .join("SKILL.md"),
        )
        .unwrap()
    };
    assert!(global_body("alpha").contains("new content"));
    assert!(global_body("beta").contains("initial"));
    assert_eq!(
        fs::read_to_string(fx.lock_path()).unwrap(),
        "invalid project lock"
    );
}

#[test]
fn suggests_source_when_a_positional_argument_looks_like_a_source() {
    let fx = Fx::new();
    fx.publish1("v1");
    assert_eq!(fx.add().exit_code, 0);

    let result = fx.cli(&["update", "-p", "-y", "owner/skills"]);
    assert_ok(&result);
    assert!(result
        .stdout
        .contains("skills update --source owner/skills"));
}

fn sync(fx: &Fx, flags: &[&str]) -> CliResult {
    let mut args = vec!["experimental_sync", "-y", "-a", "universal"];
    args.extend_from_slice(flags);
    fx.cli(&args)
}

fn declare(fx: &Fx, skills: serde_json::Value) {
    write_file(
        &fx.project.join("package.json"),
        &serde_json::json!({"name": "project", "skills": skills}).to_string(),
    );
}

#[test]
fn experimental_sync_restores_the_locked_commit_under_frozen_lockfile_after_upstream_moves_on() {
    let fx = Fx::new();
    declare(&fx, serde_json::json!([SOURCE]));
    let v1 = fx.publish1("v1");
    assert_eq!(sync(&fx, &["--no-frozen-lockfile"]).exit_code, 0);
    assert_eq!(fx.lock_entry("alpha")["commit"].as_str(), Some(v1.as_str()));
    let before = fs::read_to_string(fx.lock_path()).unwrap();

    fx.publish1("v2");
    fx.clear_install();

    assert_eq!(sync(&fx, &["--frozen-lockfile"]).exit_code, 0);
    assert!(fx.installed_body("alpha").contains("v1"));
    assert_eq!(fs::read_to_string(fx.lock_path()).unwrap(), before);
}

#[test]
fn experimental_sync_restores_each_skill_at_its_own_locked_commit() {
    let fx = Fx::new();
    declare(&fx, serde_json::json!([SOURCE]));
    fx.publish("v1", &["alpha", "beta"]);
    assert_eq!(sync(&fx, &["--no-frozen-lockfile"]).exit_code, 0);
    let alpha = fx.read_lock()["skills"]["alpha"].clone();
    fx.publish("v2", &["alpha", "beta"]);
    fx.clear_install();
    assert_eq!(sync(&fx, &["--no-frozen-lockfile"]).exit_code, 0);
    let mut lock = fx.read_lock();
    lock["skills"]["alpha"] = alpha;
    write_file(&fx.lock_path(), &lock.to_string());

    fx.publish("v3", &["alpha", "beta"]);
    fx.clear_install();

    assert_eq!(sync(&fx, &["--frozen-lockfile"]).exit_code, 0);
    assert!(fx.installed_body("alpha").contains("v1"));
    assert!(fx.installed_body("beta").contains("v2"));
}

#[test]
fn experimental_sync_still_fails_when_a_requested_skill_is_missing_from_the_lock() {
    let fx = Fx::new();
    declare(
        &fx,
        serde_json::json!([{"source": SOURCE, "skills": ["alpha"]}]),
    );
    fx.publish1("v1");
    assert_eq!(sync(&fx, &["--no-frozen-lockfile"]).exit_code, 0);

    fx.publish("v2", &["beta"]);
    declare(
        &fx,
        serde_json::json!([{"source": SOURCE, "skills": ["alpha", "beta"]}]),
    );

    let frozen = sync(&fx, &["--frozen-lockfile"]);
    assert_eq!(frozen.exit_code, 1);
    assert!(format!("{}{}", frozen.stdout, frozen.stderr).contains("beta"));
}
