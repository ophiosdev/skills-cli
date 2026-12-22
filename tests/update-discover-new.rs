mod common;
use common::*;
use std::collections::HashMap;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf, MAIN_SEPARATOR};
use std::process::Command;

fn file_url(path: &Path) -> String {
    format!("file://{}", path.display())
}

fn assert_match_object(actual: &serde_json::Value, expected: &serde_json::Value) {
    match (actual, expected) {
        (serde_json::Value::Object(a), serde_json::Value::Object(e)) => {
            for (k, ev) in e {
                let av = a
                    .get(k)
                    .unwrap_or_else(|| panic!("missing key {k} in {actual}"));
                assert_match_object(av, ev);
            }
        }
        (a, e) => assert_eq!(a, e),
    }
}

fn is_root() -> bool {
    Command::new("id")
        .arg("-u")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "0")
        .unwrap_or(false)
}

struct Fx {
    _root: tempfile::TempDir,
    root_path: PathBuf,
    repo: PathBuf,
    project: PathBuf,
    home: PathBuf,
    url: String,
}

impl Fx {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("tempdir");
        let root_path = root.path().to_path_buf();
        let repo = root_path.join("repo");
        let project = root_path.join("project");
        let home = root_path.join("home");
        fs::create_dir_all(&repo).unwrap();
        fs::create_dir_all(project.join(".claude")).unwrap();
        fs::create_dir_all(&home).unwrap();
        let fx = Self {
            url: file_url(&repo),
            _root: root,
            root_path,
            repo,
            project,
            home,
        };
        fx.git(&["init", "-q"]);
        fx.skill("alpha", "");
        fx.commit("alpha");
        fx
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

    fn skill(&self, name: &str, metadata: &str) {
        write_file(
            &self.repo.join("skills").join(name).join("SKILL.md"),
            &format!("---\nname: {name}\ndescription: {name}\n{metadata}---\n"),
        );
    }

    fn commit(&self, message: &str) {
        self.git(&["add", "."]);
        self.git(&["commit", "-q", "-m", message]);
    }

    fn home_env(&self) -> HashMap<String, String> {
        env_of(&[("HOME", self.home.to_str().unwrap())])
    }

    fn cli(&self, args: &[&str]) -> CliResult {
        let env = self.home_env();
        run_cli(args, Some(&self.project), Some(&env), None, None)
    }

    fn project_lock(&self) -> serde_json::Value {
        serde_json::from_str::<serde_json::Value>(
            &fs::read_to_string(self.project.join("skills-lock.json")).unwrap(),
        )
        .unwrap()["skills"]
            .clone()
    }

    fn global_lock_path(&self) -> PathBuf {
        self.home
            .join(".local")
            .join("state")
            .join("skills")
            .join(".skill-lock.json")
    }
}

