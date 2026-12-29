mod common;
use common::*;
use std::collections::HashMap;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf, MAIN_SEPARATOR};
use std::process::Command;

const SKILL_MD: &str = "---\nname: alpha\ndescription: alpha\n---\n# alpha\n";

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_type().map(|t| t.is_dir()).unwrap_or(false)
                && !entry.file_type().map(|t| t.is_symlink()).unwrap_or(false)
            {
                collect_files(&path, out);
            } else {
                out.push(path);
            }
        }
    }
}

struct Fx {
    _root: tempfile::TempDir,
    root_path: PathBuf,
    repo: PathBuf,
    project: PathBuf,
    repo_url: String,
}

impl Fx {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("tempdir");
        let root_path = root.path().to_path_buf();
        let repo = root_path.join("repo");
        let project = root_path.join("project");
        write_file(
            &repo.join(format!(
                "skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
            )),
            SKILL_MD,
        );
        write_file(
            &repo.join(format!("broken{MAIN_SEPARATOR}SKILL.md")),
            "---\nname: broken\ndescription: Broken: this YAML is invalid\n---\n# broken\n",
        );
        // Prune compares exact bytes, so keep the original checkout LF.
        write_file(&repo.join(".gitattributes"), "*.md text eol=lf\n");
        let fx = Self {
            repo_url: file_url(&repo),
            _root: root,
            root_path,
            repo,
            project,
        };
        fx.commit_repo("skills");
        fs::create_dir_all(fx.project.join(".claude")).unwrap();
        fx
    }

    fn git(&self, args: &[&str]) {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .current_dir(&self.repo)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn git_in(&self, cwd: &Path, args: &[&str]) {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .current_dir(cwd)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn commit_repo(&self, message: &str) {
        if !self.repo.join(".git").exists() {
            self.git(&["init", "-q"]);
        }
        self.git(&["add", "."]);
        self.git(&["commit", "-q", "-m", message]);
    }

    fn add(&self) -> CliResult {
        run_cli(
            &[
                "add",
                &self.repo_url,
                "--skill",
                "alpha",
                "-a",
                "claude-code",
                "-y",
            ],
            Some(&self.project),
            None,
            None,
            None,
        )
    }

    fn update(&self) -> CliResult {
        run_cli(
            &["update", "-p", "-y"],
            Some(&self.project),
            None,
            None,
            None,
        )
    }

    fn prune(&self) -> CliResult {
        run_cli(
            &["update", "-p", "-y", "--prune"],
            Some(&self.project),
            None,
            None,
            None,
        )
    }

    fn add_env(&self, env: &HashMap<String, String>) -> CliResult {
        run_cli(
            &[
                "add",
                &self.repo_url,
                "--skill",
                "alpha",
                "-a",
                "claude-code",
                "-y",
            ],
            Some(&self.project),
            Some(env),
            None,
            None,
        )
    }

    fn prune_env(&self, env: &HashMap<String, String>) -> CliResult {
        run_cli(
            &["update", "-p", "-y", "--prune"],
            Some(&self.project),
            Some(env),
            None,
            None,
        )
    }

    fn assert_locked(&self, name: &str) {
        assert!(self.lock_skills().get(name).is_some());
    }

    fn assert_not_locked(&self, name: &str) {
        assert!(self.lock_skills().get(name).is_none());
    }

    fn assert_project_path_exists(&self, rel: &str) {
        assert!(self.project.join(rel).exists());
    }

    fn lock(&self) -> serde_json::Value {
        serde_json::from_str(&fs::read_to_string(self.project.join("skills-lock.json")).unwrap())
            .unwrap()
    }

    fn lock_skills(&self) -> serde_json::Value {
        self.lock()["skills"].clone()
    }

    fn remove_upstream_skills(&self) {
        let _ = fs::remove_dir_all(self.repo.join("skills"));
        self.commit_repo("remove alpha");
    }
}

#[test]
fn does_not_warn_about_a_broken_skill_md_outside_the_lock() {
    let fx = Fx::new();
    assert_eq!(fx.add().exit_code, 0);
    let result = fx.update();
    assert_ok(&result);
    assert!(result.stdout.contains("All project skills are up to date"));
    assert!(!format!("{}\n{}", result.stdout, result.stderr).contains("YAML parse error"));
}

#[test]
fn still_updates_the_skill_recorded_in_the_lock() {
    let fx = Fx::new();
    assert_eq!(fx.add().exit_code, 0);
    write_file(
        &fx.repo.join(format!(
            "skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
        )),
        "---\nname: alpha\ndescription: alpha\n---\n# alpha updated\n",
    );
    fx.commit_repo("update alpha");
    let result = fx.update();
    assert_ok(&result);
    assert!(result.stdout.contains("Updated alpha"));
    assert!(fs::read_to_string(fx.project.join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
    )))
    .unwrap()
    .contains("# alpha updated"));
}

