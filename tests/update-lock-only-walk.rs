mod common;
use common::*;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf, MAIN_SEPARATOR};
use std::process::Command;

const SKILL_MD: &str = "---\nname: alpha\ndescription: alpha\n---\n# alpha\n";

fn file_url(path: &Path) -> String {
    // Forward slashes only: backslash file URLs are ambiguous by design
    // (upstream pathToFileURL form), unlike raw Windows path displays.
    let text = path.display().to_string().replace('\\', "/");
    if text.starts_with('/') {
        format!("file://{text}")
    } else {
        format!("file:///{text}")
    }
}

fn is_root() -> bool {
    Command::new("id")
        .arg("-u")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "0")
        .unwrap_or(false)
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
    assert_eq!(result.exit_code, 0);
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
    assert_eq!(result.exit_code, 0);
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
    assert_eq!(result.exit_code, 0);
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
    assert_eq!(result.exit_code, 0);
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
    assert_eq!(result.exit_code, 0);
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
    assert!(fx.lock_skills().get("alpha").is_none());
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
    assert_eq!(installed.exit_code, 0);
    assert!(fx
        .project
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
    fx.remove_upstream_skills();
    let agent_dir = fx.project.join(format!(".claude{MAIN_SEPARATOR}skills"));
    fs::set_permissions(&agent_dir, fs::Permissions::from_mode(0o555)).unwrap();
    let result = fx.prune();
    fs::set_permissions(&agent_dir, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(result.exit_code, 1);
    assert!(format!("{}{}", result.stdout, result.stderr).contains("Failed to remove"));
    assert!(fx
        .project
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
    assert!(fx.lock_skills().get("alpha").is_some());

    assert_eq!(fx.prune().exit_code, 0);
    assert!(!agent_dir.join("alpha").exists());
    assert!(fx.lock_skills().get("alpha").is_none());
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
    assert!(fx.lock_skills().get("alpha").is_some());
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
    let result = run_cli(
        &["update", "-p", "-y", "--prune"],
        Some(&fx.project),
        Some(&env),
        None,
        None,
    );

    assert!(
        result
            .stderr
            .contains("current source path cannot be verified as deleted"),
        "{}",
        result.stderr
    );
    assert!(fx
        .project
        .join(format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}team-skill{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
    assert!(fx.lock_skills().get("team-skill").is_some());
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
    assert!(fx.lock_skills().get("alpha").is_some());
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
    assert!(fx.lock_skills().get("alpha").is_some());
}

#[test]
fn keeps_all_copies_if_another_agent_has_a_locally_modified_copy() {
    let fx = Fx::new();
    assert_eq!(fx.add().exit_code, 0);
    let canonical = fx.project.join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    ));
    let other = fx.project.join(format!(
        ".windsurf{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    ));
    copy_dir(&canonical, &other);
    write_file(&other.join("notes.md"), "keep");
    fx.remove_upstream_skills();
    let result = fx.prune();
    assert!(result.stderr.contains("cannot prune"), "{}", result.stderr);
    assert!(canonical.join("SKILL.md").exists());
    assert_eq!(fs::read_to_string(other.join("notes.md")).unwrap(), "keep");
    assert!(fx.lock_skills().get("alpha").is_some());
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
    assert!(fx.lock_skills().get("alpha").is_some());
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
    fs::create_dir_all(fx.project.join(".windsurf")).unwrap();
    symlink(
        &outside,
        fx.project.join(format!(".windsurf{MAIN_SEPARATOR}skills")),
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
    assert!(fx.lock_skills().get("alpha").is_some());
}

#[test]
fn keeps_a_project_install_that_shares_a_path_with_global_skills() {
    let fx = Fx::new();
    let env = env_of(&[("HOME", fx.project.to_str().unwrap())]);
    let added = run_cli(
        &[
            "add",
            &fx.repo_url,
            "--skill",
            "alpha",
            "-a",
            "claude-code",
            "-y",
        ],
        Some(&fx.project),
        Some(&env),
        None,
        None,
    );
    assert_eq!(added.exit_code, 0);
    fx.remove_upstream_skills();
    let result = run_cli(
        &["update", "-p", "-y", "--prune"],
        Some(&fx.project),
        Some(&env),
        None,
        None,
    );
    assert!(
        result.stderr.contains("shared with global skills"),
        "{}",
        result.stderr
    );
    assert!(fx
        .project
        .join(format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
    assert!(fx.lock_skills().get("alpha").is_some());
}

#[cfg(unix)]
#[test]
fn keeps_a_project_install_linked_from_a_global_agent_directory() {
    let fx = Fx::new();
    let home_path = fx.root_path.join("home");
    fs::create_dir_all(home_path.join(format!(".claude{MAIN_SEPARATOR}skills"))).unwrap();
    let env = env_of(&[("HOME", home_path.to_str().unwrap())]);
    let added = run_cli(
        &[
            "add",
            &fx.repo_url,
            "--skill",
            "alpha",
            "-a",
            "claude-code",
            "-y",
        ],
        Some(&fx.project),
        Some(&env),
        None,
        None,
    );
    assert_eq!(added.exit_code, 0);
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
    let result = run_cli(
        &["update", "-p", "-y", "--prune"],
        Some(&fx.project),
        Some(&env),
        None,
        None,
    );
    assert!(
        result.stderr.contains("shared with global skills"),
        "{}",
        result.stderr
    );
    assert!(installed.join("SKILL.md").exists());
    assert!(fx.lock_skills().get("alpha").is_some());
}

#[cfg(unix)]
#[test]
fn keeps_a_project_install_when_a_global_link_cannot_be_resolved() {
    let fx = Fx::new();
    let home_path = fx.root_path.join("home");
    fs::create_dir_all(home_path.join(format!(".claude{MAIN_SEPARATOR}skills"))).unwrap();
    let env = env_of(&[("HOME", home_path.to_str().unwrap())]);
    let added = run_cli(
        &[
            "add",
            &fx.repo_url,
            "--skill",
            "alpha",
            "-a",
            "claude-code",
            "-y",
        ],
        Some(&fx.project),
        Some(&env),
        None,
        None,
    );
    assert_eq!(added.exit_code, 0);
    symlink(
        fx.root_path.join("missing"),
        home_path.join(format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
        )),
    )
    .unwrap();
    fx.remove_upstream_skills();
    let result = run_cli(
        &["update", "-p", "-y", "--prune"],
        Some(&fx.project),
        Some(&env),
        None,
        None,
    );
    assert!(
        result
            .stderr
            .contains("global install path cannot be resolved"),
        "{}",
        result.stderr
    );
    assert!(fx
        .project
        .join(format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
    assert!(fx.lock_skills().get("alpha").is_some());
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
    assert!(fx
        .project
        .join(format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
    assert!(fx.lock_skills().get("alpha").is_some());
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
    assert!(fx
        .project
        .join(format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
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
    assert_eq!(result.exit_code, 0);
    assert!(result
        .stdout
        .contains("appear to have been deleted upstream"));
    assert!(fx
        .project
        .join(format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
    assert!(fx.lock_skills().get("alpha").is_some());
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
    assert!(fx
        .project
        .join(format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
    assert!(fx.lock_skills().get("alpha").is_some());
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
    assert_eq!(installed.exit_code, 0);
    fx.remove_upstream_skills();

    run_cli(
        &["update", "alpha", "-p", "-y", "--prune"],
        Some(&fx.project),
        None,
        None,
        None,
    );

    assert!(fx.lock_skills().get("alpha").is_none());
    assert!(fx.lock_skills().get("beta").is_some());
    assert!(fx
        .project
        .join(format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}beta{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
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
    assert_eq!(added.exit_code, 0);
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

    assert_eq!(result.exit_code, 0);
    assert!(!output.contains("Multiple current paths match"), "{output}");
    assert!(!output.contains("YAML parse error"), "{output}");
    assert!(result.stdout.contains("Updated alpha"));
    assert!(fs::read_to_string(fx.project.join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
    )))
    .unwrap()
    .contains("# alpha updated"));
}