#[test]
fn installs_new_skills_only_when_discover_is_supplied_recording_source_and_ref() {
    let fx = Fx::new();
    assert_eq!(
        fx.cli(&[
            "add",
            &fx.url,
            "--skill",
            "alpha",
            "-a",
            "claude-code",
            "-y"
        ])
        .exit_code,
        0
    );
    fx.skill("beta", "");
    fx.commit("beta");
    let without_discover = fx.cli(&["update", "-p", "-y"]);
    assert_eq!(without_discover.exit_code, 0);
    assert!(without_discover.stdout.contains("1 new skill available"));
    assert!(without_discover.stdout.contains("beta"));
    assert!(without_discover
        .stdout
        .contains("skills update -p --discover"));
    assert!(fx.project_lock().get("beta").is_none());
    let result = fx.cli(&["update", "-p", "-y", "--discover"]);
    assert_eq!(result.exit_code, 0);
    assert!(!result.stdout.contains("skills update -p --discover"));
    assert_match_object(
        &fx.project_lock()["beta"],
        &serde_json::json!({
            "sourceType": "git", "sourceUrl": fx.url, "skillPath": "skills/beta/SKILL.md"
        }),
    );
    let lock = fx.project_lock();
    let commit = lock["beta"]["commit"].as_str().unwrap_or("");
    assert_eq!(commit.len(), 40);
    assert!(commit.chars().all(|c| c.is_ascii_hexdigit()));
    assert!(fx
        .project
        .join(format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}beta{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
}

#[cfg(unix)]
#[test]
fn leaves_an_unwritable_lock_and_install_paths_ready_to_retry() {
    if is_root() {
        return; // upstream: it.skipIf(process.platform === 'win32' || process.getuid?.() === 0)
    }
    let fx = Fx::new();
    assert_eq!(
        fx.cli(&[
            "add",
            &fx.url,
            "--skill",
            "alpha",
            "-a",
            "claude-code",
            "-y"
        ])
        .exit_code,
        0
    );
    fx.skill("beta", "");
    fx.commit("beta");
    let lock_path = fx.project.join("skills-lock.json");
    let installed = fx.project.join(format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}beta{MAIN_SEPARATOR}SKILL.md"
    ));
    fs::set_permissions(&lock_path, fs::Permissions::from_mode(0o444)).unwrap();
    let result = fx.cli(&["update", "-p", "-y", "--discover"]);
    fs::set_permissions(&lock_path, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(result.exit_code, 1);
    assert!(fx.project_lock().get("beta").is_none());
    assert!(!installed.exists());

    assert_eq!(fx.cli(&["update", "-p", "-y", "--discover"]).exit_code, 0);
    assert!(installed.exists());
    assert!(fx.project_lock().get("beta").is_some());
}

#[test]
fn updates_a_locked_skill_below_the_discovery_depth_while_installing_a_new_skill() {
    let fx = Fx::new();
    assert_eq!(
        fx.cli(&[
            "add",
            &fx.url,
            "--skill",
            "alpha",
            "-a",
            "claude-code",
            "-y"
        ])
        .exit_code,
        0
    );
    let skill_path = "docs/a/b/c/d/e/f/alpha/SKILL.md";
    fs::create_dir_all(fx.repo.join(skill_path).parent().unwrap()).unwrap();
    let _ = fs::remove_dir_all(fx.repo.join(format!("skills{MAIN_SEPARATOR}alpha")));
    write_file(
        &fx.repo.join(skill_path),
        "---\nname: alpha\ndescription: Updated alpha\n---\n",
    );
    fx.skill("beta", "");
    fx.commit("move alpha and add beta");

    let remote = "https://github.com/example/repo.git";
    let lock_path = fx.project.join("skills-lock.json");
    let mut lock: serde_json::Value =
        serde_json::from_str::<serde_json::Value>(&fs::read_to_string(&lock_path).unwrap())
            .unwrap();
    lock["skills"]["alpha"]["source"] = serde_json::json!("example/repo");
    lock["skills"]["alpha"]["sourceType"] = serde_json::json!("github");
    lock["skills"]["alpha"]["sourceUrl"] = serde_json::json!(remote);
    lock["skills"]["alpha"]["skillPath"] = serde_json::json!(skill_path);
    write_file(&lock_path, &lock.to_string());

    let key0 = format!("url.{}.insteadOf", fx.url);
    let env = env_of(&[
        ("HOME", fx.home.to_str().unwrap()),
        ("GIT_CONFIG_COUNT", "1"),
        ("GIT_CONFIG_KEY_0", key0.as_str()),
        ("GIT_CONFIG_VALUE_0", remote),
    ]);
    let result = run_cli(
        &["update", "-p", "-y", "--discover"],
        Some(&fx.project),
        Some(&env),
        None,
        None,
    );

    assert_eq!(result.exit_code, 0, "{}", result.stderr);
    assert!(fs::read_to_string(fx.project.join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
    )))
    .unwrap()
    .contains("Updated alpha"));
    assert_eq!(
        fx.project_lock()["alpha"]["skillPath"].as_str(),
        Some(skill_path)
    );
    assert_eq!(
        fx.project_lock()["beta"]["skillPath"].as_str(),
        Some("skills/beta/SKILL.md")
    );
}