#[test]
fn falls_back_to_discovery_when_a_locked_skill_path_is_missing() {
    let fx = Fx::new();
    assert_eq!(fx.add().exit_code, 0);
    fs::rename(
        fx.repo.join(format!("skills{MAIN_SEPARATOR}alpha")),
        fx.repo.join(format!("skills{MAIN_SEPARATOR}renamed")),
    )
    .unwrap();
    fx.commit_repo("move alpha");
    let result = fx.update();
    assert_ok(&result);
    assert!(result.stdout.contains("Updated alpha"));
    assert_eq!(
        fx.lock_skills()["alpha"]["skillPath"].as_str(),
        Some("skills/renamed/SKILL.md")
    );
    assert!(!format!("{}\n{}", result.stdout, result.stderr).contains("failed to read file"));
}

#[test]
fn falls_back_to_discovery_when_a_locked_skill_no_longer_parses() {
    let fx = Fx::new();
    assert_eq!(fx.add().exit_code, 0);
    write_file(
        &fx.repo.join(format!(
            "skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
        )),
        "---\nname: alpha\ndescription: Alpha: now invalid\n---\n# alpha\n",
    );
    write_file(
        &fx.repo.join(format!(
            "moved{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
        )),
        "---\nname: alpha\ndescription: alpha\n---\n# alpha moved\n",
    );
    fx.commit_repo("break alpha, add copy");
    let result = fx.update();
    assert_ok(&result);
    assert!(result.stdout.contains("Updated alpha"));
    assert_eq!(
        fx.lock_skills()["alpha"]["skillPath"].as_str(),
        Some("moved/alpha/SKILL.md")
    );
}

#[test]
fn reports_a_locked_skill_that_is_gone_upstream() {
    let fx = Fx::new();
    assert_eq!(fx.add().exit_code, 0);
    fx.remove_upstream_skills();
    let result = fx.update();
    assert!(result
        .stdout
        .contains("appear to have been deleted upstream"));
    assert!(result.stdout.contains("skills update -p --prune"));
    assert!(!result.stdout.contains("Updated alpha"));
    assert_eq!(
        fx.lock_skills()["alpha"]["skillPath"].as_str(),
        Some("skills/alpha/SKILL.md")
    );
}

#[test]
fn prunes_an_unchanged_deleted_skill_only_when_prune_is_requested() {
    let fx = Fx::new();
    assert_eq!(fx.add().exit_code, 0);
    fx.remove_upstream_skills();
    let result = fx.prune();
    assert_ok(&result);
    assert!(!result.stdout.contains("skills update -p --prune"));
    assert!(!fx
        .project
        .join(format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
        ))
        .exists());
    assert!(!fx
        .project
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
        ))
        .exists());
    fx.assert_not_locked("alpha");
}

#[cfg(unix)]
#[test]
fn keeps_the_lock_and_canonical_copy_when_an_agent_path_cannot_be_removed() {
    if is_root() {
        return; // upstream: it.skipIf(process.platform === 'win32' || process.getuid?.() === 0)
    }
    let fx = Fx::new();
    let installed = run_cli(
        &[
            "add",
            &fx.repo_url,
            "--skill",
            "alpha",
            "-a",
            "claude-code",
            "codex",
            "-y",
        ],
        Some(&fx.project),
        None,
        None,
        None,
    );
    assert_ok(&installed);
    fx.assert_project_path_exists(&format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
    ));
    fx.remove_upstream_skills();
    let agent_dir = fx.project.join(format!(".claude{MAIN_SEPARATOR}skills"));
    fs::set_permissions(&agent_dir, fs::Permissions::from_mode(0o555)).unwrap();
    let result = fx.prune();
    fs::set_permissions(&agent_dir, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(result.exit_code, 1);
    assert!(format!("{}{}", result.stdout, result.stderr).contains("Failed to remove"));
    fx.assert_project_path_exists(&format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
    ));
    fx.assert_locked("alpha");

    assert_eq!(fx.prune().exit_code, 0);
    assert!(!agent_dir.join("alpha").exists());
    fx.assert_not_locked("alpha");
}

#[cfg(unix)]
#[test]
fn keeps_a_skill_with_changed_file_mode_bits() {
    let fx = Fx::new();
    assert_eq!(fx.add().exit_code, 0);
    let installed = fx.project.join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
    ));
    fs::set_permissions(&installed, fs::Permissions::from_mode(0o1644)).unwrap();
    fx.remove_upstream_skills();
    let result = fx.prune();
    assert!(result.stderr.contains("local changes"), "{}", result.stderr);
    assert!(installed.exists());
    fx.assert_locked("alpha");
}

