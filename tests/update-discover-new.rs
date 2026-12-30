mod common;
use common::*;
use std::collections::HashMap;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{PathBuf, MAIN_SEPARATOR};
use std::process::Command;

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

    fn add_alpha_ok(&self) {
        assert_eq!(
            self.cli(&[
                "add",
                &self.url,
                "--skill",
                "alpha",
                "-a",
                "claude-code",
                "-y"
            ])
            .exit_code,
            0
        );
    }

    fn add_alpha_global_ok(&self) {
        assert_eq!(
            self.cli(&[
                "add",
                &self.url,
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
    }

    fn assert_project_skill_exists(&self, name: &str) {
        assert!(self
            .project
            .join(format!(
                ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}{name}{MAIN_SEPARATOR}SKILL.md"
            ))
            .exists());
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
    fx.add_alpha_ok();
    fx.skill("beta", "");
    fx.commit("beta");
    let without_discover = fx.cli(&["update", "-p", "-y"]);
    assert_ok(&without_discover);
    assert_stdout_contains(&without_discover, "1 new skill available");
    assert_stdout_contains(&without_discover, "beta");
    assert_stdout_contains(&without_discover, "skills update -p --discover");
    assert!(fx.project_lock().get("beta").is_none());
    let result = fx.cli(&["update", "-p", "-y", "--discover"]);
    assert_ok(&result);
    assert_stdout_not_contains(&result, "skills update -p --discover");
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
    fx.assert_project_skill_exists("beta");
}

#[cfg(unix)]
#[test]
fn leaves_an_unwritable_lock_and_install_paths_ready_to_retry() {
    if is_root() {
        return; // upstream: it.skipIf(process.platform === 'win32' || process.getuid?.() === 0)
    }
    let fx = Fx::new();
    fx.add_alpha_ok();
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
    fx.add_alpha_ok();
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
    fx.add_alpha_ok();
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
    fx.add_alpha_ok();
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
    fx.add_alpha_ok();
    let existing = fx.project.join(format!(
        ".aider-desk{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}beta"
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
    fx.add_alpha_ok();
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
    fx.add_alpha_ok();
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
    fx.add_alpha_ok();
    fx.skill("beta", "");
    write_file(
        &fx.repo.join(format!(".automations{MAIN_SEPARATOR}maintenance{MAIN_SEPARATOR}repo-only{MAIN_SEPARATOR}SKILL.md")),
        "---\nname: repo-only\ndescription: Maintainer workflow\n---\n",
    );
    fx.commit("Add a public skill and a maintainer workflow");

    let result = fx.cli(&["update", "-p", "-y", "--discover"]);

    assert_ok(&result);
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
    fx.add_alpha_ok();
    write_file(
        &fx.repo.join(format!(
            "skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
        )),
        "---\nname: renamed-alpha\ndescription: Updated alpha\n---\n",
    );
    fx.commit("change name at existing path");

    let result = fx.cli(&["update", "-p", "-y", "--discover"]);

    assert_ok(&result);
    assert_stdout_contains(&result, "Updated alpha");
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

    assert_ok(&result);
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
    fx.add_alpha_ok();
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

    assert_ok(&result);
    assert_match_object(
        &fx.project_lock()["beta"],
        &serde_json::json!({"ref": "other", "skillPath": "skills/beta/SKILL.md"}),
    );
}

#[test]
fn keeps_check_read_only_even_with_discover() {
    let fx = Fx::new();
    fx.add_alpha_ok();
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
    fx.add_alpha_global_ok();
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
    assert_ok(&without_discover);
    assert_stdout_contains(&without_discover, "1 new skill available");
    assert_stdout_contains(&without_discover, "beta");
    assert_stdout_contains(&without_discover, "skills update -g --discover");
    let result = fx.cli(&["update", "-g", "-y", "--discover"]);
    assert_ok(&result);
    assert_stdout_not_contains(&result, "skills update -g --discover");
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
    fx.add_alpha_global_ok();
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
fn syncs_global_plugin_groups_from_a_clone_and_keeps_groups_the_root_manifest_cannot_explain() {
    let fx = Fx::new();
    let plugin = |dir: &str, name: &str, skills: &[&str]| {
        write_file(
            &fx.repo.join(dir).join(".claude-plugin").join("plugin.json"),
            &serde_json::json!({ "name": name, "skills": skills }).to_string(),
        );
    };
    for name in ["beta", "gamma", "mirrored"] {
        fx.skill(name, "");
    }
    // `add` also groups a skill by a same-named copy, or by a nested manifest for a tree URL.
    copy_dir(
        &fx.repo.join("skills/mirrored"),
        &fx.repo.join("other/copy"),
    );
    // A folder name alone does not make a copy.
    copy_dir(&fx.repo.join("skills/beta"), &fx.repo.join("other/gamma"));
    write_file(
        &fx.repo.join("tools/skills/nested/SKILL.md"),
        "---\nname: nested\ndescription: nested\n---\n",
    );
    plugin("tools", "tools", &["./skills/nested"]);
    plugin(
        "",
        "demo",
        &[
            "./skills/alpha",
            "./skills/beta",
            "./other/copy",
            "./other/gamma",
        ],
    );
    fx.commit("plugins");

    let locked = |skill_dir: &str, plugin_name: Option<&str>| {
        let source = fx.repo.join(skill_dir);
        let name = source.file_name().unwrap();
        copy_dir(&source, &fx.home.join(".claude").join("skills").join(name));
        let mut entry = serde_json::json!({
            "source": fx.url, "sourceUrl": fx.url, "sourceType": "git",
            "skillPath": format!("{skill_dir}/SKILL.md"),
            "skillFolderHash": skills::lock::local::compute_skill_folder_hash(&source).unwrap(),
            "installedAt": "", "updatedAt": "",
        });
        if let Some(plugin_name) = plugin_name {
            entry["pluginName"] = plugin_name.into();
        }
        entry
    };
    write_file(
        &fx.global_lock_path(),
        &serde_json::json!({ "version": 3, "skills": {
            "alpha": locked("skills/alpha", None),
            "beta": locked("skills/beta", Some("old-name")),
            "gamma": locked("skills/gamma", Some("demo")),
            "mirrored": locked("skills/mirrored", Some("demo")),
            "nested": locked("tools/skills/nested", Some("tools")),
        }})
        .to_string(),
    );
    let groups = || {
        let lock: serde_json::Value =
            serde_json::from_str(&read_text(&fx.global_lock_path())).unwrap();
        ["alpha", "beta", "gamma", "mirrored", "nested"].map(|name| {
            lock["skills"][name]["pluginName"]
                .as_str()
                .map(str::to_string)
        })
    };
    let before = groups();
    assert_ok_both(&fx.cli(&["check", "-g"]));
    assert_eq!(groups(), before);

    let synced = [
        Some("demo"),
        Some("demo"),
        None,
        Some("demo"),
        Some("tools"),
    ]
    .map(|group| group.map(str::to_string));
    assert_ok_both(&fx.cli(&["update", "-g", "-y"]));
    assert_eq!(groups(), synced);

    for broken in [
        r#"{ "name": "demo", }"#,
        r#"{ "name": "demo", "skills": [1] }"#,
    ] {
        write_file(&fx.repo.join(".claude-plugin/plugin.json"), broken);
        fx.commit("broken manifest");
        assert_ok_both(&fx.cli(&["update", "-g", "-y"]));
        assert_eq!(groups(), synced);
    }
}

#[test]
fn keeps_different_global_source_urls_separate_even_if_their_normalized_names_match() {
    let fx = Fx::new();
    fs::create_dir_all(fx.home.join(".claude")).unwrap();
    fx.add_alpha_global_ok();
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

#[test]
fn update_discover_limits_new_skills_to_configured_agents() {
    let fx = Fx::new();
    write_file(
        &fx.project.join("skills.config.yaml"),
        "agents:\n  include: [codex]\n",
    );
    assert_eq!(fx.cli(&["add", &fx.url, "-a", "codex", "-y"]).exit_code, 0);
    fx.skill("beta", "");
    fx.commit("beta");

    let result = fx.cli(&["update", "-p", "-y", "--discover"]);
    assert_eq!(result.exit_code, 0, "{}", result.stderr);
    let lock: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(fx.project.join("skills-lock.json")).unwrap())
            .unwrap();
    assert!(lock["skills"].get("beta").is_some(), "{lock}");
    let beta_md = fx.project.join(format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}beta{MAIN_SEPARATOR}SKILL.md"
    ));
    assert!(fs::read_to_string(&beta_md).unwrap().contains("name: beta"));
    assert!(!fx
        .project
        .join(format!(".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}beta"))
        .exists());
}

#[test]
fn update_discover_restores_for_allowed_agent_when_host_excluded() {
    let fx = Fx::new();
    fs::create_dir_all(fx.home.join(".claude")).unwrap();
    write_file(
        &fx.project.join("skills.config.yaml"),
        "agents:\n  include: [claude-code]\n",
    );
    let env = env_of(&[("HOME", fx.home.to_str().unwrap()), ("AI_AGENT", "codex")]);
    let added = run_cli(
        &["add", &fx.url, "-y"],
        Some(&fx.project),
        Some(&env),
        None,
        None,
    );
    assert_eq!(added.exit_code, 0, "{} {}", added.stdout, added.stderr);
    fs::remove_dir_all(fx.project.join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    )))
    .unwrap();
    fx.skill("beta", "");
    fx.commit("beta");

    let result = run_cli(
        &["update", "-p", "-y", "--discover"],
        Some(&fx.project),
        Some(&env),
        None,
        None,
    );
    assert_eq!(result.exit_code, 0, "{} {}", result.stdout, result.stderr);
    let lock: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(fx.project.join("skills-lock.json")).unwrap())
            .unwrap();
    let mut keys: Vec<&str> = lock["skills"]
        .as_object()
        .unwrap()
        .keys()
        .map(|k| k.as_str())
        .collect();
    keys.sort();
    assert_eq!(keys, ["alpha", "beta"]);
    for name in ["alpha", "beta"] {
        assert!(
            fx.project
                .join(format!(
                    ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}{name}{MAIN_SEPARATOR}SKILL.md"
                ))
                .exists(),
            "{name}"
        );
        assert!(
            !fx.project
                .join(format!(
                    ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}{name}"
                ))
                .exists(),
            "{name}"
        );
    }
}