#[test]
fn does_not_overwrite_a_pre_existing_untracked_directory() {
    let fx = Fx::new();
    assert_eq!(
        fx.cli(&[
            "add",
            &fx.url,
            "--skill",
            "alpha",
            "-a",
            "claude-code",
            "-y"
        ])
        .exit_code,
        0
    );
    let existing = fx
        .project
        .join(format!(".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}beta"));
    write_file(&existing.join("notes.txt"), "keep me");
    fx.skill("beta", "");
    fx.commit("beta");
    fx.cli(&["update", "-p", "-y", "--discover"]);
    assert_eq!(
        fs::read_to_string(existing.join("notes.txt")).unwrap(),
        "keep me"
    );
    assert!(fx.project_lock().get("beta").is_none());
}

#[test]
fn does_not_automatically_install_internal_skills() {
    let fx = Fx::new();
    assert_eq!(
        fx.cli(&[
            "add",
            &fx.url,
            "--skill",
            "alpha",
            "-a",
            "claude-code",
            "-y"
        ])
        .exit_code,
        0
    );
    fx.skill("beta", "metadata:\n  internal: true\n");
    fx.commit("internal");
    let env = env_of(&[
        ("HOME", fx.home.to_str().unwrap()),
        ("INSTALL_INTERNAL_SKILLS", "1"),
    ]);
    run_cli(
        &["update", "-p", "-y", "--discover"],
        Some(&fx.project),
        Some(&env),
        None,
        None,
    );
    assert!(fx.project_lock().get("beta").is_none());
}

#[test]
fn keeps_an_untracked_skill_in_another_agent_directory() {
    let fx = Fx::new();
    assert_eq!(
        fx.cli(&[
            "add",
            &fx.url,
            "--skill",
            "alpha",
            "-a",
            "claude-code",
            "-y"
        ])
        .exit_code,
        0
    );
    let existing = fx.project.join(format!(
        ".windsurf{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}beta"
    ));
    write_file(&existing.join("SKILL.md"), "my own skill");
    fx.skill("beta", "");
    fx.commit("beta");
    let result = fx.cli(&["update", "-p", "-y", "--discover"]);
    assert!(
        result.stderr.contains("install path already exists"),
        "{}",
        result.stderr
    );
    assert_eq!(
        fs::read_to_string(existing.join("SKILL.md")).unwrap(),
        "my own skill"
    );
    assert!(fx.project_lock().get("beta").is_none());
}

#[cfg(unix)]
#[test]
fn does_not_install_through_a_project_skills_directory_linked_outside_the_project() {
    let fx = Fx::new();
    assert_eq!(
        fx.cli(&[
            "add",
            &fx.url,
            "--skill",
            "alpha",
            "-a",
            "claude-code",
            "-y"
        ])
        .exit_code,
        0
    );
    let outside = fx.root_path.join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::create_dir_all(fx.project.join(".agents")).unwrap();
    symlink(
        &outside,
        fx.project.join(format!(".agents{MAIN_SEPARATOR}skills")),
    )
    .unwrap();
    fx.skill("beta", "");
    fx.commit("beta");

    let result = fx.cli(&["update", "-p", "-y", "--discover"]);

    assert!(
        result.stderr.contains("outside the project"),
        "{}",
        result.stderr
    );
    assert!(!outside.join("beta").exists());
    assert!(fx.project_lock().get("beta").is_none());
}