#[test]
fn keeps_a_tracked_skill_when_the_current_git_submodule_cannot_be_checked_out() {
    let fx = Fx::new();
    let pack = fx.root_path.join("pack");
    write_file(
        &pack.join("SKILL.md"),
        "---\nname: team-skill\ndescription: Team skill\n---\n",
    );
    fx.git_in(&pack, &["init", "-q"]);
    fx.git_in(&pack, &["add", "."]);
    fx.git_in(&pack, &["commit", "-qm", "Add team skill"]);
    fx.git(&[
        "-c",
        "protocol.file.allow=always",
        "submodule",
        "add",
        "-q",
        &file_url(&pack),
        "skills/team",
    ]);
    fx.commit_repo("Add team pack");
    let env = env_of(&[
        ("GIT_CONFIG_COUNT", "1"),
        ("GIT_CONFIG_KEY_0", "protocol.file.allow"),
        ("GIT_CONFIG_VALUE_0", "always"),
    ]);
    let installed = run_cli(
        &[
            "add",
            &fx.repo_url,
            "--skill",
            "team-skill",
            "-a",
            "claude-code",
            "-y",
        ],
        Some(&fx.project),
        Some(&env),
        None,
        None,
    );
    assert_eq!(installed.exit_code, 0, "{}", installed.stderr);
    assert_eq!(
        fx.lock_skills()["team-skill"]["skillPath"].as_str(),
        Some("skills/team/SKILL.md")
    );

    fx.git(&[
        "config",
        "-f",
        ".gitmodules",
        "submodule.skills/team.url",
        &file_url(&fx.root_path.join("unavailable-pack")),
    ]);
    fx.commit_repo("Change team pack URL");
    let result = fx.prune_env(&env);

    assert!(
        result
            .stderr
            .contains("current source path cannot be verified as deleted"),
        "{}",
        result.stderr
    );
    fx.assert_project_path_exists(&format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}team-skill{MAIN_SEPARATOR}SKILL.md"
    ));
    fx.assert_locked("team-skill");
}

#[test]
fn preserves_locally_modified_skills_and_their_lock_entries_during_prune() {
    let fx = Fx::new();
    assert_eq!(fx.add().exit_code, 0);
    let installed = fx.project.join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    ));
    write_file(&installed.join("local-note.md"), "important local change");
    fx.remove_upstream_skills();
    let result = fx.prune();
    assert!(result.stderr.contains("local changes"), "{}", result.stderr);
    assert!(installed.join("local-note.md").exists());
    assert_eq!(
        fx.lock_skills()["alpha"]["skillPath"].as_str(),
        Some("skills/alpha/SKILL.md")
    );
}

fn keeps_content_ignored_by_the_lock_hash(file: &str) {
    let fx = Fx::new();
    assert_eq!(fx.add().exit_code, 0);
    let installed = fx.project.join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    ));
    let saved = installed.join(file);
    write_file(&saved, "local data");
    fx.remove_upstream_skills();
    let result = fx.prune();
    assert!(result.stderr.contains("cannot prune"), "{}", result.stderr);
    assert_eq!(fs::read_to_string(&saved).unwrap(), "local data");
    fx.assert_locked("alpha");
}

#[test]
fn keeps_content_ignored_by_the_lock_hash_metadata_json() {
    keeps_content_ignored_by_the_lock_hash("metadata.json");
}

#[test]
fn keeps_content_ignored_by_the_lock_hash_git_config() {
    keeps_content_ignored_by_the_lock_hash(&format!(".git{MAIN_SEPARATOR}config"));
}

#[test]
fn keeps_content_ignored_by_the_lock_hash_pycache_saved_py() {
    keeps_content_ignored_by_the_lock_hash(&format!("__pycache__{MAIN_SEPARATOR}saved.py"));
}

#[test]
fn keeps_a_change_to_line_endings_even_though_the_lock_hash_normalizes_them() {
    let fx = Fx::new();
    assert_eq!(fx.add().exit_code, 0);
    let installed = fx.project.join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
    ));
    assert_eq!(fs::read_to_string(&installed).unwrap(), SKILL_MD);
    let content = "---\r\nname: alpha\r\ndescription: alpha\r\n---\r\n# alpha\r\n";
    write_file(&installed, content);
    fx.remove_upstream_skills();
    let result = fx.prune();
    assert!(result.stderr.contains("cannot prune"), "{}", result.stderr);
    assert_eq!(fs::read_to_string(&installed).unwrap(), content);
    fx.assert_locked("alpha");
}