#[test]
fn reports_newly_discovered_skills_in_update_json() {
    for scope in ["project", "global"] {
        let fx = Fx::new();
        let flag = if scope == "global" { "-g" } else { "-p" };
        if scope == "global" {
            fx.add_alpha_global_ok();
        } else {
            fx.add_alpha_ok();
        }
        let locked = || {
            if scope == "global" {
                serde_json::from_str::<serde_json::Value>(
                    &fs::read_to_string(fx.global_lock_path()).unwrap(),
                )
                .unwrap()["skills"]
                    .clone()
            } else {
                fx.project_lock()
            }
        };
        fx.skill("beta", "");
        fx.commit("beta");

        let result = fx.cli(&["update", flag, "-y", "--discover", "--json"]);
        assert_eq!(result.exit_code, 0, "{scope}: {}", out(&result));
        let locked = locked();
        let hash_key = if scope == "global" {
            "skillFolderHash"
        } else {
            "computedHash"
        };
        let expected = |name: &str, status: &str| {
            serde_json::json!({
                "name": name, "scope": scope, "source": locked[name]["source"],
                "status": status, "hash": locked[name][hash_key],
            })
        };
        assert!(locked["beta"].is_object(), "{scope}: {locked}");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&result.stdout).unwrap(),
            serde_json::json!([expected("alpha", "up_to_date"), expected("beta", "updated")]),
            "{scope}"
        );
    }
}

#[cfg(unix)]
#[test]
fn reports_a_discovered_skill_that_cannot_be_recorded_in_update_json() {
    if is_root() {
        return;
    }
    let fx = Fx::new();
    fx.add_alpha_ok();
    fx.skill("beta", "");
    fx.commit("beta");
    let lock_path = fx.project.join("skills-lock.json");
    fs::set_permissions(&lock_path, fs::Permissions::from_mode(0o444)).unwrap();
    let result = fx.cli(&["update", "-p", "-y", "--discover", "--json"]);
    fs::set_permissions(&lock_path, fs::Permissions::from_mode(0o644)).unwrap();

    assert_eq!(result.exit_code, 1, "{}", out(&result));
    assert!(fx.project_lock().get("beta").is_none());
    let entries: serde_json::Value = serde_json::from_str(&result.stdout).unwrap();
    let beta = &entries[1];
    assert_eq!(beta["name"], "beta", "{entries}");
    assert_eq!(beta["source"], fx.project_lock()["alpha"]["source"]);
    assert_eq!(beta["status"], "failed");
    assert_eq!(beta["hash"], serde_json::Value::Null);
    assert!(beta["error"]
        .as_str()
        .unwrap()
        .contains("installation or lock update failed"));
}