#[test]
fn does_not_choose_between_duplicate_upstream_names() {
    let fx = Fx::new();
    assert_eq!(
        fx.cli(&[
            "add",
            &fx.url,
            "--skill",
            "alpha",
            "-a",
            "claude-code",
            "-y"
        ])
        .exit_code,
        0
    );
    fx.skill("beta", "");
    let duplicate = fx.repo.join(format!("elsewhere{MAIN_SEPARATOR}other-beta"));
    write_file(
        &duplicate.join("SKILL.md"),
        "---\nname: beta\ndescription: different\n---\n",
    );
    fx.commit("duplicate beta");
    let result = fx.cli(&["update", "-p", "-y", "--discover"]);
    assert!(
        result.stderr.contains("multiple discovered skills"),
        "{}",
        result.stderr
    );
    assert!(fx.project_lock().get("beta").is_none());
}

#[test]
fn installs_only_skills_that_regular_add_discovery_would_find() {
    let fx = Fx::new();
    assert_eq!(
        fx.cli(&[
            "add",
            &fx.url,
            "--skill",
            "alpha",
            "-a",
            "claude-code",
            "-y"
        ])
        .exit_code,
        0
    );
    fx.skill("beta", "");
    write_file(
        &fx.repo.join(format!(".automations{MAIN_SEPARATOR}maintenance{MAIN_SEPARATOR}repo-only{MAIN_SEPARATOR}SKILL.md")),
        "---\nname: repo-only\ndescription: Maintainer workflow\n---\n",
    );
    fx.commit("Add a public skill and a maintainer workflow");

    let result = fx.cli(&["update", "-p", "-y", "--discover"]);

    assert_eq!(result.exit_code, 0);
    let lock = fx.project_lock();
    let mut keys: Vec<&str> = lock
        .as_object()
        .unwrap()
        .keys()
        .map(|k| k.as_str())
        .collect();
    keys.sort();
    assert_eq!(keys, vec!["alpha", "beta"]);
}

#[test]
fn does_not_re_add_the_original_name_of_a_renamed_tracked_skill() {
    let fx = Fx::new();
    assert_eq!(
        fx.cli(&[
            "add",
            &fx.url,
            "--skill",
            "alpha",
            "--rename",
            "alias",
            "-a",
            "claude-code",
            "-y"
        ])
        .exit_code,
        0
    );
    fx.skill("beta", "");
    fx.commit("beta");
    fx.cli(&["update", "-p", "-y", "--discover"]);
    assert!(fx.project_lock().get("alias").is_some());
    assert!(fx.project_lock().get("alpha").is_none());
    assert!(fx.project_lock().get("beta").is_some());
}

#[test]
fn does_not_guess_when_tracked_skills_use_different_install_modes() {
    let fx = Fx::new();
    fx.skill("gamma", "");
    fx.commit("gamma");
    assert_eq!(
        fx.cli(&[
            "add",
            &fx.url,
            "--skill",
            "alpha",
            "gamma",
            "-a",
            "claude-code",
            "-y"
        ])
        .exit_code,
        0
    );
    let lock_path = fx.project.join("skills-lock.json");
    let mut locked: serde_json::Value =
        serde_json::from_str::<serde_json::Value>(&fs::read_to_string(&lock_path).unwrap())
            .unwrap();
    locked["skills"]["gamma"]["installMode"] = serde_json::json!("copy");
    write_file(&lock_path, &locked.to_string());
    fx.skill("beta", "");
    fx.commit("beta");

    let result = fx.cli(&["update", "-p", "-y", "--discover"]);

    assert!(
        result.stderr.contains("different install placements"),
        "{}",
        result.stderr
    );
    assert!(fx.project_lock().get("beta").is_none());
}