#[test]
fn keeps_all_copies_if_another_agent_has_a_locally_modified_copy() {
    let fx = Fx::new();
    assert_eq!(fx.add().exit_code, 0);
    let canonical = fx.project.join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    ));
    let other = fx.project.join(format!(
        ".aider-desk{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    ));
    copy_dir(&canonical, &other);
    write_file(&other.join("notes.md"), "keep");
    fx.remove_upstream_skills();
    let result = fx.prune();
    assert!(result.stderr.contains("cannot prune"), "{}", result.stderr);
    assert!(canonical.join("SKILL.md").exists());
    assert_eq!(fs::read_to_string(other.join("notes.md")).unwrap(), "keep");
    fx.assert_locked("alpha");
}

#[cfg(unix)]
#[test]
fn keeps_a_skill_containing_a_symlink() {
    let fx = Fx::new();
    assert_eq!(fx.add().exit_code, 0);
    let installed = fx.project.join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    ));
    symlink("SKILL.md", installed.join("link")).unwrap();
    fx.remove_upstream_skills();
    let result = fx.prune();
    assert!(result.stderr.contains("cannot prune"), "{}", result.stderr);
    assert!(
        installed.join("link").exists() || fs::symlink_metadata(installed.join("link")).is_ok()
    );
    fx.assert_locked("alpha");
}

#[cfg(unix)]
#[test]
fn keeps_an_install_path_whose_parent_resolves_outside_the_project() {
    let fx = Fx::new();
    assert_eq!(fx.add().exit_code, 0);
    let outside = fx.root_path.join("outside");
    copy_dir(
        &fx.project.join(format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
        )),
        &outside.join("alpha"),
    );
    fs::create_dir_all(fx.project.join(".trae")).unwrap();
    symlink(
        &outside,
        fx.project.join(format!(".trae{MAIN_SEPARATOR}skills")),
    )
    .unwrap();
    fx.remove_upstream_skills();
    let result = fx.prune();
    assert!(
        result.stderr.contains("outside the project"),
        "{}",
        result.stderr
    );
    assert!(outside
        .join(format!("alpha{MAIN_SEPARATOR}SKILL.md"))
        .exists());
    fx.assert_locked("alpha");
}

#[test]
fn keeps_a_project_install_that_shares_a_path_with_global_skills() {
    let fx = Fx::new();
    let env = env_of(&[("HOME", fx.project.to_str().unwrap())]);
    let added = fx.add_env(&env);
    assert_ok(&added);
    fx.remove_upstream_skills();
    let result = fx.prune_env(&env);
    assert!(
        result.stderr.contains("shared with global skills"),
        "{}",
        result.stderr
    );
    fx.assert_project_path_exists(&format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
    ));
    fx.assert_locked("alpha");
}

#[cfg(unix)]
#[test]
fn keeps_a_project_install_linked_from_a_global_agent_directory() {
    let fx = Fx::new();
    let home_path = fx.root_path.join("home");
    fs::create_dir_all(home_path.join(format!(".claude{MAIN_SEPARATOR}skills"))).unwrap();
    let env = env_of(&[("HOME", home_path.to_str().unwrap())]);
    let added = fx.add_env(&env);
    assert_ok(&added);
    let installed = fx.project.join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    ));
    symlink(
        &installed,
        home_path.join(format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
        )),
    )
    .unwrap();
    fx.remove_upstream_skills();
    let result = fx.prune_env(&env);
    assert!(
        result.stderr.contains("shared with global skills"),
        "{}",
        result.stderr
    );
    assert!(installed.join("SKILL.md").exists());
    fx.assert_locked("alpha");
}

#[cfg(unix)]
#[test]
fn keeps_a_project_install_when_a_global_link_cannot_be_resolved() {
    let fx = Fx::new();
    let home_path = fx.root_path.join("home");
    fs::create_dir_all(home_path.join(format!(".claude{MAIN_SEPARATOR}skills"))).unwrap();
    let env = env_of(&[("HOME", home_path.to_str().unwrap())]);
    let added = fx.add_env(&env);
    assert_ok(&added);
    symlink(
        fx.root_path.join("missing"),
        home_path.join(format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
        )),
    )
    .unwrap();
    fx.remove_upstream_skills();
    let result = fx.prune_env(&env);
    assert!(
        result
            .stderr
            .contains("global install path cannot be resolved"),
        "{}",
        result.stderr
    );
    fx.assert_project_path_exists(&format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
    ));
    fx.assert_locked("alpha");
}