#[test]
fn does_not_add_a_second_lock_entry_when_a_tracked_file_changes_its_skill_name() {
    let fx = Fx::new();
    assert_eq!(
        fx.cli(&[
            "add",
            &fx.url,
            "--skill",
            "alpha",
            "-a",
            "claude-code",
            "-y"
        ])
        .exit_code,
        0
    );
    write_file(
        &fx.repo.join(format!(
            "skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
        )),
        "---\nname: renamed-alpha\ndescription: Updated alpha\n---\n",
    );
    fx.commit("change name at existing path");

    let result = fx.cli(&["update", "-p", "-y", "--discover"]);

    assert_eq!(result.exit_code, 0);
    assert!(result.stdout.contains("Updated alpha"));
    let lock = fx.project_lock();
    let keys: Vec<&String> = lock.as_object().unwrap().keys().collect();
    assert_eq!(keys, vec!["alpha"]);
}

#[test]
fn does_not_install_a_second_copy_when_update_relocates_a_tracked_skill() {
    let fx = Fx::new();
    fx.skill("team_tools", "");
    fx.commit("Add team tools");
    assert_eq!(
        fx.cli(&[
            "add",
            &fx.url,
            "--skill",
            "team_tools",
            "--rename",
            "team-alias",
            "-a",
            "claude-code",
            "-y",
        ])
        .exit_code,
        0
    );
    fs::rename(
        fx.repo.join(format!("skills{MAIN_SEPARATOR}team_tools")),
        fx.repo.join(format!("skills{MAIN_SEPARATOR}team-tools")),
    )
    .unwrap();
    fx.skill("team-tools", "");
    fx.commit("Move the skill to its canonical slug");

    let result = fx.cli(&["update", "-p", "-y", "--discover"]);

    assert_eq!(result.exit_code, 0);
    assert_eq!(
        fx.project_lock()["team-alias"]["skillPath"].as_str(),
        Some("skills/team-tools/SKILL.md")
    );
    assert!(fx.project_lock().get("team-tools").is_none());
}

#[test]
fn discovers_from_each_tracked_ref_and_records_the_ref_that_supplied_the_skill() {
    let fx = Fx::new();
    let base = fx.git(&["symbolic-ref", "--short", "HEAD"]);
    assert_eq!(
        fx.cli(&[
            "add",
            &fx.url,
            "--skill",
            "alpha",
            "-a",
            "claude-code",
            "-y"
        ])
        .exit_code,
        0
    );
    fx.git(&["checkout", "-qb", "other"]);
    fx.skill("gamma", "");
    fx.commit("gamma");
    let lock_path = fx.project.join("skills-lock.json");
    let mut locked: serde_json::Value =
        serde_json::from_str::<serde_json::Value>(&fs::read_to_string(&lock_path).unwrap())
            .unwrap();
    let mut gamma = locked["skills"]["alpha"].clone();
    gamma["ref"] = serde_json::json!("other");
    gamma["skillPath"] = serde_json::json!("skills/gamma/SKILL.md");
    gamma["computedHash"] = serde_json::json!(skills::skills::hash::compute_skill_folder_hash(
        &fx.repo.join(format!("skills{MAIN_SEPARATOR}gamma"))
    )
    .unwrap());
    locked["skills"]["gamma"] = gamma;
    write_file(&lock_path, &locked.to_string());
    fx.skill("beta", "");
    fx.commit("beta on other");
    fx.git(&["checkout", "-q", &base]);

    let result = fx.cli(&["update", "-p", "-y", "--discover"]);

    assert_eq!(result.exit_code, 0);
    assert_match_object(
        &fx.project_lock()["beta"],
        &serde_json::json!({"ref": "other", "skillPath": "skills/beta/SKILL.md"}),
    );
}

#[test]
fn keeps_check_read_only_even_with_discover() {
    let fx = Fx::new();
    assert_eq!(
        fx.cli(&[
            "add",
            &fx.url,
            "--skill",
            "alpha",
            "-a",
            "claude-code",
            "-y"
        ])
        .exit_code,
        0
    );
    let before = fs::read_to_string(fx.project.join("skills-lock.json")).unwrap();
    fx.skill("beta", "");
    fx.commit("beta");
    assert_eq!(fx.cli(&["check", "-p", "-y", "--discover"]).exit_code, 0);
    assert_eq!(
        fs::read_to_string(fx.project.join("skills-lock.json")).unwrap(),
        before
    );
    assert!(!fx
        .project
        .join(format!(".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}beta"))
        .exists());
}

#[test]
fn also_installs_newly_discovered_skills_in_global_scope() {
    let fx = Fx::new();
    fs::create_dir_all(fx.home.join(".claude")).unwrap();
    assert_eq!(
        fx.cli(&[
            "add",
            &fx.url,
            "--skill",
            "alpha",
            "-a",
            "claude-code",
            "-g",
            "-y"
        ])
        .exit_code,
        0
    );
    let lock_path = fx.global_lock_path();
    write_file(
        &lock_path,
        &serde_json::json!({
            "version": 3,
            "skills": {
                "alpha": {
                    "source": fx.url, "sourceUrl": fx.url, "sourceType": "git",
                    "skillPath": "skills/alpha/SKILL.md",
                    "skillFolderHash": skills::skills::hash::compute_skill_folder_hash(
                        &fx.repo.join(format!("skills{MAIN_SEPARATOR}alpha"))
                    ).unwrap(),
                    "installedAt": "", "updatedAt": ""
                }
            }
        })
        .to_string(),
    );
    fx.skill("beta", "");
    fx.commit("beta");
    let without_discover = fx.cli(&["update", "-g", "-y"]);
    assert_eq!(without_discover.exit_code, 0);
    assert!(without_discover.stdout.contains("1 new skill available"));
    assert!(without_discover.stdout.contains("beta"));
    assert!(without_discover
        .stdout
        .contains("skills update -g --discover"));
    let result = fx.cli(&["update", "-g", "-y", "--discover"]);
    assert_eq!(result.exit_code, 0);
    assert!(!result.stdout.contains("skills update -g --discover"));
    let lock: serde_json::Value =
        serde_json::from_str::<serde_json::Value>(&fs::read_to_string(&lock_path).unwrap())
            .unwrap();
    assert_match_object(
        &lock["skills"]["beta"],
        &serde_json::json!({
            "sourceType": "git", "sourceUrl": fx.url, "skillPath": "skills/beta/SKILL.md"
        }),
    );
}

#[test]
fn records_git_tree_hashes_and_plugin_names_for_newly_discovered_global_github_skills() {
    let fx = Fx::new();
    fs::create_dir_all(fx.home.join(".claude")).unwrap();
    assert_eq!(
        fx.cli(&[
            "add",
            &fx.url,
            "--skill",
            "alpha",
            "-a",
            "claude-code",
            "-g",
            "-y"
        ])
        .exit_code,
        0
    );
    let tree = |name: &str| fx.git(&["rev-parse", &format!("HEAD:skills/{name}")]);
    let remote = "https://github.com/example/repo.git";
    let lock_path = fx.global_lock_path();
    write_file(
        &lock_path,
        &serde_json::json!({
            "version": 3,
            "skills": {
                "alpha": {
                    "source": "example/repo", "sourceUrl": remote, "sourceType": "github",
                    "skillPath": "skills/alpha/SKILL.md", "skillFolderHash": tree("alpha"),
                    "installedAt": "", "updatedAt": ""
                }
            }
        })
        .to_string(),
    );
    fx.skill("beta", "");
    write_file(
        &fx.repo
            .join(format!(".claude-plugin{MAIN_SEPARATOR}plugin.json")),
        &serde_json::json!({"name": "demo-plugin", "skills": ["./skills/alpha", "./skills/beta"]})
            .to_string(),
    );
    fx.commit("plugin adds beta");
    let key0 = format!("url.{}.insteadOf", fx.url);
    let env = env_of(&[
        ("HOME", fx.home.to_str().unwrap()),
        ("GIT_CONFIG_COUNT", "1"),
        ("GIT_CONFIG_KEY_0", key0.as_str()),
        ("GIT_CONFIG_VALUE_0", remote),
    ]);
    let result = run_cli(
        &["update", "-g", "-y", "--discover"],
        Some(&fx.project),
        Some(&env),
        None,
        None,
    );

    assert_eq!(result.exit_code, 0, "{}\n{}", result.stdout, result.stderr);
    let locked: serde_json::Value =
        serde_json::from_str::<serde_json::Value>(&fs::read_to_string(&lock_path).unwrap())
            .unwrap()["skills"]
            .clone();
    assert_match_object(
        &locked["beta"],
        &serde_json::json!({
            "source": "example/repo", "sourceType": "github",
            "skillPath": "skills/beta/SKILL.md", "skillFolderHash": tree("beta"),
            "pluginName": "demo-plugin"
        }),
    );
}