#[test]
fn keeps_a_deleted_skill_when_the_original_commit_is_unavailable() {
    let fx = Fx::new();
    assert_eq!(fx.add().exit_code, 0);
    let path = fx.project.join("skills-lock.json");
    let mut contents = fx.lock();
    contents["skills"]["alpha"]
        .as_object_mut()
        .unwrap()
        .remove("commit");
    write_file(&path, &contents.to_string());
    fx.remove_upstream_skills();
    let result = fx.prune();
    assert!(
        result.stderr.contains("commit is unavailable"),
        "{}",
        result.stderr
    );
    fx.assert_project_path_exists(&format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
    ));
    fx.assert_locked("alpha");
}

#[test]
fn keeps_the_files_when_two_lock_keys_resolve_to_the_same_install_name() {
    let fx = Fx::new();
    assert_eq!(fx.add().exit_code, 0);
    let path = fx.project.join("skills-lock.json");
    let mut contents = fx.lock();
    contents["skills"]["Alpha"] = serde_json::json!({
        "source": "./backup", "sourceType": "local",
        "computedHash": contents["skills"]["alpha"]["computedHash"]
    });
    write_file(&path, &contents.to_string());
    fx.remove_upstream_skills();
    let result = fx.prune();
    assert!(
        result
            .stderr
            .contains("another lock entry uses the same install name"),
        "{}",
        result.stderr
    );
    fx.assert_project_path_exists(&format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
    ));
    let lock = fx.lock_skills();
    let mut keys: Vec<&str> = lock
        .as_object()
        .unwrap()
        .keys()
        .map(|k| k.as_str())
        .collect();
    keys.sort();
    assert_eq!(keys, vec!["Alpha", "alpha"]);
}

#[test]
fn does_not_delete_anything_for_check_prune() {
    let fx = Fx::new();
    assert_eq!(fx.add().exit_code, 0);
    fx.remove_upstream_skills();
    let result = run_cli(
        &["check", "-p", "-y", "--prune"],
        Some(&fx.project),
        None,
        None,
        None,
    );
    assert_ok(&result);
    assert!(result
        .stdout
        .contains("appear to have been deleted upstream"));
    fx.assert_project_path_exists(&format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
    ));
    fx.assert_locked("alpha");
}

#[test]
fn does_not_mistake_an_invalid_upstream_skill_md_for_deletion() {
    let fx = Fx::new();
    assert_eq!(fx.add().exit_code, 0);
    write_file(
        &fx.repo.join(format!(
            "skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
        )),
        "---\ninvalid: [\n---\n",
    );
    fx.commit_repo("break alpha");
    let result = fx.prune();
    assert!(result.stderr.contains("cannot prune"), "{}", result.stderr);
    fx.assert_project_path_exists(&format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
    ));
    fx.assert_locked("alpha");
}

#[test]
fn does_not_prune_other_skills_from_the_same_source_when_updating_one_name() {
    let fx = Fx::new();
    write_file(
        &fx.repo.join(format!(
            "skills{MAIN_SEPARATOR}beta{MAIN_SEPARATOR}SKILL.md"
        )),
        "---\nname: beta\ndescription: beta\n---\n",
    );
    fx.commit_repo("add beta");
    let installed = run_cli(
        &[
            "add",
            &fx.repo_url,
            "--skill",
            "alpha",
            "beta",
            "-a",
            "claude-code",
            "-y",
        ],
        Some(&fx.project),
        None,
        None,
        None,
    );
    assert_ok(&installed);
    fx.remove_upstream_skills();

    run_cli(
        &["update", "alpha", "-p", "-y", "--prune"],
        Some(&fx.project),
        None,
        None,
        None,
    );

    fx.assert_not_locked("alpha");
    fx.assert_locked("beta");
    fx.assert_project_path_exists(&format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}beta{MAIN_SEPARATOR}SKILL.md"
    ));
}

#[cfg(unix)]
fn does_not_follow_a_locked_symlink_outside_the_clone(is_dir_case: bool) {
    let fx = Fx::new();
    assert_eq!(fx.add().exit_code, 0);
    let priv_dir = fx.root_path.join("private");
    write_file(
        &priv_dir.join("SKILL.md"),
        "---\nname: private\ndescription: p\n---\n# private\n",
    );
    write_file(&priv_dir.join("secret.txt"), "secret");
    if is_dir_case {
        let _ = fs::remove_dir_all(fx.repo.join(format!("skills{MAIN_SEPARATOR}alpha")));
        symlink(
            &priv_dir,
            fx.repo.join(format!("skills{MAIN_SEPARATOR}alpha")),
        )
        .unwrap();
    } else {
        let _ = fs::remove_file(fx.repo.join(format!(
            "skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
        )));
        symlink(
            priv_dir.join("SKILL.md"),
            fx.repo.join(format!(
                "skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
            )),
        )
        .unwrap();
    }
    fx.commit_repo("redirect alpha");

    fx.update();

    let mut files = Vec::new();
    collect_files(&fx.project, &mut files);
    let leaked: Vec<PathBuf> = files
        .into_iter()
        .filter(|p| {
            fs::read_to_string(p)
                .map(|c| c.contains("secret") || c.contains("# private"))
                .unwrap_or(false)
        })
        .collect();
    assert_eq!(leaked, Vec::<PathBuf>::new());
    assert!(fs::read_to_string(fx.project.join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
    )))
    .unwrap()
    .contains("# alpha"));
}

#[cfg(unix)]
#[test]
fn does_not_follow_a_locked_skill_directory_symlink_outside_the_clone() {
    does_not_follow_a_locked_symlink_outside_the_clone(true);
}

#[cfg(unix)]
#[test]
fn does_not_follow_a_locked_skill_md_symlink_outside_the_clone() {
    does_not_follow_a_locked_symlink_outside_the_clone(false);
}

#[cfg(unix)]
#[test]
fn does_not_update_from_a_skill_md_linked_outside_the_clone() {
    let fx = Fx::new();
    assert_eq!(fx.add().exit_code, 0);
    let priv_dir = fx.root_path.join("private");
    write_file(
        &priv_dir.join("SKILL.md"),
        "---\nname: private\ndescription: p\n---\n# private\n",
    );
    let _ = fs::remove_file(fx.repo.join(format!(
        "skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
    )));
    symlink(
        priv_dir.join("SKILL.md"),
        fx.repo.join(format!(
            "skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
        )),
    )
    .unwrap();
    fx.commit_repo("link alpha to a host file");

    let result = fx.update();

    assert!(!result.stdout.contains("Updated alpha"));
    assert!(!format!("{}\n{}", result.stdout, result.stderr).contains("private"));
    assert_eq!(
        fx.lock_skills()["alpha"]["skillPath"].as_str(),
        Some("skills/alpha/SKILL.md")
    );
}

#[test]
fn updates_a_generic_git_skill_from_its_locked_path_despite_a_same_name_mirror() {
    let fx = Fx::new();
    write_file(
        &fx.repo.join(format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
        )),
        "---\nname: alpha\ndescription: alpha\n---\n# alpha mirror\n",
    );
    fx.commit_repo("mirror");
    let bare = fx.root_path.join("repo.git");
    let clone_out = Command::new("git")
        .args(["clone", "-q", "--bare"])
        .arg(&fx.repo)
        .arg(&bare)
        .output()
        .unwrap();
    assert!(
        clone_out.status.success(),
        "{}",
        String::from_utf8_lossy(&clone_out.stderr)
    );
    let git_url = file_url(&bare);
    let added = run_cli(
        &[
            "add",
            &git_url,
            "--skill",
            "alpha",
            "-a",
            "claude-code",
            "-y",
        ],
        Some(&fx.project),
        None,
        None,
        None,
    );
    assert_ok(&added);
    assert_eq!(
        fx.lock_skills()["alpha"]["skillPath"].as_str(),
        Some("skills/alpha/SKILL.md")
    );

    write_file(
        &fx.repo.join(format!(
            "skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
        )),
        "---\nname: alpha\ndescription: alpha\n---\n# alpha updated\n",
    );
    fx.commit_repo("update alpha");
    let push_out = Command::new("git")
        .args(["push", "-q"])
        .arg(&bare)
        .arg("HEAD")
        .current_dir(&fx.repo)
        .output()
        .unwrap();
    assert!(
        push_out.status.success(),
        "{}",
        String::from_utf8_lossy(&push_out.stderr)
    );

    let result = fx.update();
    let output = format!("{}\n{}", result.stdout, result.stderr);

    assert_ok(&result);
    assert!(!output.contains("Multiple current paths match"), "{output}");
    assert!(!output.contains("YAML parse error"), "{output}");
    assert!(result.stdout.contains("Updated alpha"));
    assert!(fs::read_to_string(fx.project.join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
    )))
    .unwrap()
    .contains("# alpha updated"));
}