#[test]
fn keeps_different_global_source_urls_separate_even_if_their_normalized_names_match() {
    let fx = Fx::new();
    fs::create_dir_all(fx.home.join(".claude")).unwrap();
    assert_eq!(
        fx.cli(&[
            "add",
            &fx.url,
            "--skill",
            "alpha",
            "-a",
            "claude-code",
            "-g",
            "-y"
        ])
        .exit_code,
        0
    );
    let other = fx.root_path.join("other");
    let clone_out = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t", "clone", "-q"])
        .arg(&fx.repo)
        .arg(&other)
        .output()
        .unwrap();
    assert!(
        clone_out.status.success(),
        "{}",
        String::from_utf8_lossy(&clone_out.stderr)
    );
    let other_dir = other.join(format!("skills{MAIN_SEPARATOR}gamma"));
    write_file(
        &other_dir.join("SKILL.md"),
        "---\nname: gamma\ndescription: gamma\n---\n",
    );
    let git_other = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(&other)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git_other(&["add", "."]);
    git_other(&["commit", "-qm", "gamma"]);
    copy_dir(
        &other_dir,
        &fx.home.join(format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}gamma"
        )),
    );
    let other_url = file_url(&other);
    let lock_path = fx.global_lock_path();
    let entry = serde_json::json!({"source": "same/name", "sourceType": "git", "installedAt": "", "updatedAt": ""});
    let mut alpha = entry.clone();
    alpha["sourceUrl"] = serde_json::json!(fx.url);
    alpha["skillPath"] = serde_json::json!("skills/alpha/SKILL.md");
    alpha["skillFolderHash"] = serde_json::json!(skills::skills::hash::compute_skill_folder_hash(
        &fx.repo.join(format!("skills{MAIN_SEPARATOR}alpha"))
    )
    .unwrap());
    let mut gamma = entry;
    gamma["sourceUrl"] = serde_json::json!(other_url);
    gamma["skillPath"] = serde_json::json!("skills/gamma/SKILL.md");
    gamma["skillFolderHash"] =
        serde_json::json!(skills::skills::hash::compute_skill_folder_hash(&other_dir).unwrap());
    write_file(
        &lock_path,
        &serde_json::json!({"version": 3, "skills": {"alpha": alpha, "gamma": gamma}}).to_string(),
    );
    fx.skill("beta", "");
    fx.commit("beta");

    let result = fx.cli(&["update", "-g", "-y", "--discover"]);

    assert_eq!(result.exit_code, 0, "{}\n{}", result.stdout, result.stderr);
    let locked: serde_json::Value =
        serde_json::from_str::<serde_json::Value>(&fs::read_to_string(&lock_path).unwrap())
            .unwrap()["skills"]
            .clone();
    assert_match_object(
        &locked["beta"],
        &serde_json::json!({"sourceUrl": fx.url, "skillPath": "skills/beta/SKILL.md"}),
    );
    assert_eq!(
        locked["gamma"]["sourceUrl"].as_str(),
        Some(other_url.as_str())
    );
}

fn copy_dir(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for entry in fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let target = dst.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}