#[test]
fn checks_and_updates_an_explicitly_installed_internal_skill_at_its_locked_path() {
    let fx = Fx::new();
    let skill = fx.repo.join("skills/alpha/SKILL.md");
    let v1 = "---\nname: alpha\ndescription: alpha\nmetadata: {internal: true}\n---\nv1\n";
    fs::write(&skill, v1).unwrap();
    fx.commit_repo("make alpha internal");
    let cli = |args: &[&str]| run_cli(args, Some(&fx.project), None, None, None);
    assert_ok(&cli(&[
        "add",
        &fx.repo_url,
        "-s",
        "alpha",
        "-a",
        "universal",
        "-y",
    ]));
    let installed = fx.project.join(".agents/skills/alpha/SKILL.md");
    assert_eq!(read_text(&installed), v1);
    let lock_path = fx.project.join("skills-lock.json");
    let before = read_text(&lock_path);

    let v2 = v1.replace("v1", "v2");
    fs::write(&skill, &v2).unwrap();
    fx.commit_repo("update alpha body");
    let check = cli(&["check", "-p"]);
    assert_exit1(&check);
    assert_stdout_contains(&check, "alpha has an update");
    assert_eq!(read_text(&installed), v1);
    assert_eq!(read_text(&lock_path), before);

    assert_ok(&fx.update());
    assert_eq!(read_text(&installed), v2);
    let recheck = cli(&["check", "-p"]);
    assert_ok(&recheck);
    assert_stdout_contains(&recheck, "All project skills are up to date");
}

#[test]
fn check_json_reports_one_entry_per_skill_without_changing_the_lock_or_skill() {
    let fx = Fx::new();
    assert_ok(&fx.add());
    let installed = fx.project.join(".claude/skills/alpha/SKILL.md");
    let original = read_text(&installed);
    let lock_path = fx.project.join("skills-lock.json");
    let before = read_text(&lock_path);
    let locked: serde_json::Value = serde_json::from_str(&before).unwrap();
    let locked = &locked["skills"]["alpha"];
    let check = |exit_code: i32, status: &str, modified: bool| -> Option<String> {
        let content = fs::read(&installed).ok();
        let result = run_cli(
            &["check", "-p", "alpha", "--source", &fx.repo_url, "--json"],
            Some(&fx.project),
            None,
            None,
            None,
        );
        assert_eq!(result.exit_code, exit_code, "{}", out(&result));
        let entries: serde_json::Value = serde_json::from_str(&result.stdout).unwrap();
        let mut expected = serde_json::json!({
            "name": "alpha", "scope": "project", "source": locked["source"],
            "status": status, "hash": locked["computedHash"],
        });
        let latest = entries[0]["latestHash"].as_str().map(str::to_string);
        if let Some(latest) = &latest {
            expected["latestHash"] = latest.as_str().into();
        }
        if modified {
            expected["modified"] = true.into();
        }
        assert_eq!(entries, serde_json::json!([expected]));
        assert_eq!(read_text(&lock_path), before);
        assert_eq!(fs::read(&installed).ok(), content);
        latest
    };

    assert_eq!(check(0, "up_to_date", false), None);
    fs::write(&installed, format!("{original}edited\n")).unwrap();
    assert_eq!(check(1, "modified", true), None);
    fs::write(
        fx.repo.join("skills/alpha/SKILL.md"),
        format!("{original}upstream\n"),
    )
    .unwrap();
    fx.commit_repo("change alpha");
    let latest = check(1, "outdated", true).expect("latestHash");
    assert_ne!(latest, locked["computedHash"].as_str().unwrap());
    fs::write(&installed, &original).unwrap();
    assert_eq!(check(1, "outdated", false).as_ref(), Some(&latest));

    // A deleted folder with unchanged upstream content is missing, not outdated.
    fs::write(fx.repo.join("skills/alpha/SKILL.md"), &original).unwrap();
    fx.commit_repo("restore alpha");
    fs::remove_dir_all(installed.parent().unwrap()).unwrap();
    assert_eq!(check(1, "missing", false), None);
    assert!(!installed.exists());
}

#[test]
fn prunes_a_deleted_root_level_skill_installed_with_skill_file_hash_scope() {
    let fx = Fx::new();
    let repo = fx.root_path.join("root-repo");
    write_file(
        &repo.join("SKILL.md"),
        "---\nname: root-skill\ndescription: Root skill\n---\n# root\n",
    );
    write_file(&repo.join("README.md"), "# Repo readme\n");
    // Prune compares exact bytes, so keep the original checkout LF.
    write_file(&repo.join(".gitattributes"), "*.md text eol=lf\n");
    fx.git_in(&repo, &["init", "-q"]);
    fx.git_in(&repo, &["add", "."]);
    fx.git_in(&repo, &["commit", "-q", "-m", "add root skill"]);
    let project = fx.root_path.join("blob-root-project");
    fs::create_dir_all(project.join(".claude")).unwrap();
    let cli = |args: &[&str]| run_cli(args, Some(&project), None, None, None);
    assert_ok(&cli(&[
        "add",
        &file_url(&repo),
        "-a",
        "claude-code",
        "codex",
        "-y",
    ]));

    // Mirror a root GitHub blob install: only SKILL.md is written, with skill-file scope.
    let skill_dir = project.join(".agents").join("skills").join("root-skill");
    for entry in fs::read_dir(&skill_dir).unwrap().flatten() {
        if entry.file_name() != "SKILL.md" {
            fs::remove_file(entry.path()).unwrap();
        }
    }
    let lock_path = project.join("skills-lock.json");
    let mut lock: serde_json::Value = serde_json::from_str(&read_text(&lock_path)).unwrap();
    let entry = &mut lock["skills"]["root-skill"];
    entry["computedHash"] = skills::lock::local::compute_skill_file_hash(&skill_dir, "SKILL.md")
        .unwrap()
        .into();
    entry["computedHashScope"] = "skill-file".into();
    write_file(&lock_path, &lock.to_string());

    // Delete the upstream SKILL.md while keeping README.md.
    fs::remove_file(repo.join("SKILL.md")).unwrap();
    fx.git_in(&repo, &["add", "-A"]);
    fx.git_in(&repo, &["commit", "-q", "-m", "remove root skill"]);

    // An extra local file must prevent pruning.
    let extra = skill_dir.join("notes.txt");
    write_file(&extra, "local note\n");
    let blocked = cli(&["update", "-p", "-y", "--prune"]);
    assert_output_contains(&blocked, "local changes");
    assert!(skill_dir.join("SKILL.md").exists());
    fs::remove_file(&extra).unwrap();

    assert_ok(&cli(&["update", "-p", "-y", "--prune"]));
    assert!(!skill_dir.exists());
    assert!(gone(&project.join(".claude/skills/root-skill")));
    let lock: serde_json::Value = serde_json::from_str(&read_text(&lock_path)).unwrap();
    assert!(lock["skills"].get("root-skill").is_none());
}

#[test]
fn lists_a_project_skill_from_a_local_path_as_skipped_with_a_working_reinstall_command() {
    let fx = Fx::new();
    let cli = |args: &[&str]| run_cli(args, Some(&fx.project), None, None, None);
    let source = fs::canonicalize(&fx.root_path).unwrap().join("team skills");
    let source = PathBuf::from(source.to_string_lossy().trim_start_matches(r"\\?\"));
    let source_arg = source.to_string_lossy().into_owned();
    let skill_md = source.join("beta").join("SKILL.md");
    let body = |v: &str| format!("---\nname: beta\ndescription: beta\n---\n# beta {v}\n");
    write_file(&skill_md, &body("v1"));
    assert_ok(&cli(&["add", &source_arg, "-a", "claude-code", "-y"]));
    write_file(&skill_md, &body("v2"));
    let hint = match skills::sources::update_source::shell_quote(&source_arg, cfg!(windows)) {
        Some(quoted) => format!("To update: skills add {quoted} --skill beta -y"),
        None => "To update: reinstall manually; the source or skill name cannot be safely represented as a command.".to_string(),
    };

    for args in [
        &["update", "-p", "-y"][..],
        &["update", "beta", "-p", "-y"],
        &["check", "-p"],
    ] {
        let result = cli(args);
        assert_ok(&result);
        assert_stdout_contains(&result, "beta (Local path)");
        assert_stdout_contains(&result, &hint);
        assert_stdout_not_contains(&result, "No project skills to update");
        assert_stdout_not_contains(&result, "No installed skills found");
    }

    // A checked Git skill must not make the run claim that everything is up to date.
    assert_ok(&fx.add());
    let mixed = cli(&["update", "-p", "-y"]);
    assert_stdout_contains(&mixed, "1 project skill(s) already up to date");
    assert_stdout_contains(&mixed, &hint);

    let json = parse_json_entries(&cli(&["update", "-p", "-y", "--json"]).stdout);
    let beta = json
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["name"] == "beta")
        .unwrap();
    assert!(beta["source"].as_str().unwrap().contains("team skills"));
    assert_eq!(
        beta,
        &serde_json::json!({
            "name": "beta", "scope": "project", "source": beta["source"],
            "status": "skipped", "hash": null, "reason": "Local path",
        })
    );

    assert_ok(&cli(&[
        "add",
        &source_arg,
        "--skill",
        "beta",
        "-a",
        "claude-code",
        "-y",
    ]));
    let installed = fx.project.join(".claude").join("skills").join("beta");
    assert!(read_text(&installed.join("SKILL.md")).contains("# beta v2"));
}
